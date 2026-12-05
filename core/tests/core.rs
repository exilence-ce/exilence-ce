//! Core integration tests: command handlers directly on `exilence_core::AppCore`
//! with a real database in a temp directory (parity verification, layers).

// Test support code outside `#[test]` functions: a panic is the failure.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "core/auto_snapshot.rs"]
mod auto_snapshot;
#[path = "core/charts.rs"]
mod charts;
#[path = "core/custom_prices.rs"]
mod custom_prices;
#[path = "core/diagnostics.rs"]
mod diagnostics;
#[path = "core/fake_backend.rs"]
mod fake_backend;
#[path = "core/fake_ggg.rs"]
mod fake_ggg;
#[path = "core/group.rs"]
mod group;
#[path = "core/group_resilience.rs"]
mod group_resilience;
#[path = "core/items.rs"]
mod items;
#[path = "core/legacy_import.rs"]
mod legacy_import;
#[path = "core/login.rs"]
mod login;
#[path = "core/onboarding.rs"]
mod onboarding;
#[path = "core/overlay.rs"]
mod overlay;
#[path = "core/prices.rs"]
mod prices;
#[path = "core/profiles.rs"]
mod profiles;
#[path = "core/rate_limits.rs"]
mod rate_limits;
#[path = "core/session_start.rs"]
mod session_start;
#[path = "core/settings_page.rs"]
mod settings_page;
#[path = "core/sign_out.rs"]
mod sign_out;
#[path = "core/snapshot.rs"]
mod snapshot;
#[path = "core/snapshot_removal.rs"]
mod snapshot_removal;

use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Duration;

use exilence_core::desktop::{Desktop, SavePath};
use exilence_core::legacy_import::folders::LegacyFolder;
use exilence_core::{AppCore, Environment, db, internal, links, logging, settings, state};
use fake_ggg::{FakeClock, FakeJitter};
use ipc::command::{
    CancelSnapshot, CheckGroupName, CheckGroupNameArgs, Command, CompleteTour, CopyLoginLink,
    CreateGroup, CreateGroupArgs, CreateProfile, CreateProfileArgs, ExportCsv, ExportCsvArgs,
    ExportDiagnostics, GetChangelog, GetCredits, GetPriceTable, GetPriceTableArgs,
    GetProfileOptions, GetProfileOptionsArgs, GetState, GetStateArgs, JoinGroup, JoinGroupArgs,
    LeaveGroup, ListSnapshots, Log, LogArgs, LogLevel, MarkNotificationsRead, NoArgs,
    OpenIssueTemplate, OpenIssueTemplateArgs, OpenLink, OpenLinkArgs, OpenLogFolder,
    RemoveCustomPrice, RemoveCustomPriceArgs, RemoveProfile, RemoveProfileArgs, RemoveSnapshots,
    RemoveSnapshotsArgs, ResetIncome, RunLegacyImport, RunLegacyImportArgs, ScanLegacyImport,
    SetActiveProfile, SetActiveProfileArgs, SetCustomPrice, SetCustomPriceArgs, SetPlayerSelected,
    SetPlayerSelectedArgs, SettingsPatch, SignOut, SkipLegacyImport, StartLogin, StartLoginArgs,
    TakeSnapshot, UpdateProfile, UpdateProfileArgs, UpdateSettings, UpdateSettingsArgs,
};
use ipc::slices::{
    ExitAction, Notification, NotificationKind, Notifications, ReleaseChannel, Session, Settings,
    Update, UpdateState,
};
use ipc::{Event, IpcError, Message, MessageKey, SliceName};
use sqlx::SqlitePool;
use tempfile::TempDir;

/// Shared Tokio runtime for core integration tests.
fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Runtime::new().unwrap())
}

pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    runtime().block_on(future)
}

pub(crate) fn spawn<F>(future: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    runtime().spawn(future)
}

/// The tables of `client-schema.sql`.
const CLIENT_SCHEMA_TABLES: &[&str] = &[
    "accounts",
    "custom_prices",
    "item_definitions",
    "legacy_import",
    "login",
    "pending_removals",
    "profiles",
    "rate_limit_policies",
    "settings",
    "snapshot_tabs",
    "snapshots",
];

