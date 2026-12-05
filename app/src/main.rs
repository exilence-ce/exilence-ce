//! Exilence CE NG native GPUI desktop application.

// No console window next to the app in Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod core_call;
mod deep_link;
mod desktop;
mod http_client;
mod restart;
mod smooth_scroll;
mod state;
#[cfg(test)]
mod test_support;
mod theme;
mod tray;
mod updater;
mod views;
mod window_state;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use exilence_core::legacy_import::folders::{AppDataEnv, Os, legacy_folders};
use exilence_core::{
    AppCore, DISTRO_PACKAGE, Environment, auth, backend, clock, db, diagnostics, ggg, github,
    logging, reset, scheduler, session_start, slot,
};
use gpui_kit::{AnyWindowHandle, App, AppContext as _, AsyncApp, Entity, Global, QuitMode, Window};
use ipc::MessageKey;
use ipc::slices::{ExitAction, LoginState, Session, UpdateState};
use tokio::sync::mpsc;

use crate::desktop::{GpuiDesktop, HostCommand};
use crate::state::AppState;
use crate::views::shell::ShellView;

const APP_DIR_NAME: &str = "com.exilence.exilence-ce-ng";

/// Set to `1`, it runs the app natively on Wayland instead of through XWayland.
#[cfg(target_os = "linux")]
const NATIVE_WAYLAND_VAR: &str = "EXILENCE_WAYLAND";

/// The display servers the app may connect to on Linux, given the values of
/// [`NATIVE_WAYLAND_VAR`] and `DISPLAY`: under a Wayland session it runs
/// through XWayland, where the overlay can keep itself on top, unless the user
/// opted in to native Wayland or there is no X server.
#[cfg(target_os = "linux")]
fn linux_windowing(
    native_wayland: Option<&std::ffi::OsStr>,
    x11_display: Option<&std::ffi::OsStr>,
) -> gpui_kit::WindowingModes {
    let opted_in = native_wayland.is_some_and(|value| value == "1");
    let has_x11 = x11_display.is_some_and(|display| !display.is_empty());
    if opted_in || !has_x11 {
        gpui_kit::WindowingModes::all()
    } else {
        gpui_kit::WindowingModes::all() - gpui_kit::WindowingModes::WAYLAND
    }
}

struct TrayHolder(Option<tray::Tray>);
impl Global for TrayHolder {}

/// Shows the `update` slice's state in the tray when it changed since `shown`.
fn show_update_state(app_state: &Entity<AppState>, shown: &mut UpdateState, cx: &App) {
    let state = app_state.read(cx);
    let update = &state.ui.slices.update.state;
    if update == shown {
        return;
    }
    if let Some(tray) = &cx.global::<TrayHolder>().0 {
        tray.show_update_state(update, &state.locale);
    }
    *shown = update.clone();
}

