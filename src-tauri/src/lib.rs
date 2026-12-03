pub mod commands;
pub mod desktop;
#[cfg(target_os = "linux")]
pub mod menu_entry;
pub mod shell;
pub mod state;
pub mod tray;
pub mod updater;

pub use exilence_core::{
    AppCore, DISTRO_PACKAGE, Environment, auth, auto_snapshot, backend, charts, clock, csv_export,
    db, diagnostics, ggg, github, group, group_connection, group_upload_queue, internal, items,
    legacy_import, links, logging, net_worth, prices, profiles, reset, scheduler, session_start,
    settings, slot, snapshot, snapshot_removal, stash_tabs,
};

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ipc::slices::{LoginState, Session, Settings};
use sqlx::SqlitePool;
use tauri::path::PathResolver;
use tauri::plugin::TauriPlugin;
use tauri::{Builder, Manager, Runtime, WebviewWindowBuilder};
use tauri_plugin_deep_link::DeepLinkExt;
use tauri_plugin_window_state::StateFlags;

/// Registers every command handler on `builder`.
pub fn with_commands<R: Runtime>(builder: Builder<R>) -> Builder<R> {
    builder.invoke_handler(tauri::generate_handler![
        commands::get_state,
        commands::log,
        commands::mark_notifications_read,
        commands::update_settings,
        commands::open_link,
        commands::open_issue_template,
        commands::get_changelog,
        commands::get_credits,
        commands::complete_tour,
        commands::install_update,
        commands::start_login,
        commands::copy_login_link,
        commands::get_profile_options,
        commands::create_profile,
        commands::update_profile,
        commands::set_active_profile,
        commands::remove_profile,
        commands::get_price_table,
        commands::set_custom_price,
        commands::remove_custom_price,
        commands::sign_out,
        commands::reset_data,
        commands::take_snapshot,
        commands::cancel_snapshot,
        commands::reset_income,
        commands::list_snapshots,
        commands::remove_snapshots,
        commands::export_csv,
        commands::export_diagnostics,
        commands::open_log_folder,
        commands::check_group_name,
        commands::create_group,
        commands::join_group,
        commands::leave_group,
        commands::set_player_selected,
        commands::scan_legacy_import,
        commands::run_legacy_import,
        commands::skip_legacy_import,
        commands::open_overlay,
        commands::close_overlay,
    ])
}

/// Builds `reset::Locations` from Tauri's `PathResolver`.
pub fn locations_of<R: Runtime>(paths: &PathResolver<R>) -> tauri::Result<reset::Locations> {
    let roots = vec![
        paths.app_data_dir()?,
        paths.app_local_data_dir()?,
        paths.app_config_dir()?,
        paths.app_cache_dir()?,
    ];
    Ok(reset::Locations::from_dirs(roots, paths.app_log_dir()?))
}

/// Initializes [`AppCore`] and attaches it, the Tauri event bridge, and the
/// Tauri updater/shell state to `app`.
pub fn manage<R: Runtime>(
    app: &impl Manager<R>,
    pool: SqlitePool,
    environment: Environment,
) -> Result<(), Box<dyn std::error::Error>> {
    let data_dir = app
        .path()
        .app_data_dir()
        .unwrap_or_else(|_| PathBuf::from("."));
    let log_dir = app
        .path()
        .app_log_dir()
        .unwrap_or_else(|_| PathBuf::from("."));
    let runtime_info = tauri::webview_version().unwrap_or_else(|e| format!("unknown: {e}"));
    let core = tauri::async_runtime::block_on(AppCore::open(
        pool,
        environment,
        data_dir,
        log_dir,
        runtime_info,
        updater::channel_choice(),
    ))?;
    state::attach(app.app_handle(), &core);
    app.manage(shell::StartupHardwareAcceleration(
        core.startup_hardware_acceleration,
    ));
    app.manage(updater::Updater::default());
    app.manage(core);
    Ok(())
}

/// Remembers the size, position and maximized state of the windows (F15) in
/// its own file next to the database (`client-schema.sql`). Never visibility:
/// a window hidden to the tray at quit must show at the next start.
fn window_state<R: Runtime>(data_dir: &Path) -> Result<TauriPlugin<R>, &'static str> {
    // The plugin joins the file name to the config directory, which differs
    // from the data directory on Linux; an absolute path replaces it.
    let file = data_dir.join(tauri_plugin_window_state::DEFAULT_FILENAME);
    let file = file.to_str().ok_or("the app data directory is not UTF-8")?;
    Ok(tauri_plugin_window_state::Builder::new()
        .with_filename(file)
        .with_state_flags(StateFlags::SIZE | StateFlags::POSITION | StateFlags::MAXIMIZED)
        .build())
}

