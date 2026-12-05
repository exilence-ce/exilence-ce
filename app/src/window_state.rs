//! Window geometry persistence: the main window's `window-state.json` and the
//! Net worth overlay's `overlay-state.json`.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use gpui_kit::component::TitleBar;
use gpui_kit::{
    SharedString, TitlebarOptions, Window, WindowBounds, WindowDecorations, WindowOptions, bounds,
    point, px, size,
};
use serde::{Deserialize, Serialize};

const APP_ID: &str = "exilence-ce-ng";
const WINDOW_ICON_PNG: &[u8] = include_bytes!("../icons/128x128.png");

fn window_icon() -> Option<Arc<image::RgbaImage>> {
    static ICON: OnceLock<Option<Arc<image::RgbaImage>>> = OnceLock::new();
    ICON.get_or_init(|| {
        image::load_from_memory(WINDOW_ICON_PNG)
            .ok()
            .map(|img| Arc::new(img.into_rgba8()))
    })
    .clone()
}

/// A window whose bounds are saved: its file, and the geometry it opens with
/// the first time and cannot shrink below.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SavedWindow {
    pub file_name: &'static str,
    pub default_origin: (f32, f32),
    pub default_size: (f32, f32),
    pub min_size: (f32, f32),
}

/// The main window: minimum 840×560 (F15, D32).
pub const MAIN_WINDOW: SavedWindow = SavedWindow {
    file_name: "window-state.json",
    default_origin: (120.0, 80.0),
    default_size: (1280.0, 800.0),
    min_size: (840.0, 560.0),
};

/// Saved window bounds and maximized flag.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

impl SavedWindow {
    /// The state of a window opened for the first time.
    fn initial(&self) -> WindowState {
        WindowState {
            x: None,
            y: None,
            width: self.default_size.0,
            height: self.default_size.1,
            maximized: false,
        }
    }

    fn clamped(&self, mut state: WindowState) -> WindowState {
        state.width = if state.width.is_finite() {
            state.width.max(self.min_size.0)
        } else {
            self.default_size.0
        };
        state.height = if state.height.is_finite() {
            state.height.max(self.min_size.1)
        } else {
            self.default_size.1
        };
        if !state.x.is_some_and(f32::is_finite) {
            state.x = None;
        }
        if !state.y.is_some_and(f32::is_finite) {
            state.y = None;
        }
        state
    }

    /// The bounds `state` reopens the window with.
    pub fn window_bounds(&self, state: &WindowState) -> WindowBounds {
        let state = self.clamped(state.clone());
        let (x, y) = match (state.x, state.y) {
            (Some(x), Some(y)) => (x, y),
            _ => self.default_origin,
        };
        let bounds = bounds(point(px(x), px(y)), size(px(state.width), px(state.height)));
        if state.maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        }
    }

    /// Captures `window`'s bounds and maximized state.
    pub fn capture(&self, window: &Window) -> WindowState {
        let maximized = window.is_maximized();
        let restore = match window.window_bounds() {
            WindowBounds::Windowed(b)
            | WindowBounds::Maximized(b)
            | WindowBounds::Fullscreen(b) => b,
        };
        self.clamped(WindowState {
            x: Some(f32::from(restore.origin.x)),
            y: Some(f32::from(restore.origin.y)),
            width: f32::from(restore.size.width),
            height: f32::from(restore.size.height),
            maximized,
        })
    }

    /// Loads the window's file from `data_dir`, falling back to the initial
    /// state if missing or unreadable.
    pub fn load(&self, data_dir: &Path) -> WindowState {
        let Ok(bytes) = fs::read(data_dir.join(self.file_name)) else {
            return self.initial();
        };
        serde_json::from_slice::<WindowState>(&bytes)
            .map(|state| self.clamped(state))
            .unwrap_or_else(|_| self.initial())
    }

    /// Saves `state` to the window's file in `data_dir`.
    pub fn save(&self, data_dir: &Path, state: &WindowState) -> io::Result<()> {
        fs::create_dir_all(data_dir)?;
        let json =
            serde_json::to_vec_pretty(&self.clamped(state.clone())).map_err(io::Error::other)?;
        fs::write(data_dir.join(self.file_name), json)
    }
}

impl WindowState {
    /// Builds the main window's GPUI [`WindowOptions`] from the saved
    /// geometry, with the window title the OS shows in its task switcher.
    pub fn to_window_options(&self, title: SharedString) -> WindowOptions {
        WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some(title),
                ..TitleBar::title_bar_options()
            }),
            window_bounds: Some(MAIN_WINDOW.window_bounds(self)),
            window_min_size: Some(size(px(MAIN_WINDOW.min_size.0), px(MAIN_WINDOW.min_size.1))),
            window_background: crate::theme::window_backdrop(),
            window_decorations: Some(WindowDecorations::Client),
            app_id: Some(APP_ID.to_owned()),
            icon: window_icon(),
            ..TitleBar::window_options()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_corrupt_file_returns_default() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(MAIN_WINDOW.load(dir.path()), MAIN_WINDOW.initial());
        let opts = MAIN_WINDOW
            .initial()
            .to_window_options("Exilence CE NG".into());
        assert_eq!(opts.window_decorations, Some(WindowDecorations::Client));
        assert_eq!(opts.app_id.as_deref(), Some(APP_ID));
        assert!(
            opts.icon
                .as_ref()
                .is_some_and(|i| i.width() == 128 && i.height() == 128)
        );

        fs::write(dir.path().join(MAIN_WINDOW.file_name), b"{not valid json").unwrap();
        assert_eq!(MAIN_WINDOW.load(dir.path()), MAIN_WINDOW.initial());
    }

    #[test]
    fn f15_a_saved_state_below_the_minimum_restores_at_840x560() {
        let dir = tempfile::tempdir().unwrap();
        let state = WindowState {
            x: Some(42.0),
            y: Some(84.0),
            width: 640.0,
            height: 480.0,
            maximized: true,
        };
        fs::write(
            dir.path().join(MAIN_WINDOW.file_name),
            serde_json::to_vec(&state).unwrap(),
        )
        .unwrap();
        let loaded = MAIN_WINDOW.load(dir.path());
        assert_eq!(
            loaded,
            WindowState {
                width: 840.0,
                height: 560.0,
                ..state
            }
        );
        let opts = loaded.to_window_options("Exilence CE NG".into());
        assert_eq!(opts.window_min_size, Some(size(px(840.0), px(560.0))));
    }
}