/// How long a test waits for an event or a condition.
const WAIT: Duration = Duration::from_secs(10);

/// Waits until `check` finds something; a timeout names the caller's line.
#[track_caller]
fn poll<T>(check: impl Fn() -> Option<T>) -> T {
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(std::time::Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The next event, which must be a toast.
fn next_toast(toasts: &mpsc::Receiver<Event>) -> ipc::slices::Toast {
    match toasts.recv_timeout(WAIT).expect("a toast") {
        Event::Toast(toast) => toast,
        event => panic!("not a toast: {event:?}"),
    }
}

/// How many requests for `url_path` `server` has received.
fn received(server: &wiremock::MockServer, url_path: &str) -> usize {
    block_on(server.received_requests())
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == url_path)
        .count()
}

/// Where every test of this process logs (F20): the log is process-wide.
fn log_dir() -> &'static std::path::Path {
    static DIR: OnceLock<TempDir> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        logging::init(dir.path()).unwrap();
        dir
    })
    .path()
}

/// A `wiremock` server for this test alone, on a port no earlier server of
/// this process had. An earlier test's background work outlives it (its
/// app's tasks run on the shared runtime) and may still call that test's
/// GGG or poe.ninja: `MockServer::start` would hand it a pooled server a
/// later test now uses, and a port the OS hands out again would reach a
/// later test's server; either eats that test's one-time answers.
async fn mock_server() -> wiremock::MockServer {
    /// Below the ephemeral ranges of Linux (from 32768), macOS and Windows
    /// (from 49152), so the OS never hands these ports out by itself.
    const PORTS: std::ops::Range<u32> = 20_000..32_000;
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    // Each process starts elsewhere, so parallel test processes rarely meet.
    let start = std::process::id().wrapping_mul(7919);
    let listener = loop {
        let n = start.wrapping_add(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let port = PORTS.start + n % PORTS.len() as u32;
        if let Ok(listener) = std::net::TcpListener::bind(("127.0.0.1", port as u16)) {
            break listener;
        }
    };
    wiremock::MockServer::builder()
        .listener(listener)
        .start()
        .await
}

/// No backend listens here.
const NO_BACKEND: &str = "http://127.0.0.1:1";
/// No GGG listens here.
const NO_GGG: &str = "http://127.0.0.1:1";
/// No poe.ninja listens here.
const NO_NINJA: &str = "http://127.0.0.1:1";
/// No GitHub listens here.
const NO_GITHUB: &str = "http://127.0.0.1:1";

/// The desktop as the core sees it: records instead of opening a browser,
/// writing the clipboard or opening a folder; the save dialog answers with
/// [`FakeDesktop::save_to`].
#[derive(Default)]
struct FakeDesktop {
    opened: Mutex<Vec<String>>,
    copied: Mutex<Vec<String>>,
    opened_dirs: Mutex<Vec<std::path::PathBuf>>,
    /// Where the user saves; `None` cancels the dialog.
    save_to: Mutex<Option<std::path::PathBuf>>,
    /// The file names the save dialog suggested.
    suggested: Mutex<Vec<String>>,
}

impl Desktop for FakeDesktop {
    fn open_url(&self, url: &str) -> Result<(), String> {
        self.opened.lock().unwrap().push(url.to_owned());
        Ok(())
    }

    fn copy_text(&self, text: &str) -> Result<(), String> {
        self.copied.lock().unwrap().push(text.to_owned());
        Ok(())
    }

    fn open_dir(&self, dir: &std::path::Path) -> Result<(), String> {
        self.opened_dirs.lock().unwrap().push(dir.to_owned());
        Ok(())
    }

    fn save_path(&self, file_name: String) -> SavePath {
        self.suggested.lock().unwrap().push(file_name);
        let path = self.save_to.lock().unwrap().clone();
        Box::pin(async move { Ok(path) })
    }
}

/// What a harness's app talks to besides the desktop.
#[derive(Clone)]
struct Fakes {
    backend_url: String,
    ggg_url: String,
    ninja_url: String,
    github_raw_url: String,
    clock: Arc<FakeClock>,
    jitter: Arc<FakeJitter>,
    /// The legacy folders the legacy import scans (F21); none by default,
    /// so no test reads this machine's.
    legacy_folders: Vec<LegacyFolder>,
    /// Whether the copy offers the release channel; an `.rpm` or distro
    /// package does not (ADR 0006).
    channel_choice: bool,
}

impl Default for Fakes {
    fn default() -> Self {
        Self {
            backend_url: NO_BACKEND.to_owned(),
            ggg_url: NO_GGG.to_owned(),
            ninja_url: NO_NINJA.to_owned(),
            github_raw_url: NO_GITHUB.to_owned(),
            clock: FakeClock::new(),
            jitter: FakeJitter::new(),
            legacy_folders: Vec::new(),
            channel_choice: true,
        }
    }
}

/// The app on `AppCore` in a temp directory, with a fake desktop.
struct Harness {
    core: Arc<AppCore>,
    dir: TempDir,
    desktop: Arc<FakeDesktop>,
    fakes: Fakes,
}

impl Harness {
    fn new() -> Self {
        Self::with(Fakes::default())
    }

    /// With the backend at `url`.
    fn with_backend(url: &str) -> Self {
        Self::with(Fakes {
            backend_url: url.to_owned(),
            ..Fakes::default()
        })
    }

    fn with(fakes: Fakes) -> Self {
        Self::open(tempfile::tempdir().unwrap(), fakes)
    }

    /// The app on the database in `dir`, as at a start.
    fn open(dir: TempDir, fakes: Fakes) -> Self {
        log_dir();
        let pool = block_on(db::open(dir.path())).unwrap();
        let desktop = Arc::new(FakeDesktop::default());
        let environment = Environment {
            backend_url: fakes.backend_url.clone(),
            ggg_url: fakes.ggg_url.clone(),
            ninja_url: fakes.ninja_url.clone(),
            github_raw_url: fakes.github_raw_url.clone(),
            clock: fakes.clock.clone(),
            jitter: fakes.jitter.clone(),
            desktop: desktop.clone(),
            legacy_folders: fakes.legacy_folders.clone(),
        };
        let core = block_on(AppCore::open(
            pool,
            environment,
            dir.path().to_path_buf(),
            log_dir().to_path_buf(),
            "gpui-test".to_owned(),
            fakes.channel_choice,
        ))
        .unwrap();
        Self {
            core,
            dir,
            desktop,
            fakes,
        }
    }

    /// Quits cleanly and starts again on the same database, with the same
    /// fakes.
    fn restart(self) -> Self {
        block_on(exilence_core::diagnostics::mark_clean_exit(&self.core.pool));
        self.crash()
    }

    /// Ends without a clean exit, as a crash does, and starts again on the
    /// same database, with the same fakes.
    fn crash(self) -> Self {
        let Self {
            core, dir, fakes, ..
        } = self;
        drop(core);
        Self::open(dir, fakes)
    }

    /// Runs command `C` directly against `AppCore`.
    fn invoke<C: Command>(&self, args: &C::Args) -> Result<C::Output, IpcError> {
        let value = serde_json::to_value(args).unwrap();
        let out = block_on(dispatch(&self.core, C::NAME, value))?;
        Ok(serde_json::from_value(out).unwrap())
    }

    /// Collects the events emitted under `name` from now on.
    fn events(&self, name: &str) -> mpsc::Receiver<Event> {
        let mut rx = self.core.subscribe();
        let (tx, out) = mpsc::channel();
        let target = name.to_owned();
        spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(event) if event.name() == target => {
                        if tx.send(event).is_err() {
                            break;
                        }
                    }
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        out
    }

    fn core(&self) -> Arc<AppCore> {
        Arc::clone(&self.core)
    }

    fn pool(&self) -> SqlitePool {
        self.core.pool.clone()
    }

    /// The characters' leagues, once the session start's GGG part loaded
    /// them.
    #[track_caller]
    fn wait_for_characters(&self) -> Vec<String> {
        poll(|| Some(self.core().characters.leagues()).filter(|l| !l.is_empty()))
    }

    /// Waits until the session start's GGG part has loaded the characters,
    /// the stash tab list and the prices: the session is ready (F3). What
    /// it does after that starts nothing a test waits for.
    #[track_caller]
    fn wait_for_ready(&self) {
        poll(|| self.core().store.read(|s: &Session| s.ready).then_some(()));
    }

    /// With a stored Login, as at a launch: see [`WithLogin`].
    fn with_login() -> WithLogin {
        WithLogin {
            fakes: Fakes::default(),
            ggg_expires_at: fake_backend::ACCESS_TOKEN_EXPIRES_AT,
            profiles: None,
        }
    }
}

/// Builds a [`Harness`] signed in as at a launch: a stored Login of the
/// fake backend's account, whose GGG token expires at
/// [`fake_backend::ACCESS_TOKEN_EXPIRES_AT`]. The backend, GGG and
/// poe.ninja are unreachable, and the account has no Profile, unless set.
#[must_use]
struct WithLogin {
    fakes: Fakes,
    ggg_expires_at: i64,
    /// The Profiles and the active one's id.
    profiles: Option<(Vec<wire::v1::Profile>, String)>,
}

impl WithLogin {
    fn backend(mut self, url: &str) -> Self {
        url.clone_into(&mut self.fakes.backend_url);
        self
    }

    fn ggg(mut self, url: &str) -> Self {
        url.clone_into(&mut self.fakes.ggg_url);
        self
    }

    fn ninja(mut self, url: &str) -> Self {
        url.clone_into(&mut self.fakes.ninja_url);
        self
    }

    fn clock(mut self, clock: Arc<FakeClock>) -> Self {
        self.fakes.clock = clock;
        self
    }

    fn legacy_folders(mut self, folders: Vec<LegacyFolder>) -> Self {
        self.fakes.legacy_folders = folders;
        self
    }

    fn ggg_expires_at(mut self, at: i64) -> Self {
        self.ggg_expires_at = at;
        self
    }

    /// `profiles` with `active` the active one, stored as a `StartSession`
    /// would and pushed.
    fn profiles(mut self, profiles: &[wire::v1::Profile], active: &str) -> Self {
        self.profiles = Some((profiles.to_vec(), active.to_owned()));
        self
    }

    fn build(self) -> Harness {
        let dir = tempfile::tempdir().unwrap();
        block_on(async {
            let pool = db::open(dir.path()).await?;
            sqlx::query("INSERT INTO accounts (id, name) VALUES (?1, ?2)")
                .bind(fake_backend::ACCOUNT_ID)
                .bind(fake_backend::ACCOUNT_NAME)
                .execute(&pool)
                .await?;
            sqlx::query(
                "INSERT INTO login \
                 (id, account_id, session_token, ggg_access_token, ggg_expires_at) \
                 VALUES (1, ?1, ?2, ?3, ?4)",
            )
            .bind(fake_backend::ACCOUNT_ID)
            .bind(fake_backend::SESSION_TOKEN)
            .bind(fake_backend::ACCESS_TOKEN)
            .bind(self.ggg_expires_at)
            .execute(&pool)
            .await?;
            pool.close().await;
            Ok::<_, Box<dyn std::error::Error>>(())
        })
        .unwrap();
        let harness = Harness::open(dir, self.fakes);
        if let Some((stored, active)) = &self.profiles {
            block_on(async {
                exilence_core::profiles::replace(
                    &harness.pool(),
                    fake_backend::ACCOUNT_ID,
                    stored,
                    active,
                )
                .await
                .unwrap();
                exilence_core::profiles::push(&harness.core()).await;
            });
        }
        harness
    }
}

async fn dispatch(
    core: &Arc<AppCore>,
    name: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, IpcError> {
    let out = match name {
        GetState::NAME => {
            let a: GetStateArgs = serde_json::from_value(args).map_err(internal)?;
            serde_json::to_value(core.store.get(&a.slices)).map_err(internal)?
        }
        Log::NAME => {
            let a: LogArgs = serde_json::from_value(args).map_err(internal)?;
            let level = match a.level {
                LogLevel::Error => log::Level::Error,
                LogLevel::Warn => log::Level::Warn,
                LogLevel::Info => log::Level::Info,
                LogLevel::Debug => log::Level::Debug,
            };
            log::log!(target: "ui", level, "{}", a.message);
            serde_json::Value::Null
        }
        MarkNotificationsRead::NAME => {
            core.store.update::<Notifications>(|n| n.unread = 0);
            serde_json::Value::Null
        }
        UpdateSettings::NAME => {
            let a: UpdateSettingsArgs = serde_json::from_value(args).map_err(internal)?;
            let entries = settings::save(&core.pool, &a.patch).await?;
            let old = core.store.read(Settings::clone);
            let mut merged = Ok(());
            core.store
                .update::<Settings>(|s| merged = settings::merge(s, entries));
            merged.map_err(internal)?;
            exilence_core::auto_snapshot::settings_changed(core, &old);
            if let Some(on) = a.patch.debug_mode {
                exilence_core::diagnostics::set_debug_mode(core, on);
            }
            if a.patch.chart_time_span.is_some() {
                exilence_core::charts::push(core).await;
            }
            serde_json::Value::Null
        }
        OpenLink::NAME => {
            let a: OpenLinkArgs = serde_json::from_value(args).map_err(internal)?;
            links::open(&a.target).map_err(internal)?;
            serde_json::Value::Null
        }
        OpenIssueTemplate::NAME => {
            let a: OpenIssueTemplateArgs = serde_json::from_value(args).map_err(internal)?;
            let target = exilence_core::github::issue_template_url(
                exilence_core::github::REPOSITORY,
                a.template,
            );
            let url = links::allowed(&target)
                .ok_or_else(|| internal(format!("link not allowlisted: {target}")))?;
            core.desktop.open_url(url.as_str()).map_err(internal)?;
            serde_json::Value::Null
        }
        GetChangelog::NAME => {
            let text = core
                .github
                .file(exilence_core::github::CHANGELOG)
                .await
                .map_err(internal)?;
            serde_json::to_value(text).map_err(internal)?
        }
        GetCredits::NAME => {
            let text = core
                .github
                .file(exilence_core::github::CREDITS)
                .await
                .map_err(internal)?;
            serde_json::to_value(text).map_err(internal)?
        }
        CompleteTour::NAME => {
            let open_whats_new = !core.store.read(|s: &Settings| s.whats_new_shown);
            let entries = settings::save_tour_completed(&core.pool)
                .await
                .map_err(internal)?;
            let mut merged = Ok(());
            core.store
                .update::<Settings>(|s| merged = settings::merge(s, entries));
            merged.map_err(internal)?;
            serde_json::to_value(open_whats_new).map_err(internal)?
        }
        StartLogin::NAME => {
            let a: StartLoginArgs = serde_json::from_value(args).map_err(internal)?;
            exilence_core::auth::start_login(core, a.platform).await?;
            serde_json::Value::Null
        }
        CopyLoginLink::NAME => {
            exilence_core::auth::copy_login_link(core);
            serde_json::Value::Null
        }
        SignOut::NAME => {
            exilence_core::auth::sign_out(core).await?;
            serde_json::Value::Null
        }
        ExportCsv::NAME => {
            let a: ExportCsvArgs = serde_json::from_value(args).map_err(internal)?;
            exilence_core::csv_export::export(core, &a.row_keys).await?;
            serde_json::Value::Null
        }
        ExportDiagnostics::NAME => {
            exilence_core::diagnostics::export(core).await?;
            serde_json::Value::Null
        }
        OpenLogFolder::NAME => {
            exilence_core::diagnostics::open_log_folder(core)?;
            serde_json::Value::Null
        }
        TakeSnapshot::NAME => {
            exilence_core::snapshot::start(core).await?;
            serde_json::Value::Null
        }
        CancelSnapshot::NAME => {
            exilence_core::snapshot::cancel(core);
            serde_json::Value::Null
        }
        ResetIncome::NAME => {
            exilence_core::net_worth::reset_income(core).await;
            serde_json::Value::Null
        }
        ListSnapshots::NAME => {
            let list = exilence_core::snapshot_removal::list(core).await?;
            serde_json::to_value(list).map_err(internal)?
        }
        RemoveSnapshots::NAME => {
            let a: RemoveSnapshotsArgs = serde_json::from_value(args).map_err(internal)?;
            exilence_core::snapshot_removal::remove(core, a.snapshot_ids).await?;
            serde_json::Value::Null
        }
        GetProfileOptions::NAME => {
            let a: GetProfileOptionsArgs = serde_json::from_value(args).map_err(internal)?;
            let opts = exilence_core::profiles::options(core, a.league).await?;
            serde_json::to_value(opts).map_err(internal)?
        }
        CreateProfile::NAME => {
            let a: CreateProfileArgs = serde_json::from_value(args).map_err(internal)?;
            exilence_core::profiles::create(core, a.profile).await?;
            serde_json::Value::Null
        }
        UpdateProfile::NAME => {
            let a: UpdateProfileArgs = serde_json::from_value(args).map_err(internal)?;
            exilence_core::profiles::update(core, a.profile).await?;
            serde_json::Value::Null
        }
        SetActiveProfile::NAME => {
            let a: SetActiveProfileArgs = serde_json::from_value(args).map_err(internal)?;
            exilence_core::profiles::set_active(core, a.profile_id).await?;
            serde_json::Value::Null
        }
        RemoveProfile::NAME => {
            let a: RemoveProfileArgs = serde_json::from_value(args).map_err(internal)?;
            exilence_core::profiles::remove(core, a.profile_id).await?;
            serde_json::Value::Null
        }
        GetPriceTable::NAME => {
            let a: GetPriceTableArgs = serde_json::from_value(args).map_err(internal)?;
            let rows = exilence_core::prices::price_table(core, &a.price_league).await?;
            serde_json::to_value(rows).map_err(internal)?
        }
        SetCustomPrice::NAME => {
            let a: SetCustomPriceArgs = serde_json::from_value(args).map_err(internal)?;
            exilence_core::prices::set_custom_price(core, &a.price_league, a.key, a.value).await?;
            serde_json::Value::Null
        }
        RemoveCustomPrice::NAME => {
            let a: RemoveCustomPriceArgs = serde_json::from_value(args).map_err(internal)?;
            exilence_core::prices::remove_custom_price(core, &a.price_league, a.key).await?;
            serde_json::Value::Null
        }
        ScanLegacyImport::NAME => {
            exilence_core::legacy_import::scan_command(core).await?;
            serde_json::Value::Null
        }
        RunLegacyImport::NAME => {
            let a: RunLegacyImportArgs = serde_json::from_value(args).map_err(internal)?;
            exilence_core::legacy_import::run(core, a.account_names).await?;
            serde_json::Value::Null
        }
        SkipLegacyImport::NAME => {
            exilence_core::legacy_import::skip(core).await?;
            serde_json::Value::Null
        }
        CheckGroupName::NAME => {
            let a: CheckGroupNameArgs = serde_json::from_value(args).map_err(internal)?;
            let ok = exilence_core::group::check_name(core, a.name).await?;
            serde_json::to_value(ok).map_err(internal)?
        }
        CreateGroup::NAME => {
            let a: CreateGroupArgs = serde_json::from_value(args).map_err(internal)?;
            exilence_core::group::enter(core, exilence_core::group::Entry::Create, a.group).await?;
            serde_json::Value::Null
        }
        JoinGroup::NAME => {
            let a: JoinGroupArgs = serde_json::from_value(args).map_err(internal)?;
            exilence_core::group::enter(core, exilence_core::group::Entry::Join, a.group).await?;
            serde_json::Value::Null
        }
        LeaveGroup::NAME => {
            exilence_core::group::leave(core).await?;
            serde_json::Value::Null
        }
        SetPlayerSelected::NAME => {
            let a: SetPlayerSelectedArgs = serde_json::from_value(args).map_err(internal)?;
            exilence_core::group::set_player_selected(core, &a.account_id, a.selected).await;
            serde_json::Value::Null
        }
        other => return Err(internal(format!("unsupported test command: {other}"))),
    };
    Ok(out)
}

#[test]
fn command_pushes_its_slice_whole() {
    let harness = Harness::new();
    let unread = Notification {
        id: 1,
        at: 1_700_000_000_000,
        kind: NotificationKind::Info,
        message: Message::new(MessageKey::ErrorOffline),
        description: None,
    };
    harness.core().store.update::<Notifications>(|n| {
        n.newest.push(unread.clone());
        n.unread = 1;
    });
    let events = harness.events(SliceName::Notifications.event_name());

    harness.invoke::<MarkNotificationsRead>(&NoArgs {}).unwrap();

    let expected = Notifications {
        newest: vec![unread],
        unread: 0,
    };
    let event = events.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(event, Event::Notifications(expected.clone()));
    let state = harness
        .invoke::<GetState>(&GetStateArgs {
            slices: vec![SliceName::Notifications, SliceName::Session],
        })
        .unwrap();
    assert_eq!(
        state,
        [
            Event::Notifications(expected),
            Event::Session(Default::default())
        ]
    );
}

#[test]
fn f18_notification_times_come_from_the_clock() {
    let harness = Harness::new();
    let core = harness.core();
    let notify = || {
        state::push(
            &core,
            NotificationKind::Info,
            Message::new(MessageKey::ErrorOffline),
            None,
        )
    };
    notify();
    harness.fakes.clock.advance(1_500);
    notify();
    let times: Vec<i64> = core
        .store
        .read(|n: &Notifications| n.newest.iter().map(|n| n.at).collect());
    assert_eq!(times, [fake_ggg::START + 1_500, fake_ggg::START]);
}

#[test]
fn get_state_returns_every_slice_in_order() {
    let harness = Harness::new();
    let state = harness
        .invoke::<GetState>(&GetStateArgs {
            slices: SliceName::ALL.to_vec(),
        })
        .unwrap();
    let names: Vec<_> = state.iter().map(Event::name).collect();
    let expected: Vec<_> = SliceName::ALL.iter().map(|s| s.event_name()).collect();
    assert_eq!(names, expected);
}

#[test]
fn database_holds_every_table_of_the_client_schema() {
    let harness = Harness::new();
    let pool = harness.pool();
    let tables: Vec<String> = block_on(
        sqlx::query_scalar(
            "SELECT name FROM sqlite_schema WHERE type = 'table' \
             AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
             AND name NOT LIKE '\\_sqlx\\_%' ESCAPE '\\' ORDER BY name",
        )
        .fetch_all(&pool),
    )
    .unwrap();
    assert_eq!(tables, CLIENT_SCHEMA_TABLES);

    // The migration is the schema: it creates exactly these tables.
    let migration = include_str!("../migrations/0001_initial.sql");
    let mut created: Vec<&str> = migration
        .lines()
        .filter_map(|line| line.strip_prefix("CREATE TABLE "))
        .filter_map(|rest| rest.split_whitespace().next())
        .collect();
    created.sort_unstable();
    assert_eq!(created, CLIENT_SCHEMA_TABLES);

    let (foreign_keys, journal_mode): (i64, String) = block_on(async {
        let foreign_keys = sqlx::query_scalar("PRAGMA foreign_keys")
            .fetch_one(&pool)
            .await
            .unwrap();
        let journal_mode = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&pool)
            .await
            .unwrap();
        (foreign_keys, journal_mode)
    });
    assert_eq!((foreign_keys, journal_mode.as_str()), (1, "wal"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(harness.dir.path().join(db::FILE_NAME))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn database_of_a_newer_version_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    block_on(async {
        let pool = db::open(dir.path()).await.unwrap();
        sqlx::query(
            "INSERT INTO _sqlx_migrations \
             (version, description, success, checksum, execution_time) \
             VALUES (9999, 'from the future', 1, x'00', 0)",
        )
        .execute(&pool)
        .await
        .unwrap();
        pool.close().await;
        let error = db::open(dir.path()).await.unwrap_err();
        assert!(
            matches!(error, db::OpenError::NewerVersion { migration: 9999 }),
            "{error}"
        );
    });
}

fn update_settings(harness: &Harness, patch: SettingsPatch) {
    harness
        .invoke::<UpdateSettings>(&UpdateSettingsArgs { patch })
        .unwrap();
}

fn settings_slice(harness: &Harness) -> Settings {
    harness.core().store.read(Settings::clone)
}

#[test]
fn f15_exit_action_and_nav_drawer_are_stored_and_survive_a_restart() {
    let harness = Harness::new();
    assert_eq!(settings_slice(&harness), Settings::default());
    let events = harness.events(SliceName::Settings.event_name());

    update_settings(
        &harness,
        SettingsPatch {
            nav_drawer_open: Some(true),
            ..SettingsPatch::default()
        },
    );
    update_settings(
        &harness,
        SettingsPatch {
            exit_action: Some(ExitAction::Exit),
            ..SettingsPatch::default()
        },
    );

    let expected = Settings {
        exit_action: ExitAction::Exit,
        nav_drawer_open: true,
        ..Settings::default()
    };
    events.recv_timeout(Duration::from_secs(5)).unwrap();
    let event = events.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(event, Event::Settings(expected.clone()));
    let rows: Vec<(String, String)> = block_on(
        sqlx::query_as("SELECT key, value FROM settings ORDER BY key").fetch_all(&harness.pool()),
    )
    .unwrap();
    assert_eq!(
        rows,
        [
            // The crash marker while running (F20).
            ("clean_exit".to_owned(), "false".to_owned()),
            ("exit_action".to_owned(), r#""exit""#.to_owned()),
            ("nav_drawer_open".to_owned(), "true".to_owned()),
        ]
    );

    let harness = harness.restart();
    assert_eq!(settings_slice(&harness), expected);
}

fn update_slice(harness: &Harness) -> Update {
    harness.core().store.read(Update::clone)
}

#[test]
fn f16_release_channel_change_takes_effect_after_a_restart() {
    let harness = Harness::new();
    assert_eq!(update_slice(&harness).channel, ReleaseChannel::Latest);

    update_settings(
        &harness,
        SettingsPatch {
            release_channel: Some(ReleaseChannel::Beta),
            ..SettingsPatch::default()
        },
    );
    // Stored and shown in the setting, but this run keeps checking Latest
    // Stable.
    assert_eq!(
        settings_slice(&harness).release_channel,
        ReleaseChannel::Beta
    );
    assert_eq!(update_slice(&harness).channel, ReleaseChannel::Latest);

    let harness = harness.restart();
    assert_eq!(
        update_slice(&harness),
        Update {
            channel: ReleaseChannel::Beta,
            state: UpdateState::None,
            channel_choice: true,
        }
    );
}

/// An `.rpm` offers no release channel (ADR 0006): whatever is stored, it
/// checks Latest Stable.
#[test]
fn f16_a_copy_without_a_channel_choice_checks_latest_stable() {
    let mut harness = Harness::new();
    update_settings(
        &harness,
        SettingsPatch {
            release_channel: Some(ReleaseChannel::Beta),
            ..SettingsPatch::default()
        },
    );
    harness.fakes.channel_choice = false;

    let harness = harness.restart();
    assert_eq!(
        update_slice(&harness),
        Update {
            channel: ReleaseChannel::Latest,
            state: UpdateState::None,
            channel_choice: false,
        }
    );
}

#[test]
fn f17_stored_setting_that_does_not_fit_keeps_its_default() {
    let dir = tempfile::tempdir().unwrap();
    let loaded = block_on(async {
        let pool = db::open(dir.path()).await.unwrap();
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES \
             ('exit_action', '\"close\"'), ('nav_drawer_open', 'true'), ('clean_exit', 'false')",
        )
        .execute(&pool)
        .await
        .unwrap();
        settings::load(&pool).await.unwrap()
    });
    assert_eq!(
        loaded,
        Settings {
            nav_drawer_open: true,
            ..Settings::default()
        }
    );
}

#[test]
fn f15_open_link_opens_only_allowlisted_https_hosts() {
    let harness = Harness::new();
    for target in [
        "http://ko-fi.com/ExilenceCE",
        "https://example.com/",
        "https://ko-fi.com.example.com/",
        "https://ko-fi.com@example.com/",
        "https://user@ko-fi.com/",
        "https://ko-fi.com:8443/",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "ko-fi.com",
    ] {
        let error = harness
            .invoke::<OpenLink>(&OpenLinkArgs {
                target: target.to_owned(),
            })
            .unwrap_err();
        assert!(matches!(error, IpcError::Internal { .. }), "{target}");
        assert!(links::allowed(target).is_none(), "{target}");
    }
    for target in [ipc::links::KOFI, ipc::links::DISCORD, "https://KO-FI.com/x"] {
        assert!(links::allowed(target).is_some(), "{target}");
    }
}
