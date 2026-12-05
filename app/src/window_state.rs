//! Main window geometry persistence (`window-state.json`).

use std::fs;
use std::io;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use gpui_kit::component::TitleBar;
use gpui_kit::{
    Bounds, Pixels, SharedString, TitlebarOptions, Window, WindowBounds, WindowDecorations,
    WindowOptions, bounds, point, px, size,
};
use serde::{Deserialize, Serialize};

const FILE_NAME: &str = "window-state.json";
const DEFAULT_WIDTH: f32 = 1280.0;
const DEFAULT_HEIGHT: f32 = 800.0;
const MIN_WIDTH: f32 = 640.0;
const MIN_HEIGHT: f32 = 480.0;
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

/// Saved main window bounds and maximized flag.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            maximized: false,
        }
    }
}

impl WindowState {
    fn clamped(mut self) -> Self {
        self.width = if self.width.is_finite() {
            self.width.max(MIN_WIDTH)
        } else {
            DEFAULT_WIDTH
        };
        self.height = if self.height.is_finite() {
            self.height.max(MIN_HEIGHT)
        } else {
            DEFAULT_HEIGHT
        };
        if !self.x.is_some_and(f32::is_finite) {
            self.x = None;
        }
        if !self.y.is_some_and(f32::is_finite) {
            self.y = None;
        }
        self
    }

    /// Builds GPUI [`WindowOptions`] matching the saved geometry, with the
    /// window title the OS shows in its task switcher.
    pub fn to_window_options(&self, title: SharedString) -> WindowOptions {
        let clamped = self.clone().clamped();
        let size = size(px(clamped.width), px(clamped.height));
        let origin = match (clamped.x, clamped.y) {
            (Some(x), Some(y)) => point(px(x), px(y)),
            _ => point(px(120.0), px(80.0)),
        };
        let bounds: Bounds<Pixels> = bounds(origin, size);
        let window_bounds = if clamped.maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        };
        WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some(title),
                ..TitleBar::title_bar_options()
            }),
            window_bounds: Some(window_bounds),
            window_min_size: Some(gpui_kit::size(px(840.0), px(560.0))),
            window_background: crate::theme::window_backdrop(),
            window_decorations: Some(WindowDecorations::Client),
            app_id: Some(APP_ID.to_owned()),
            icon: window_icon(),
            ..TitleBar::window_options()
        }
    }
}

/// Captures the current window's bounds and maximized state.
pub fn capture(window: &Window) -> WindowState {
    let maximized = window.is_maximized();
    let restore = match window.window_bounds() {
        WindowBounds::Windowed(b) | WindowBounds::Maximized(b) | WindowBounds::Fullscreen(b) => b,
    };
    WindowState {
        x: Some(f32::from(restore.origin.x)),
        y: Some(f32::from(restore.origin.y)),
        width: f32::from(restore.size.width),
        height: f32::from(restore.size.height),
        maximized,
    }
    .clamped()
}

/// Loads `window-state.json` from `data_dir`, falling back to defaults if
/// missing or unreadable.
pub fn load(data_dir: &Path) -> WindowState {
    let path = data_dir.join(FILE_NAME);
    let Ok(bytes) = fs::read(&path) else {
        return WindowState::default();
    };
    serde_json::from_slice::<WindowState>(&bytes)
        .map(WindowState::clamped)
        .unwrap_or_default()
}

/// Saves `state` to `data_dir/window-state.json`.
pub fn save(data_dir: &Path, state: &WindowState) -> io::Result<()> {
    fs::create_dir_all(data_dir)?;
    let clamped = state.clone().clamped();
    let json = serde_json::to_vec_pretty(&clamped).map_err(io::Error::other)?;
    fs::write(data_dir.join(FILE_NAME), json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_corrupt_file_returns_default() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), WindowState::default());
        let opts = WindowState::default().to_window_options("Exilence CE NG".into());
        assert_eq!(opts.window_decorations, Some(WindowDecorations::Client));
        assert_eq!(opts.app_id.as_deref(), Some(APP_ID));
        assert!(
            opts.icon
                .as_ref()
                .is_some_and(|i| i.width() == 128 && i.height() == 128)
        );

        fs::write(dir.path().join(FILE_NAME), b"{not valid json").unwrap();
        assert_eq!(load(dir.path()), WindowState::default());
    }

    #[test]
    fn round_trip_and_clamps_small_sizes() {
        let dir = tempfile::tempdir().unwrap();
        let state = WindowState {
            x: Some(42.0),
            y: Some(84.0),
            width: 200.0,
            height: 150.0,
            maximized: true,
        };
        save(dir.path(), &state).unwrap();
        let loaded = load(dir.path());
        assert_eq!(
            loaded,
            WindowState {
                x: Some(42.0),
                y: Some(84.0),
                width: MIN_WIDTH,
                height: MIN_HEIGHT,
                maximized: true,
            }
        );
    }
}
