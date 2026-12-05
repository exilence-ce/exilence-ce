//! System tray icon and menu for `exilence-gpui`.

use exilence_core::links;
use ipc::slices::UpdateState;
use ipc::{Locale, Message, MessageKey, links as allowed_links};
use tokio::sync::mpsc;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::desktop::HostCommand;

const SHOW_ID: &str = "show";
const CHECK_UPDATES_ID: &str = "check_updates";
const DONATE_ID: &str = "donate";
const DISCORD_HELP_ID: &str = "discord_help";
const QUIT_ID: &str = "quit";

const ICON_PNG: &[u8] = include_bytes!("../icons/32x32.png");

fn decode_icon() -> Result<Icon, String> {
    let img = image::load_from_memory(ICON_PNG)
        .map_err(|error| format!("cannot decode tray icon: {error}"))?
        .into_rgba8();
    let (width, height) = img.dimensions();
    Icon::from_rgba(img.into_raw(), width, height)
        .map_err(|error| format!("cannot build tray icon: {error}"))
}

#[cfg(target_os = "windows")]
fn enable_windows_dark_menus() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryA(lp_lib_file_name: *const u8) -> *mut core::ffi::c_void;
        fn GetProcAddress(
            h_module: *mut core::ffi::c_void,
            lp_proc_name: *const u8,
        ) -> *mut core::ffi::c_void;
    }

    const FORCE_DARK: i32 = 2;
    const SET_PREFERRED_APP_MODE_ORDINAL: usize = 135;
    const FLUSH_MENU_THEMES_ORDINAL: usize = 136;

    // SAFETY: `LoadLibraryA` and `GetProcAddress` are standard kernel32 entry points;
    // ordinals 135/136 in uxtheme.dll are checked for non-null before transmute/call.
    let outcome = unsafe {
        let uxtheme = LoadLibraryA(c"uxtheme.dll".as_ptr().cast());
        if uxtheme.is_null() {
            "uxtheme.dll did not load"
        } else {
            let set_mode = GetProcAddress(uxtheme, SET_PREFERRED_APP_MODE_ORDINAL as *const u8);
            if !set_mode.is_null() {
                let func: unsafe extern "system" fn(i32) -> i32 = core::mem::transmute(set_mode);
                func(FORCE_DARK);
            }
            let flush = GetProcAddress(uxtheme, FLUSH_MENU_THEMES_ORDINAL as *const u8);
            if !flush.is_null() {
                let func: unsafe extern "system" fn() = core::mem::transmute(flush);
                func();
            }
            if set_mode.is_null() || flush.is_null() {
                "uxtheme.dll lacks the dark-menu entry points"
            } else {
                "on"
            }
        }
    };
    log::info!("dark tray menus: {outcome}");
}

/// The tray icon, and the menu item showing the update state when this build
/// checks for updates.
pub struct Tray {
    _icon: TrayIcon,
    update_state: Option<MenuItem>,
}

impl Tray {
    /// Shows `state` in the update-state item.
    pub fn show_update_state(&self, state: &UpdateState, locale: &Locale) {
        if let Some(item) = &self.update_state {
            item.set_text(locale.text(&update_state_text(state)));
        }
    }
}

/// The text of the disabled item below "Check for Updates…": what the
/// updater has (D13).
pub fn update_state_text(state: &UpdateState) -> Message {
    match state {
        UpdateState::None => Message::new(MessageKey::TrayUpdateNone),
        UpdateState::Available { version } => {
            Message::new(MessageKey::TrayUpdateAvailable).arg("version", version.as_str())
        }
        UpdateState::Downloading { version, percent } => {
            Message::new(MessageKey::TrayUpdateDownloading)
                .arg("version", version.as_str())
                .arg("percent", u32::from(*percent))
        }
        UpdateState::Ready { version } => {
            Message::new(MessageKey::TrayUpdateReady).arg("version", version.as_str())
        }
    }
}

