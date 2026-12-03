//! What the core asks of the desktop: the system browser, the clipboard, the
//! file manager, save dialogs, and host shell hooks. Tests replace it, so
//! they open no browser, touch no clipboard and show no dialog.

use std::path::{Path, PathBuf};
use std::pin::Pin;

/// Where the user chose to save a file; `None` when they cancelled.
pub type SavePath = Pin<Box<dyn Future<Output = Result<Option<PathBuf>, String>> + Send>>;

/// WebView2's browser process ID if the host runs an embedded webview.
pub type BrowserProcess = Pin<Box<dyn Future<Output = Option<u32>> + Send>>;

pub trait Desktop: Send + Sync {
    /// Opens `url` in the system browser.
    fn open_url(&self, url: &str) -> Result<(), String>;
    /// Puts `text` on the clipboard.
    fn copy_text(&self, text: &str) -> Result<(), String>;
    /// Opens the directory `dir` in the file manager.
    fn open_dir(&self, dir: &Path) -> Result<(), String>;
    /// Asks where to save a file, suggesting `file_name`, in a save dialog
    /// over the main window.
    fn save_path(&self, file_name: String) -> SavePath;

    /// Shows, restores, and focuses the main window (e.g. after deep-link login).
    fn show_main_window(&self) {}

    /// Triggers an update check when `Deadline::UpdateCheck` fires.
    fn check_for_updates(&self) {}

    /// Applies the UI scale setting to any windows that support zoom.
    fn apply_ui_scale(&self, _scale: u32) {}

    /// Returns the webview browser process PID on platforms where it may
    /// outlive the main process during Reset data.
    fn browser_process_pid(&self) -> BrowserProcess {
        Box::pin(async { None })
    }
}
