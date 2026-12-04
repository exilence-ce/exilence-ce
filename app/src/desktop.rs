//! Desktop host integration for GPUI (`exilence_core::desktop::Desktop`).

use std::path::Path;

use exilence_core::desktop::{Desktop, SavePath};
use tokio::sync::mpsc;

/// Host-level window/app lifecycle command routed to the GPUI main thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostCommand {
    ShowMainWindow,
    CheckForUpdates,
    Quit,
}

/// Desktop implementation backed by OS openers, `arboard`, `rfd`, and host channel.
pub struct GpuiDesktop {
    host_tx: mpsc::UnboundedSender<HostCommand>,
}

impl GpuiDesktop {
    /// Creates a `GpuiDesktop` forwarding window commands to `host_tx`.
    pub fn new(host_tx: mpsc::UnboundedSender<HostCommand>) -> Self {
        Self { host_tx }
    }
}

impl Desktop for GpuiDesktop {
    fn open_url(&self, url: &str) -> Result<(), String> {
        open::that_detached(url).map_err(|error| error.to_string())
    }

    fn copy_text(&self, text: &str) -> Result<(), String> {
        let mut clipboard = arboard::Clipboard::new().map_err(|error| error.to_string())?;
        clipboard
            .set_text(text.to_owned())
            .map_err(|error| error.to_string())
    }

    fn open_dir(&self, dir: &Path) -> Result<(), String> {
        open::that_detached(dir).map_err(|error| error.to_string())
    }

    fn save_path(&self, file_name: String) -> SavePath {
        Box::pin(async move {
            let picked = rfd::AsyncFileDialog::new()
                .set_file_name(file_name)
                .save_file()
                .await;
            Ok(picked.map(|handle| handle.path().to_path_buf()))
        })
    }

    fn show_main_window(&self) {
        let _ = self.host_tx.send(HostCommand::ShowMainWindow);
    }

    fn check_for_updates(&self) {
        let _ = self.host_tx.send(HostCommand::CheckForUpdates);
    }
}
