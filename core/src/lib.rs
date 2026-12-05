pub mod auth;
pub mod auto_snapshot;
pub mod backend;
pub mod charts;
pub mod clock;
pub mod csv_export;
pub mod db;
pub mod desktop;
pub mod diagnostics;
pub mod ggg;
pub mod github;
pub mod group;
pub mod group_connection;
pub mod group_upload_queue;
pub mod items;
pub mod legacy_import;
pub mod links;
pub mod logging;
pub mod net_worth;
pub mod prices;
pub mod process;
pub mod profiles;
pub mod reset;
pub mod scheduler;
pub mod session_start;
pub mod settings;
pub mod slot;
pub mod snapshot;
pub mod snapshot_removal;
pub mod stash_tabs;
pub mod state;

use std::fmt::Display;
use std::path::PathBuf;
use std::sync::Arc;

use ipc::slices::{
    Charts, Group, Items, LoginState, NetWorth, Prices, Profiles, ReleaseChannel, Session, Status,
    Update,
};
use ipc::{Event, IpcError};
use sqlx::SqlitePool;
use tokio::sync::broadcast;

use crate::backend::Backend;
use crate::clock::Clock;
use crate::desktop::Desktop;
use crate::ggg::Ggg;
use crate::scheduler::{Deadline, Jitter, Scheduler};
use crate::state::Pushing;

/// A distro package (AUR) installed this copy: built with `distro-package`.
/// Its package manager updates it, so the app never does (F16), and its
/// system-wide desktop entry declares the deep link.
pub const DISTRO_PACKAGE: bool = cfg!(feature = "distro-package");

/// What the core talks to outside the app; tests replace each.
pub struct Environment {
    /// The backend's gRPC URL, [`backend::URL`] in the app.
    pub backend_url: String,
    /// GGG's API, [`ggg::API_URL`] in the app.
    pub ggg_url: String,
    /// poe.ninja, [`ninja::API_URL`] in the app.
    pub ninja_url: String,
    /// GitHub's raw files, [`github::RAW_URL`] in the app.
    pub github_raw_url: String,
    pub clock: Arc<dyn Clock>,
    /// The backoff's random factor.
    pub jitter: Arc<dyn Jitter>,
    pub desktop: Arc<dyn Desktop>,
    /// The legacy folders the legacy import reads (F21), this OS's in the
    /// app.
    pub legacy_folders: Vec<legacy_import::folders::LegacyFolder>,
}

/// Shared application core state, independent of any UI toolkit.
pub struct AppCore {
    pub pool: SqlitePool,
    pub store: state::Store,
    pub income: net_worth::Income,
    pub scheduler: Scheduler,
    pub slot: slot::OperationSlot,
    pub backend: Backend,
    pub ggg: Ggg,
    pub ninja: ninja::Ninja,
    pub github: github::Github,
    pub price_tables: prices::PriceTables,
    pub pushing_prices: Pushing<Prices>,
    pub pushing_items: Pushing<Items>,
    pub pushing_net_worth: Pushing<NetWorth>,
    pub pushing_charts: Pushing<Charts>,
    pub pushing_profiles: Pushing<Profiles>,
    pub pushing_group: Pushing<Group>,
    pub items_cache: items::Cache,
    pub first_profile: profiles::FirstProfile,
    pub characters: session_start::Characters,
    pub stash_tabs: stash_tabs::StashTabs,
    pub snapshot_control: snapshot::Control,
    pub backend_attempts: session_start::BackendAttempts,
    pub profiles_known: session_start::ProfilesKnown,
    pub groups: group::Groups,
    pub group_connection: group_connection::GroupConnection,
    pub upload_queue: group_upload_queue::UploadQueue,
    pub legacy_folders: legacy_import::LegacyFolders,
    pub auth: auth::Auth,
    pub desktop: Arc<dyn Desktop>,
    pub data_dir: PathBuf,
    pub log_dir: PathBuf,
    pub runtime_info: String,
    pub startup_hardware_acceleration: bool,
    pub runtime: tokio::runtime::Handle,
}

