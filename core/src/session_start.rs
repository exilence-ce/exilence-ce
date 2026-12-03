//! The session start (client-background-work.md, session start): at launch
//! with a stored Login and right after sign-in. After the token check (D6)
//! the GGG part and the backend part run side by side, neither waiting for
//! the other, except that the GGG part of an account with no local Profile
//! yet waits until its Profiles are known ([`ProfilesKnown`]).
//!
//! - GGG part: loads the account's characters and their leagues through the
//!   GGG queue (F7). A failure shows a toast and retries after 45 s, unless
//!   the user was sent to login (F1). Without a local Profile it then waits
//!   for the `StartSession` answer and, while the legacy import is offered,
//!   for the user's answer.
//! - Backend part, silent outside a Group (D25, D26): `StartSession`, then
//!   its answer applied under the operation slot, then the pending Snapshot
//!   removals sent again (D5); an account in a Group then opens its Group
//!   stream as on a first join (F13). A failed `StartSession` retries with the
//!   backoff, without indicator or toast; meanwhile the app runs on its
//!   local Profile list.
//!
//! When `StartSession` finds no Profile, `profile 1` is created once both
//! parts are done (F2, [`profiles::create_first`]); when the legacy import
//! is offered, only after the user skips it (F21). When it finds Profiles
//! but no active one (`profile 1`'s activation failed), the backend part
//! makes the first one active ([`profiles::activate_first`]).
//!
//! After the characters, the GGG part loads the stash tab list of the
//! active Profile's league (F3), then prices of its price league (F5); a
//! price failure keeps the session going and the minute check retries it.
//! Then the session is ready (`session.ready`, F3).

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use ipc::slices::{LoginState, NotificationKind, Session};
use ipc::{IpcError, Message, MessageKey};
use tokio::sync::watch;
use wire::v1::{StartSessionRequest, StartSessionResponse};

use crate::AppCore;
use crate::auth::{self, TokenCheck};
use crate::backend;
use crate::ggg::Character;
use crate::prices::{self, CHECK_MS};
use crate::profiles;
use crate::scheduler::Deadline;
use crate::slot;
use crate::snapshot_removal;
use crate::stash_tabs;
use crate::state;
use crate::{auto_snapshot, group, internal, legacy_import};

/// The wait before the GGG part runs again after a failure (F1).
pub const GGG_RETRY_MS: i64 = 45_000;

/// The account's characters as GGG last sent them; memory only
/// (`client-schema.sql`).
#[derive(Default)]
pub struct Characters(Mutex<Vec<Character>>);

impl Characters {
    fn lock(&self) -> MutexGuard<'_, Vec<Character>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn list(&self) -> Vec<Character> {
        self.lock().clone()
    }

    pub fn set(&self, characters: Vec<Character>) {
        *self.lock() = characters;
    }

    /// The leagues of the characters, each once, in character order.
    pub fn leagues(&self) -> Vec<String> {
        let mut leagues: Vec<String> = Vec::new();
        for league in self.lock().iter().filter_map(|c| c.league.as_ref()) {
            if !leagues.contains(league) {
                leagues.push(league.clone());
            }
        }
        leagues
    }
}

/// The backend part's failed attempts since its last success, managed by
/// the app: n of the backoff.
#[derive(Default)]
pub struct BackendAttempts(AtomicU32);

/// The current session start, counted, and whether it knows the account's
/// Profiles: `StartSession` brought Profiles, or `profile 1` is due, or the
/// legacy import offer was answered (F2, F21); managed by the app. The GGG
/// part of an account with no local Profile waits for this
/// ([`wait_for_profiles`]) before its Profile's GGG data.
#[derive(Default)]
pub struct ProfilesKnown(watch::Sender<Start>);

#[derive(Clone, Copy, Default)]
struct Start {
    id: u64,
    profiles_known: bool,
}

impl ProfilesKnown {
    /// A new session start, or the end of the current one at sign-out: a
    /// GGG part still waiting for the previous one stands down.
    fn next(&self) -> u64 {
        let mut id = 0;
        self.0.send_modify(|start| {
            *start = Start {
                id: start.id + 1,
                profiles_known: false,
            };
            id = start.id;
        });
        id
    }

    fn current(&self) -> u64 {
        self.0.borrow().id
    }

    /// Session start `id` knows the account's Profiles; nothing once a
    /// newer one began.
    fn set(&self, id: u64) {
        self.0.send_if_modified(|start| {
            let set = start.id == id && !start.profiles_known;
            start.profiles_known |= set;
            set
        });
    }

    /// Whether session start `id` knows the account's Profiles, once it
    /// does; `false` once a newer one began.
    async fn wait(&self, id: u64) -> bool {
        let mut started = self.0.subscribe();
        let waited = started
            .wait_for(|start| start.id != id || start.profiles_known)
            .await
            .map(|start| start.id == id);
        // The sender lives as long as the app.
        waited.unwrap_or(false)
    }
}

