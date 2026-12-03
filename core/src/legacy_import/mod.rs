//! Legacy import (F21): Exilence CE's history, custom prices and settings from this device's
//! legacy folders into the signed-in account. Spec:
//! <https://github.com/exilence-ce/migration/blob/main/docs/spec/legacy-import.md>.
//!
//! - Offer: after a successful `StartSession`, when the account has no `legacy_import` row and
//!   the scan finds data. An account without a Profile waits for the answer before `profile 1`
//!   (F2): Import brings the legacy Profiles instead, Skip creates it.
//! - Import, under the operation slot: `CreateProfile` for each ticked legacy Profile the account
//!   lacks, `SetActiveProfile` when it had none, then one local transaction ([`store`]). Any
//!   failure writes nothing locally and shows a toast; the offer stays open. Imported Snapshots
//!   are never uploaded (D4, ADR 0002).

pub mod folders;
pub mod mapping;
pub mod model;
pub mod reader;
mod store;

use std::sync::Arc;

use ipc::slices::{LegacyImport, NotificationKind, Profile, Settings, Status, Toast};
use ipc::{IpcError, Message, MessageKey};
use sqlx::SqlitePool;

use crate::AppCore;
use crate::profiles::{self, Remote};
use crate::state;
use crate::{auth, internal, prices, session_start, settings, slot};
use folders::LegacyFolder;
use mapping::Scan;
use reader::ReadError;

/// The legacy folders the scan reads, managed by the app: this OS's, or a test's.
pub struct LegacyFolders(pub Vec<LegacyFolder>);

/// Why a scan or an import failed.
enum Failure {
    Read(ReadError),
    Command(IpcError),
}

impl From<IpcError> for Failure {
    fn from(error: IpcError) -> Self {
        Self::Command(error)
    }
}

/// Reads every existing legacy folder and merges them, off the async runtime. Fails as a whole
/// while Exilence CE holds one open.
async fn scan(core: &AppCore) -> Result<Scan, ReadError> {
    let folders = core.legacy_folders.0.clone();
    tokio::task::spawn_blocking(move || {
        let mut read = Vec::new();
        for folder in folders.iter().filter(|f| f.path.is_dir()) {
            read.push((folder.app, reader::read_folder(&folder.path)?));
        }
        Ok(mapping::scan(read))
    })
    .await
    .map_err(|error| ReadError::Io(std::io::Error::other(error)))?
}

/// The signed-in account's id and name.
async fn signed_in_account(pool: &SqlitePool) -> sqlx::Result<Option<(String, String)>> {
    sqlx::query_as("SELECT a.id, a.name FROM login l JOIN accounts a ON a.id = l.account_id")
        .fetch_optional(pool)
        .await
}

fn update_slice(core: &AppCore, change: impl FnOnce(&mut LegacyImport)) {
    core.store.update::<LegacyImport>(change);
}

/// Closes a pending offer, e.g. at sign-out.
pub fn close_offer(core: &AppCore) {
    update_slice(core, |l| l.offer = None);
}

/// After a successful `StartSession`: offers the import when the account has no
/// `legacy_import` row and the scan finds data. Whether an offer is pending: an account without
/// a Profile then waits for the answer before `profile 1` (F2). A failed scan shows a toast and
/// offers nothing; the offer returns at the next session start.
pub async fn offer_after_session_start(core: &Arc<AppCore>) -> bool {
    if core.store.read(|l: &LegacyImport| l.offer.is_some()) {
        return true;
    }
    let answered = async {
        let Some((account_id, name)) = signed_in_account(&core.pool).await? else {
            return Ok(None);
        };
        let row: Option<String> =
            sqlx::query_scalar("SELECT state FROM legacy_import WHERE account_id = ?1")
                .bind(&account_id)
                .fetch_optional(&core.pool)
                .await?;
        Ok::<_, sqlx::Error>(Some((name, row.is_some())))
    }
    .await;
    let name = match answered {
        Ok(Some((name, false))) => name,
        Ok(_) => return false,
        Err(error) => {
            log::error!("cannot read the legacy import marker: {error}");
            return false;
        }
    };
    match scan(core).await {
        Ok(scan) if scan.is_empty() => false,
        Ok(scan) => {
            log::info!(
                "offering the legacy import of {} legacy accounts",
                scan.accounts.len()
            );
            let offer = mapping::summary(&scan, &name);
            update_slice(core, |l| l.offer = Some(offer));
            true
        }
        Err(error) => {
            failed(core, Failure::Read(error)).await;
            false
        }
    }
}