#[expect(
    clippy::expect_used,
    reason = "an app that cannot be built has nothing to run"
)]
pub fn run() {
    // First: a second instance hands over to the running one before
    // anything else starts. With its `deep-link` feature it forwards the
    // second instance's `exilence-ce-ng://` link to the deep-link plugin.
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(
            shell::on_second_instance,
        ))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        // Used by the core only: no capability grants the webview its
        // commands.
        .plugin(tauri_plugin_updater::Builder::new().build());
    with_commands(builder)
        .setup(|app| {
            // Without a log the app still runs; stderr is all that is left.
            if let Err(error) = logging::init(&app.path().app_log_dir()?) {
                eprintln!("cannot open the log: {error}");
            }
            diagnostics::install_panic_hook();
            let debug_var = std::env::var_os(logging::DEBUG_VAR);
            if logging::debug_at_launch(std::env::args_os(), debug_var.as_deref()) {
                logging::enable_debug_from_launch();
            }
            log::info!(
                "starting version {} on {} {}, Debug mode from launch: {}",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS,
                std::env::consts::ARCH,
                logging::debug_from_launch()
            );
            let dir = app.path().app_data_dir()?;
            let locations = locations_of(app.path())?;
            if let Err(error) = reset::finish_pending(&dir, &locations) {
                log::error!("Reset data did not delete everything: {error}");
            }
            let pool = tauri::async_runtime::block_on(db::open(&dir))?;
            let environment = Environment {
                backend_url: backend::URL.to_owned(),
                ggg_url: ggg::API_URL.to_owned(),
                ninja_url: ninja::API_URL.to_owned(),
                github_raw_url: github::RAW_URL.to_owned(),
                clock: Arc::new(clock::SystemClock),
                jitter: Arc::new(scheduler::OsJitter),
                desktop: Arc::new(desktop::Plugins(app.handle().clone())),
                legacy_folders: legacy_import::folders::legacy_folders(
                    legacy_import::folders::Os::CURRENT,
                    &legacy_import::folders::AppDataEnv::from_process(),
                ),
            };
            manage(app, pool, environment)?;
            app.handle().plugin(window_state(&dir)?)?;
            // Built here, not from the config at launch: the migrations run
            // before any window exists.
            let main = app
                .config()
                .app
                .windows
                .iter()
                .find(|w| w.label == shell::MAIN_WINDOW)
                .ok_or("tauri.conf.json has no main window")?;
            let core = app.state::<Arc<AppCore>>().inner().clone();
            let settings = core.store.read(Settings::clone);
            let window = WebviewWindowBuilder::from_config(app, main)?;
            shell::build_window(window, settings.hardware_acceleration)?;
            shell::apply_ui_scale(app.handle());
            tray::create(app.handle())?;
            deep_links(app.handle())?;
            if core.store.read(|s: &Session| s.login) == LoginState::SignedIn {
                let core = core.clone();
                tauri::async_runtime::spawn(async move { session_start::run(&core).await });
            }
            updater::start(app.handle());
            scheduler::start(&core);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building the Tauri application")
        .run(|app, event| shell::on_run_event(app, &event));
}

/// Hands every `exilence-ce-ng://` link to the login (F1, D20): one that
/// started the app, and later ones, from a second instance (Windows, Linux)
/// or the OS (macOS).
fn deep_links(app: &tauri::AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let deep_link = app.deep_link();
    // Bundles register the scheme on install; this also covers an AppImage
    // or a development build. macOS registers through the bundle only, a
    // distro package through its desktop entry (`packaging/linux/`).
    #[cfg(target_os = "linux")]
    if let Err(error) = install_menu_entry(app) {
        log::warn!("cannot write the menu entry: {error}");
    }
    #[cfg(any(windows, target_os = "linux"))]
    if !DISTRO_PACKAGE && let Err(error) = deep_link.register_all() {
        log::warn!(
            "cannot register the {} scheme: {error}",
            auth::DEEP_LINK_SCHEME
        );
    }
    let core = app.state::<Arc<AppCore>>().inner().clone();
    deep_link.on_open_url(move |event| {
        for url in event.urls() {
            auth::open_deep_link(&core, url.as_str());
        }
    });
    let core = app.state::<Arc<AppCore>>().inner().clone();
    for url in deep_link.get_current()?.unwrap_or_default() {
        auth::open_deep_link(&core, url.as_str());
    }
    Ok(())
}

/// The AppImage's visible menu entry, written before the deep-link plugin
/// registers the same file ([`menu_entry`]). Not for a development build.
#[cfg(target_os = "linux")]
fn install_menu_entry(app: &tauri::AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let Some(appimage) = app.env().appimage else {
        return Ok(());
    };
    let exe = tauri::utils::platform::current_exe()?;
    let binary = exe
        .file_name()
        .ok_or("the executable has no file name")?
        .to_string_lossy();
    menu_entry::install(
        &app.path().data_dir()?,
        std::path::Path::new(&appimage),
        &binary,
    )?;
    Ok(())
}