/// The account's Profiles are known: the waiting GGG part of the current
/// session start goes on ([`ProfilesKnown`]).
pub fn profiles_known(core: &AppCore) {
    core.profiles_known.set(core.profiles_known.current());
}

/// Ends the current session start (sign-out, sent to login): its GGG part
/// no longer waits for the account's Profiles.
pub fn end(core: &AppCore) {
    core.profiles_known.next();
}

/// Starts a session: the token check, then the GGG part in the background
/// and the backend part.
pub async fn run(core: &Arc<AppCore>) {
    let start = core.profiles_known.next();
    core.scheduler.clear(Deadline::GggSessionRetry);
    core.scheduler.clear(Deadline::BackendSessionRetry);
    core.scheduler.set_in(Deadline::PriceCheck, CHECK_MS);
    set_ready(core, false);
    core.backend_attempts.0.store(0, Ordering::SeqCst);
    let token = auth::check_token(core).await;
    if token == TokenCheck::SentToLogin {
        return;
    }
    core.spawn({
        let bg = Arc::clone(core);
        async move { ggg_part(&bg, token, start).await }
    });
    backend_part(core).await;
}

/// The GGG part again, with its own token check: the 45 s retry.
pub async fn retry_ggg(core: &Arc<AppCore>) {
    let start = core.profiles_known.current();
    let token = auth::check_token(core).await;
    if token != TokenCheck::SentToLogin {
        ggg_part(core, token, start).await;
    }
}

/// The GGG part of session start `start`: loads the characters through the
/// GGG queue; without a local Profile, waits until the account's Profiles
/// are known ([`wait_for_profiles`]). A failure shows a toast and retries
/// after [`GGG_RETRY_MS`], unless the user was sent to login meanwhile.
async fn ggg_part(core: &Arc<AppCore>, token: TokenCheck, start: u64) {
    let loaded = match token {
        TokenCheck::Proceed => core
            .ggg
            .characters(core)
            .await
            .map_err(|error| IpcError::from(error).message()),
        TokenCheck::Expired | TokenCheck::SentToLogin => {
            Err(MessageKey::ErrorGggTokenExpired.into())
        }
    };
    match loaded {
        Ok(characters) => {
            log::info!("loaded {} characters", characters.len());
            core.characters.set(characters);
            if !wait_for_profiles(core, start).await {
                return;
            }
            // The leagues are known: the `Standard` fallback applies, and
            // `profile 1` may be due (F2).
            profiles::push(core).await;
            profiles::create_first(core).await;
            if let Some(league) = stash_tabs::active_league(core)
                && let Err(error) = stash_tabs::load(core, &league).await
            {
                return ggg_failed(core, IpcError::from(error).message());
            }
            prices::ensure_active(core).await;
            // Auto-snapshot is due first: whoever sees `session.ready` sees
            // the session start's due time.
            auto_snapshot::session_ready(core);
            set_ready(core, true);
            // The active Profile may have changed meanwhile.
            stash_tabs::follow_active(core);
        }
        Err(description) => ggg_failed(core, description),
    }
}

/// Whether the GGG part of session start `start` goes on to the active
/// Profile's data: at once when the account has a local Profile, otherwise
/// once its Profiles are known ([`ProfilesKnown`]). `false` when a newer
/// session start or a sign-out ended `start` meanwhile.
async fn wait_for_profiles(core: &AppCore, start: u64) -> bool {
    match profiles::any_stored(&core.pool).await {
        Ok(true) => return true,
        Ok(false) => {}
        Err(error) => log::error!("cannot load the profiles: {error}"),
    }
    core.profiles_known.wait(start).await
}

/// A failed GGG part: a toast and another attempt after [`GGG_RETRY_MS`],
/// unless the user was sent to login meanwhile.
fn ggg_failed(core: &AppCore, description: Message) {
    if !signed_in(core) {
        return;
    }
    log::warn!(
        "the session's GGG data did not load ({}); retrying in 45 s",
        description.key.id()
    );
    state::push(
        core,
        NotificationKind::Error,
        MessageKey::NotificationSessionStartFailed.into(),
        Some(description),
    );
    core.scheduler
        .set_in(Deadline::GggSessionRetry, GGG_RETRY_MS);
}

pub(crate) fn signed_in(core: &AppCore) -> bool {
    core.store
        .read(|s: &Session| s.login == LoginState::SignedIn)
}

/// Pushes whether the session is ready (F3); never while signed out.
fn set_ready(core: &AppCore, ready: bool) {
    core.store.update::<Session>(|s| {
        s.ready = ready && s.login == LoginState::SignedIn;
    });
}