/// `scan_legacy_import`: Settings → Advanced → Import from Exilence CE. Scans now and sets the
/// offer, whatever the marker says; an empty scan says no data was found. `Busy` while an
/// import runs.
pub async fn scan_command(core: &Arc<AppCore>) -> Result<(), IpcError> {
    if core.store.read(|l: &LegacyImport| l.running) {
        return Err(failed(core, IpcError::Busy.into()).await);
    }
    let name = match signed_in_account(&core.pool).await {
        Ok(Some((_, name))) => name,
        Ok(None) => return Err(IpcError::SessionExpired),
        Err(error) => return Err(failed(core, internal(error).into()).await),
    };
    match scan(core).await {
        Ok(scan) if scan.is_empty() => {
            log::info!("no legacy data found");
            close_offer(core);
            let toast = Toast {
                kind: NotificationKind::Info,
                message: MessageKey::LegacyImportNoData.into(),
                description: None,
            };
            state::toast(core, toast);
            Ok(())
        }
        Ok(scan) => {
            let offer = mapping::summary(&scan, &name);
            update_slice(core, |l| l.offer = Some(offer));
            Ok(())
        }
        Err(error) => Err(failed(core, Failure::Read(error)).await),
    }
}

/// `skip_legacy_import`: records `declined` (a finished import's `done` stays) and closes the
/// offer; an account without a Profile then gets `profile 1` (F2).
pub async fn skip(core: &std::sync::Arc<AppCore>) -> Result<(), IpcError> {
    if core.store.read(|l: &LegacyImport| l.running) {
        return Err(IpcError::Busy);
    }
    let account_id = match signed_in_account(&core.pool).await.map_err(internal)? {
        Some((account_id, _)) => account_id,
        None => return Err(IpcError::SessionExpired),
    };
    let at = core.scheduler.now();
    sqlx::query(
        "INSERT INTO legacy_import (account_id, state, at) VALUES (?1, 'declined', ?2) \
         ON CONFLICT (account_id) DO NOTHING",
    )
    .bind(&account_id)
    .bind(at)
    .execute(&core.pool)
    .await
    .map_err(internal)?;
    log::info!("legacy import skipped");
    close_offer(core);
    first_profile_if_none(core, &account_id).await;
    Ok(())
}

/// `profile 1` for an account the answer left without a Profile (F2). The
/// account's Profiles are known then: a session start's GGG part waiting
/// for the answer goes on ([`session_start::ProfilesKnown`]).
async fn first_profile_if_none(core: &std::sync::Arc<AppCore>, account_id: &str) {
    match profiles::load(&core.pool, account_id).await {
        Ok(stored) if stored.profiles.is_empty() => {
            core.first_profile.set_due();
            session_start::profiles_known(core);
            profiles::create_first(core).await;
        }
        Ok(_) => session_start::profiles_known(core),
        Err(error) => {
            log::error!("cannot load the profiles: {error}");
            session_start::profiles_known(core);
        }
    }
}

/// `legacy_import.running` and the status "Importing Exilence CE history" while alive.
struct Running<'a>(&'a AppCore);

impl<'a> Running<'a> {
    fn start(core: &'a AppCore) -> Self {
        update_slice(core, |l| l.running = true);
        set_status(core, Some(MessageKey::StatusImportingLegacy.into()));
        Self(core)
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        set_status(self.0, None);
        update_slice(self.0, |l| l.running = false);
    }
}

fn set_status(core: &AppCore, message: Option<Message>) {
    core.store.update::<Status>(|s| s.message = message);
}

/// `run_legacy_import(account_names)`: imports the ticked legacy accounts into the signed-in
/// account under the operation slot. Success notes "Imported N Profiles and M Snapshots" in the
/// list and closes the offer; a failure shows a toast and keeps it open.
pub async fn run(
    core: &std::sync::Arc<AppCore>,
    account_names: Vec<String>,
) -> Result<(), IpcError> {
    let imported = async {
        let _held = slot::try_hold(core)?;
        let _running = Running::start(core);
        import(core, &account_names).await
    }
    .await;
    let (account_id, imported) = match imported {
        Ok(imported) => imported,
        Err(failure) => return Err(failed(core, failure).await),
    };
    log::info!(
        "legacy import done: {} profiles created, {} snapshots added",
        imported.profiles,
        imported.snapshots
    );
    close_offer(core);
    let message = Message::new(MessageKey::NotificationLegacyImportSucceeded)
        .arg("profiles", imported.profiles)
        .arg("snapshots", imported.snapshots);
    state::push(core, NotificationKind::Success, message, None);
    first_profile_if_none(core, &account_id).await;
    Ok(())
}