fn resolve_data_dir() -> PathBuf {
    dirs::data_dir()
        .or_else(dirs::data_local_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join(APP_DIR_NAME)
}

/// The OS directories Reset data looks for the app's own directories in.
fn base_dirs() -> reset::BaseDirs {
    reset::BaseDirs {
        data: dirs::data_dir(),
        local_data: dirs::data_local_dir(),
        config: dirs::config_dir(),
        cache: dirs::cache_dir(),
        webkit: if cfg!(target_os = "macos") {
            dirs::home_dir().map(|home| home.join("Library").join("WebKit"))
        } else {
            None
        },
    }
}

/// Whether closing the main window quits the app (F15): with the close
/// action Exit, or without a tray to bring the window back. Otherwise the
/// window closes and the app goes on in the tray.
fn quits_on_close(has_tray: bool, exit_action: ExitAction) -> bool {
    !has_tray || exit_action == ExitAction::Exit
}

fn open_main_window(
    app_state: Entity<AppState>,
    data_dir: &Path,
    has_tray: bool,
    cx: &mut App,
) -> gpui_kit::Result<AnyWindowHandle> {
    let title = app_state.read(cx).locale.key(MessageKey::AppTitle);
    let options = window_state::MAIN_WINDOW
        .load(data_dir)
        .to_window_options(title.into());
    let save_dir = data_dir.to_path_buf();
    let state_for_close = app_state.clone();
    let (handle, _) = gpui_kit::open_window(options, cx, move |window, cx| {
        window.on_window_should_close(cx, move |window: &mut Window, cx| {
            let bounds = window_state::MAIN_WINDOW.capture(window);
            if let Err(error) = window_state::MAIN_WINDOW.save(&save_dir, &bounds) {
                log::warn!("cannot save window state: {error}");
            }
            let state = state_for_close.read(cx);
            if quits_on_close(has_tray, state.ui.slices.settings.exit_action) {
                let _ = state.host_tx.send(HostCommand::Quit);
            }
            true
        });
        cx.new(|cx| ShellView::new(app_state, window, cx))
    })?;
    log::info!("main window open");
    Ok(handle)
}

fn main() {
    // Before anything else: Reset data deletes files the old process may hold.
    let previous = restart::wait_for_previous(std::env::args());

    let data_dir = resolve_data_dir();
    let log_dir = data_dir.join("logs");

    // The log directory stays through Reset data: it logs the delete too.
    if let Err(error) = logging::init(&log_dir) {
        eprintln!("cannot open the log: {error}");
    }
    diagnostics::install_panic_hook();
    match previous {
        Some((pid, true)) => log::info!("started after process {pid} exited"),
        Some((pid, false)) => {
            log::warn!("process {pid} still runs after {:?}", restart::EXIT_WAIT);
        }
        None => {}
    }

    let locations = reset::Locations::of_app(APP_DIR_NAME, base_dirs(), log_dir.clone());
    if let Err(error) = reset::finish_pending(&data_dir, &locations) {
        log::warn!("Reset data did not delete everything: {error}");
    }

    let debug_var = std::env::var_os(logging::DEBUG_VAR);
    if logging::debug_at_launch(std::env::args_os(), debug_var.as_deref()) {
        logging::enable_debug_from_launch();
    }

    let initial_deep_link = deep_link::extract_deep_link(std::env::args());
    if deep_link::try_forward_to_existing(&data_dir, initial_deep_link.as_deref()) {
        return;
    }

    if !DISTRO_PACKAGE && let Err(error) = deep_link::register_scheme() {
        log::warn!(
            "cannot register the {} scheme: {error}",
            auth::DEEP_LINK_SCHEME
        );
    }

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            log::error!("cannot start Tokio runtime: {error}");
            return;
        }
    };

    let (host_tx, mut host_rx) = mpsc::unbounded_channel::<HostCommand>();
    let core = match runtime.block_on(open_core(&data_dir, &log_dir, host_tx.clone())) {
        Ok(core) => core,
        Err(error) => {
            log::error!("cannot initialize application core: {error}");
            eprintln!("cannot initialize application core: {error}");
            #[cfg(any(windows, target_os = "macos"))]
            show_start_failure(&error.to_string());
            return;
        }
    };
    let updater = Arc::new(updater::Updater::default());

    if let Err(error) = deep_link::start_listener(&data_dir, Arc::clone(&core)) {
        log::warn!("cannot start single-instance listener: {error}");
    }
    scheduler::start(&core);
    updater.check_now(&core);

    if core.store.read(|s: &Session| s.login) == LoginState::SignedIn {
        core.spawn({
            let core = Arc::clone(&core);
            async move { session_start::run(&core).await }
        });
    }
    if let Some(url) = initial_deep_link {
        auth::open_deep_link(&core, &url);
    }

    let ui_core = Arc::clone(&core);
    let ui_data_dir = data_dir.clone();
    let ui_updater = Arc::clone(&updater);
    let ui_host_tx = host_tx.clone();

    #[cfg(target_os = "linux")]
    let app = gpui_kit::platform::linux(linux_windowing(
        std::env::var_os(NATIVE_WAYLAND_VAR).as_deref(),
        std::env::var_os("DISPLAY").as_deref(),
    ));
    #[cfg(not(target_os = "linux"))]
    let app = gpui_kit::application();
    let mut app = app
        .with_quit_mode(QuitMode::Explicit)
        .with_assets(gpui_kit::assets::AllAssets);
    match http_client::ReqwestHttpClient::new(runtime.handle().clone()) {
        Ok(client) => app = app.with_http_client(Arc::new(client)),
        Err(error) => log::warn!("cannot initialize image HTTP client: {error}"),
    }
    let url_core = Arc::clone(&core);
    app.on_open_urls(move |urls| deep_link::open_from_system(&url_core, urls));

    app.run(move |cx| {
        gpui_kit::init(cx);

        let tray_icon = match tray::create(host_tx) {
            Ok(icon) => Some(icon),
            Err(error) => {
                log::warn!("cannot create tray icon: {error}");
                None
            }
        };
        let has_tray = tray_icon.is_some();
        cx.set_global(TrayHolder(tray_icon));

        let app_state = state::start(
            Arc::clone(&ui_core),
            Arc::clone(&ui_updater),
            ui_host_tx.clone(),
            cx,
        );
        let mut shown_update = UpdateState::None;
        show_update_state(&app_state, &mut shown_update, cx);
        cx.observe(&app_state, move |state, cx| {
            show_update_state(&state, &mut shown_update, cx);
        })
        .detach();

        let main_window: Rc<RefCell<Option<AnyWindowHandle>>> = Rc::new(RefCell::new(None));
        match open_main_window(app_state.clone(), &ui_data_dir, has_tray, cx) {
            Ok(handle) => *main_window.borrow_mut() = Some(handle),
            Err(error) => {
                log::error!("failed to open window: {error}");
                cx.quit();
                return;
            }
        }

        let host_window = Rc::clone(&main_window);
        let host_state = app_state;
        let host_dir = ui_data_dir;
        cx.spawn(async move |cx: &mut AsyncApp| {
            while let Some(cmd) = host_rx.recv().await {
                match cmd {
                    HostCommand::ShowMainWindow => {
                        cx.update(|cx| {
                            let existing = *host_window.borrow();
                            let activated = existing.is_some_and(|handle| {
                                handle
                                    .update(cx, |_, window, _| window.activate_window())
                                    .is_ok()
                            });
                            if !activated {
                                match open_main_window(host_state.clone(), &host_dir, has_tray, cx)
                                {
                                    Ok(handle) => *host_window.borrow_mut() = Some(handle),
                                    Err(error) => {
                                        log::warn!("cannot reopen main window: {error}");
                                    }
                                }
                            }
                        });
                    }
                    HostCommand::CheckForUpdates => {
                        ui_updater.check_now(&ui_core);
                    }
                    HostCommand::Quit => {
                        let quitting = ui_core.spawn({
                            let core = Arc::clone(&ui_core);
                            async move { slot::hold_until_exit(&core).await }
                        });
                        if let Err(error) = quitting.await {
                            log::warn!("cannot stop work before quitting: {error}");
                        }
                        cx.update(|cx| cx.quit());
                        break;
                    }
                }
            }
        })
        .detach();
    });

    runtime.block_on(diagnostics::mark_clean_exit(&core.pool));
}