/// The backend part: `StartSession`, then its answer applied under the
/// operation slot, then the first Profile made active when the answer has
/// Profiles but no active one (F2), then the account's pending Snapshot
/// removals sent again (D5); the Group stream when the account is in a
/// Group (F13); the legacy import offer (F21); `profile 1` when the
/// account has no Profile and no offer waits for an answer (F2). The
/// Profiles are known ([`ProfilesKnown`]) once the answer with Profiles is
/// applied and the first one made active if needed, or `profile 1` is due.
/// A backend failure of `StartSession` or of the activation goes through
/// [`backend_failed`].
pub async fn backend_part(core: &Arc<AppCore>) {
    let start = core.profiles_known.current();
    let response = match start_session(core).await {
        Ok(Some(response)) => response,
        // Signed out meanwhile.
        Ok(None) => return,
        Err(error) => return backend_failed(core, error).await,
    };
    core.backend_attempts.0.store(0, Ordering::SeqCst);
    log::info!("session started on the backend");
    let no_profile = response.profiles.is_empty();
    let no_active = response.active_profile_id.is_empty();
    let in_group = response.group_name.is_some();
    if let Err(error) = apply(core, response).await {
        log::error!("cannot apply the session start: {error}");
        // The GGG part goes on with the local Profiles.
        return core.profiles_known.set(start);
    }
    if !no_profile {
        let activated = match no_active {
            true => profiles::activate_first(core).await,
            false => Ok(()),
        };
        // Also when the activation failed: the retry activates one.
        core.profiles_known.set(start);
        if let Err(error) = activated {
            return backend_failed(core, error).await;
        }
    }
    snapshot_removal::send_pending(core).await;
    // A restarted client rejoins as on a first join (F13).
    if in_group && signed_in(core) {
        group::rejoin(core).await;
    }
    let offered = legacy_import::offer_after_session_start(core).await;
    if no_profile && !offered {
        core.first_profile.set_due();
        core.profiles_known.set(start);
        profiles::create_first(core).await;
    }
}

/// A failed backend call of the backend part: `SESSION_EXPIRED` sends the
/// user to login; `SUPERSEDED` leaves the client offline until restarted;
/// any other failure is only logged and the backend part retried after the
/// backoff.
pub(crate) async fn backend_failed(core: &Arc<AppCore>, error: IpcError) {
    match error {
        IpcError::SessionExpired => auth::send_to_login(core).await,
        IpcError::Superseded => {}
        error => {
            let failed = core.backend_attempts.0.fetch_add(1, Ordering::SeqCst);
            let wait = core.scheduler.backoff(failed);
            log::info!("session start on the backend failed ({error}); retrying in {wait} ms");
            core.scheduler
                .set_in(Deadline::BackendSessionRetry, wait);
        }
    }
}

/// `StartSession` with the stored Login's session token; `None` without a
/// Login.
pub(crate) async fn start_session(core: &Arc<AppCore>) -> Result<Option<StartSessionResponse>, IpcError> {
    core.backend.check_superseded()?;
    let session_token: Option<String> = sqlx::query_scalar("SELECT session_token FROM login")
        .fetch_optional(&core.pool)
        .await
        .map_err(internal)?;
    let Some(session_token) = session_token else {
        return Ok(None);
    };
    let request = backend::request(
        "StartSession",
        StartSessionRequest {
            client_version: env!("CARGO_PKG_VERSION").to_owned(),
        },
        Some(&session_token),
    );
    match core.backend.session().start_session(request).await {
        Ok(response) => Ok(Some(response.into_inner())),
        Err(status) => Err(backend::failure(core, &status)),
    }
}

/// Applies a `StartSession` answer under the operation slot: the account's
/// name, and its Profile list and active Profile replace the local ones
/// (`client-schema.sql`). Pushes `session` and `profiles`. Nothing once the
/// user was sent to login meanwhile.
pub(crate) async fn apply(
    core: &Arc<AppCore>,
    response: StartSessionResponse,
) -> Result<(), sqlx::Error> {
    let Some(account) = response.account else {
        log::warn!("StartSession answered without the account");
        return Ok(());
    };
    let _held = slot::hold(core).await;
    if !signed_in(core) {
        return Ok(());
    }
    sqlx::query("UPDATE accounts SET name = ?2 WHERE id = ?1")
        .bind(&account.id)
        .bind(&account.name)
        .execute(&core.pool)
        .await?;
    profiles::replace(
        &core.pool,
        &account.id,
        &response.profiles,
        &response.active_profile_id,
    )
    .await?;
    core.store.update::<Session>(|s| {
        if s.login == LoginState::SignedIn {
            s.account_name = Some(account.name);
        }
    });
    profiles::push(core).await;
    Ok(())
}