/// Steps 1–4 of the import (legacy-import.md, order and failure); the caller holds the slot.
async fn import(
    core: &std::sync::Arc<AppCore>,
    account_names: &[String],
) -> Result<(String, store::Imported), Failure> {
    let remote = Remote::signed_in(core).await?;
    let scan = scan(core).await.map_err(Failure::Read)?;
    let selection = mapping::select(&scan, account_names);
    let existing = profiles::load(&core.pool, &remote.account_id)
        .await
        .map_err(internal)?;
    let mut position: i64 = sqlx::query_scalar(
        "SELECT coalesce(max(position) + 1, 0) FROM profiles WHERE account_id = ?1",
    )
    .bind(&remote.account_id)
    .fetch_one(&core.pool)
    .await
    .map_err(internal)?;
    let mut new_profiles = Vec::new();
    for legacy in &selection.profiles {
        if existing.profiles.iter().any(|p| p.id == legacy.id) {
            continue;
        }
        new_profiles.push((position, profile(legacy, position)));
        position += 1;
    }
    for (_, profile) in &new_profiles {
        remote.create(profile).await?;
    }
    let active = if existing.profiles.is_empty() {
        selection
            .active_profile_id
            .clone()
            .filter(|id| selection.profiles.iter().any(|p| &p.id == id))
            .or_else(|| selection.profiles.first().map(|p| p.id.clone()))
    } else {
        None
    };
    if let Some(active) = &active {
        remote.set_active(active).await?;
    }
    let at = core.scheduler.now();
    let write = store::Write {
        account_id: &remote.account_id,
        scan: &scan,
        selection: &selection,
        new_profiles: &new_profiles,
        active_profile_id: active.as_deref(),
        at,
    };
    let imported = store::write(&core.pool, &write).await.map_err(internal)?;
    push(core).await;
    Ok((remote.account_id.clone(), imported))
}

/// The NG Profile of `legacy` at `position`; a missing league becomes `Standard`, which F2's
/// fallback would choose too.
fn profile(legacy: &mapping::Profile, position: i64) -> Profile {
    let or_standard = |league: &Option<String>| {
        league
            .clone()
            .unwrap_or_else(|| profiles::STANDARD.to_owned())
    };
    Profile {
        id: legacy.id.clone(),
        name: mapping::profile_name(&legacy.name, position),
        league_id: or_standard(&legacy.league_id),
        price_league_id: or_standard(&legacy.price_league_id),
        stash_tab_ids: legacy.stash_tab_ids.clone(),
        character_name: legacy.character_name.clone(),
        include_equipment: legacy.include_equipment,
        include_inventory: legacy.include_inventory,
    }
}

/// Pushes what the import changed: Profiles with their net worth, settings, and prices whose
/// rates custom prices change (F9).
async fn push(core: &std::sync::Arc<AppCore>) {
    profiles::push(core).await;
    match settings::load(&core.pool).await {
        Ok(loaded) => {
            let ui_scale = loaded.ui_scale;
            core.store.update::<Settings>(|s| *s = loaded);
            core.desktop.apply_ui_scale(ui_scale);
        }
        Err(error) => log::error!("cannot load the settings: {error}"),
    }
    prices::push(core).await;
}

/// Tells the user why a scan or an import failed: a toast saying why, except an expired session,
/// which sends the user to login with its own toast (F1).
async fn failed(core: &Arc<AppCore>, failure: Failure) -> IpcError {
    let (error, description) = match failure {
        Failure::Read(ReadError::Locked) => {
            log::info!("legacy import: Exilence CE is running");
            (
                internal("Exilence CE holds its data open"),
                MessageKey::ErrorLegacyRunning.into(),
            )
        }
        Failure::Read(error) => (
            internal(format!("legacy data unreadable: {error}")),
            MessageKey::ErrorLegacyUnreadable.into(),
        ),
        Failure::Command(error) => {
            log::warn!("legacy import failed: {error}");
            let description = error.message();
            (error, description)
        }
    };
    if error == IpcError::SessionExpired {
        auth::send_to_login(core).await;
        return error;
    }
    state::push(
        core,
        NotificationKind::Error,
        MessageKey::NotificationLegacyImportFailed.into(),
        Some(description),
    );
    error
}
