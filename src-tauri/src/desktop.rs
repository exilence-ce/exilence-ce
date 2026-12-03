//! Tauri desktop integration implementing `exilence_core::desktop::Desktop`.

use std::path::Path;
#[cfg(windows)]
use std::time::Duration;

pub use exilence_core::desktop::{BrowserProcess, Desktop, SavePath};
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_clipboard_manager::ClipboardExt;

use crate::shell::MAIN_WINDOW;

/// The real desktop: the system's URL handler, the clipboard plugin, the
/// native save dialog, and Tauri shell/updater hooks.
pub struct Plugins<R: Runtime>(pub AppHandle<R>);

impl<R: Runtime> Desktop for Plugins<R> {
    fn open_url(&self, url: &str) -> Result<(), String> {
        open::that_detached(url).map_err(|e| e.to_string())
    }

    fn copy_text(&self, text: &str) -> Result<(), String> {
        self.0
            .clipboard()
            .write_text(text)
            .map_err(|e| e.to_string())
    }

    fn open_dir(&self, dir: &Path) -> Result<(), String> {
        open::that_detached(dir).map_err(|e| e.to_string())
    }

    fn save_path(&self, file_name: String) -> SavePath {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let window = self.0.get_webview_window(MAIN_WINDOW);
        // Built on the main thread, as GTK and AppKit need; awaited here.
        let posted = self.0.run_on_main_thread(move || {
            let mut dialog = rfd::AsyncFileDialog::new().set_file_name(file_name);
            if let Some(window) = &window {
                dialog = dialog.set_parent(window);
            }
            let _ = tx.send(dialog.save_file());
        });
        Box::pin(async move {
            posted.map_err(|e| e.to_string())?;
            let dialog = rx.await.map_err(|e| e.to_string())?;
            Ok(dialog.await.map(|file| file.path().to_owned()))
        })
    }

    fn show_main_window(&self) {
        crate::shell::show_main_window(&self.0);
    }

    fn check_for_updates(&self) {
        crate::updater::check_now(&self.0);
    }

    fn apply_ui_scale(&self, _scale: u32) {
        crate::shell::apply_ui_scale(&self.0);
    }

    fn browser_process_pid(&self) -> BrowserProcess {
        let app = self.0.clone();
        Box::pin(async move { browser_process(&app).await })
    }
}

/// The ID of WebView2's browser process, which all of the app's webviews
/// share and which may hold the webview data for a while after the app
/// exited. `None` if it cannot be read in time.
#[cfg(windows)]
async fn browser_process<R: Runtime>(app: &AppHandle<R>) -> Option<u32> {
    let window = app.webview_windows().into_values().next()?;
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let asked = window.with_webview(move |webview| {
        let mut pid = 0;
        // SAFETY: COM calls on the webview's own thread; `pid` outlives them.
        let read = unsafe {
            webview
                .controller()
                .CoreWebView2()
                .and_then(|core| core.BrowserProcessId(&mut pid))
        };
        // The receiver may have stopped waiting.
        let _ = sender.send(read.map(|()| pid));
    });
    if let Err(error) = asked {
        log::warn!("cannot ask for the webview's browser process: {error}");
        return None;
    }
    match tokio::time::timeout(Duration::from_secs(1), receiver).await {
        Ok(Ok(Ok(pid))) => Some(pid),
        Ok(Ok(Err(error))) => {
            log::warn!("cannot read the webview's browser process: {error}");
            None
        }
        // The test runtime never calls back.
        Ok(Err(_)) | Err(_) => None,
    }
}

/// Only WebView2 (Windows) is known to outlive the app.
#[cfg(not(windows))]
async fn browser_process<R: Runtime>(_app: &AppHandle<R>) -> Option<u32> {
    None
}