impl AppCore {
    /// Initializes the core services, restores stored state, and opens the
    /// database-backed caches. Must run inside a Tokio runtime.
    pub async fn open(
        pool: SqlitePool,
        environment: Environment,
        data_dir: PathBuf,
        log_dir: PathBuf,
        runtime_info: String,
        channel_choice: bool,
    ) -> Result<Arc<Self>, Box<dyn std::error::Error>> {
        // Holds the item detail the start decodes for the first `items` push.
        let items_cache = items::Cache::default();
        // Before anything uploads or rejoins a Group (F12).
        match items::sweep(&pool).await {
            Ok(removed) => log::info!("item definition sweep removed {removed} definitions"),
            Err(error) => log::error!("the item definition sweep failed: {error}"),
        }
        let settings = settings::load(&pool).await?;
        let account = auth::restore(&pool).await?;
        let profiles = match &account {
            Some(account) => profiles::load(&pool, &account.id).await?,
            None => Profiles::default(),
        };
        // Every income window starts with this run (F8).
        let (net_worth, items) = match (&account, &profiles.active_profile_id) {
            (Some(account), Some(profile_id)) => (
                net_worth::load(&pool, &account.id, profile_id, 0.0).await?,
                // Trends and poe.ninja pages follow once prices load (D3).
                items::slice(
                    &items::newest(&pool, &items_cache, &account.id, profile_id).await?,
                    None,
                ),
            ),
            _ => (NetWorth::default(), Items::default()),
        };
        let charts = charts::load_active(
            &pool,
            account.as_ref().map(|a| a.id.as_str()),
            &profiles,
            settings.chart_time_span,
            environment.clock.now(),
        )
        .await?;
        let backend = Backend::new(&environment.backend_url)?;
        let ggg = Ggg::open(
            pool.clone(),
            &environment.ggg_url,
            environment.clock.clone(),
        )
        .await?;
        let crashed = diagnostics::mark_running(&pool).await?;

        // The log starts at Info: only a stored Debug mode changes it.
        if settings.debug_mode {
            logging::set_debug_mode(true);
        }
        let status = Status {
            debug_mode: settings.debug_mode || logging::debug_from_launch(),
            ..Status::default()
        };
        let session = Session {
            login: match account {
                Some(_) => LoginState::SignedIn,
                None => LoginState::SignedOut,
            },
            account_name: account.map(|a| a.name),
            platform: settings.platform,
            ..Session::default()
        };
        let rate_limit = ggg.rate_limit();
        let scheduler = Scheduler::new(environment.clock, environment.jitter);
        // A cooldown restored from before the restart (F7).
        if let Some(until) = rate_limit.cooldown_until {
            scheduler.set(Deadline::RateLimitCooldownEnd, until);
        }
        let startup_hardware_acceleration = settings.hardware_acceleration;
        let store = state::Store::new(ipc::Slices {
            update: Update {
                channel: if channel_choice {
                    settings.release_channel
                } else {
                    ReleaseChannel::Latest
                },
                channel_choice,
                ..Update::default()
            },
            settings,
            session,
            profiles,
            net_worth,
            items,
            charts,
            rate_limit,
            status,
            ..ipc::Slices::default()
        });
        let income = net_worth::Income::new(scheduler.now());
        let ninja = ninja::Ninja::new(&environment.ninja_url, auth::user_agent())?;
        let github = github::Github::new(&environment.github_raw_url, auth::user_agent())?;
        let auth = auth::Auth::new(environment.desktop.clone());

        let core = Arc::new(Self {
            pool,
            store,
            income,
            scheduler,
            slot: slot::OperationSlot::default(),
            backend,
            ggg,
            ninja,
            github,
            price_tables: prices::PriceTables::default(),
            pushing_prices: Pushing::default(),
            pushing_items: Pushing::default(),
            pushing_net_worth: Pushing::default(),
            pushing_charts: Pushing::default(),
            pushing_profiles: Pushing::default(),
            pushing_group: Pushing::default(),
            items_cache,
            first_profile: profiles::FirstProfile::default(),
            characters: session_start::Characters::default(),
            stash_tabs: stash_tabs::StashTabs::default(),
            snapshot_control: snapshot::Control::default(),
            backend_attempts: session_start::BackendAttempts::default(),
            profiles_known: session_start::ProfilesKnown::default(),
            groups: group::Groups::default(),
            group_connection: group_connection::GroupConnection::default(),
            upload_queue: group_upload_queue::UploadQueue::default(),
            legacy_folders: legacy_import::LegacyFolders(environment.legacy_folders),
            auth,
            desktop: environment.desktop,
            data_dir,
            log_dir,
            runtime_info,
            startup_hardware_acceleration,
            runtime: tokio::runtime::Handle::current(),
        });

        if crashed {
            diagnostics::notify_crash(&core);
        }

        Ok(core)
    }

    /// Spawns a background task on the runtime that opened this core, even
    /// when called from a thread without a Tokio reactor (e.g. GUI/test threads).
    pub fn spawn<F>(&self, future: F) -> tokio::task::JoinHandle<F::Output>
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.runtime.spawn(future)
    }

    /// Subscribes to every slice update and toast emitted by the core.
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.store.subscribe()
    }
}

/// Logs `error` under a fresh correlation ID and returns it as
/// [`IpcError::Internal`].
pub fn internal(error: impl Display) -> IpcError {
    let correlation_id = uuid::Uuid::now_v7().to_string();
    log::error!("internal error {correlation_id}: {error}");
    IpcError::Internal { correlation_id }
}