/// Builds the system tray icon and wires menu/click events to `host_tx`.
pub fn create(host_tx: mpsc::UnboundedSender<HostCommand>) -> Result<Tray, String> {
    #[cfg(target_os = "windows")]
    enable_windows_dark_menus();

    let locale = Locale::english();
    let show = MenuItem::with_id(SHOW_ID, locale.key(MessageKey::TrayShow), true, None);
    let check_updates = MenuItem::with_id(
        CHECK_UPDATES_ID,
        locale.key(MessageKey::TrayCheckForUpdates),
        true,
        None,
    );
    let update_state = MenuItem::new(
        locale.text(&update_state_text(&UpdateState::None)),
        false,
        None,
    );
    let donate = MenuItem::with_id(DONATE_ID, locale.key(MessageKey::TrayDonate), true, None);
    let discord = MenuItem::with_id(
        DISCORD_HELP_ID,
        locale.key(MessageKey::TrayDiscordHelp),
        true,
        None,
    );
    let quit = MenuItem::with_id(QUIT_ID, locale.key(MessageKey::TrayQuit), true, None);
    let sep1 = PredefinedMenuItem::separator();
    let sep2 = PredefinedMenuItem::separator();

    let menu = if crate::updater::ENABLED {
        Menu::with_items(&[
            &show,
            &check_updates,
            &update_state,
            &sep1,
            &donate,
            &discord,
            &sep2,
            &quit,
        ])
    } else {
        Menu::with_items(&[&show, &sep1, &donate, &discord, &sep2, &quit])
    }
    .map_err(|error| format!("cannot build tray menu: {error}"))?;

    let menu_tx = host_tx.clone();
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| match event.id().0.as_str() {
        SHOW_ID => {
            let _ = menu_tx.send(HostCommand::ShowMainWindow);
        }
        CHECK_UPDATES_ID => {
            let _ = menu_tx.send(HostCommand::CheckForUpdates);
        }
        DONATE_ID => {
            if let Err(error) = links::open(allowed_links::KOFI) {
                log::warn!("cannot open donate link: {error}");
            }
        }
        DISCORD_HELP_ID => {
            if let Err(error) = links::open(allowed_links::DISCORD) {
                log::warn!("cannot open discord link: {error}");
            }
        }
        QUIT_ID => {
            let _ = menu_tx.send(HostCommand::Quit);
        }
        _ => {}
    }));

    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            let _ = host_tx.send(HostCommand::ShowMainWindow);
        }
    }));

    let icon = decode_icon()?;
    let tray = TrayIconBuilder::new()
        .with_tooltip(locale.key(MessageKey::AppTitle))
        .with_menu(Box::new(menu))
        .with_icon(icon)
        .build()
        .map_err(|error| format!("cannot create tray icon: {error}"))?;
    log::info!("tray icon created");
    Ok(Tray {
        _icon: tray,
        update_state: crate::updater::ENABLED.then_some(update_state),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_tray_icon_decodes_to_valid_rgba() {
        let img = image::load_from_memory(ICON_PNG).unwrap().into_rgba8();
        let (width, height) = img.dimensions();
        assert!(width > 0 && height > 0);
        assert!(decode_icon().is_ok());
    }

    #[test]
    fn d13_tray_update_state_follows_the_updater() {
        let locale = Locale::english();
        let text = |state: UpdateState| locale.text(&update_state_text(&state));
        assert_eq!(text(UpdateState::None), "No updates available");
        assert_eq!(
            text(UpdateState::Available {
                version: "2.0.1".to_owned()
            }),
            "Update 2.0.1 available"
        );
        assert_eq!(
            text(UpdateState::Downloading {
                version: "2.0.1".to_owned(),
                percent: 40
            }),
            "Downloading update 2.0.1: 40 %"
        );
        assert_eq!(
            text(UpdateState::Ready {
                version: "2.0.1".to_owned()
            }),
            "Update 2.0.1 ready to install"
        );
    }
}