/// Shows why the start failed: started from the desktop, Windows and macOS
/// show stderr nowhere.
#[cfg(any(windows, target_os = "macos"))]
fn show_start_failure(message: &str) {
    let _ = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title(ipc::Locale::english().key(MessageKey::StartFailureTitle))
        .set_description(message)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
    log::info!("showed the start failure in a message box");
}

async fn open_core(
    data_dir: &Path,
    log_dir: &Path,
    host_tx: mpsc::UnboundedSender<HostCommand>,
) -> Result<Arc<AppCore>, Box<dyn std::error::Error>> {
    let pool = db::open(data_dir).await?;
    let environment = Environment {
        backend_url: backend::URL.to_owned(),
        ggg_url: ggg::API_URL.to_owned(),
        ninja_url: ninja::API_URL.to_owned(),
        github_raw_url: github::RAW_URL.to_owned(),
        clock: Arc::new(clock::SystemClock),
        jitter: Arc::new(scheduler::OsJitter),
        desktop: Arc::new(GpuiDesktop::new(host_tx)),
        legacy_folders: legacy_folders(Os::CURRENT, &AppDataEnv::from_process()),
    };
    #[cfg(debug_assertions)]
    let environment = dev_endpoints(environment);
    AppCore::open(
        pool,
        environment,
        data_dir.to_path_buf(),
        log_dir.to_path_buf(),
        updater::channel_choice(),
    )
    .await
}

/// Debug builds only: the `EXILENCE_DEV_*_URL` variables replace the
/// endpoints, to run the app against fake servers (`tools/screenshot.sh`).
/// A release build never reads them: the GGG token would go to whatever
/// server they name.
#[cfg(debug_assertions)]
fn dev_endpoints(mut environment: Environment) -> Environment {
    for (var, url) in [
        ("EXILENCE_DEV_BACKEND_URL", &mut environment.backend_url),
        ("EXILENCE_DEV_GGG_URL", &mut environment.ggg_url),
        ("EXILENCE_DEV_NINJA_URL", &mut environment.ninja_url),
        ("EXILENCE_DEV_GITHUB_URL", &mut environment.github_raw_url),
    ] {
        if let Some(dev) = std::env::var(var).ok().filter(|dev| !dev.is_empty()) {
            log::info!("{var}: talking to {dev} instead of {url}");
            *url = dev;
        }
    }
    environment
}

#[cfg(test)]
mod tests {
    use ipc::slices::Settings;

    use super::*;

    #[test]
    fn f15_closing_the_main_window_hides_it_to_the_tray_by_default() {
        assert!(!quits_on_close(true, Settings::default().exit_action));
    }

    #[test]
    fn f15_closing_the_main_window_quits_when_the_exit_action_is_exit() {
        assert!(quits_on_close(true, ExitAction::Exit));
        // Without a tray nothing could bring the window back.
        assert!(quits_on_close(false, Settings::default().exit_action));
    }

    #[test]
    fn data_dir_matches_tauri_identifier() {
        assert!(resolve_data_dir().ends_with("com.exilence.exilence-ce-ng"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn f15_wayland_sessions_run_through_xwayland_unless_opted_in() {
        use std::ffi::OsStr;

        use gpui_kit::WindowingModes;

        let x11 = Some(OsStr::new(":0"));
        let xwayland = WindowingModes::X11 | WindowingModes::HEADLESS;
        assert_eq!(linux_windowing(None, x11), xwayland);
        assert_eq!(linux_windowing(Some(OsStr::new("0")), x11), xwayland);
        assert_eq!(
            linux_windowing(Some(OsStr::new("1")), x11),
            WindowingModes::all()
        );
        // Without an X server, Wayland is the only display server left.
        assert_eq!(linux_windowing(None, None), WindowingModes::all());
        assert_eq!(
            linux_windowing(None, Some(OsStr::new(""))),
            WindowingModes::all()
        );
    }
}
