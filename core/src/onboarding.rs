//! Onboarding (F19, D11): What's New and Credits, read from the client
//! repository, and the end of the tour.

use ipc::IpcError;
use ipc::slices::Settings;

use crate::{AppCore, github, internal, settings};

/// What's New's markdown: the client repository's changelog.
pub async fn changelog(core: &AppCore) -> Result<String, IpcError> {
    core.github.file(github::CHANGELOG).await.map_err(internal)
}

/// The Credits' markdown from the client repository.
pub async fn credits(core: &AppCore) -> Result<String, IpcError> {
    core.github.file(github::CREDITS).await.map_err(internal)
}

/// Stores that the tour ended. `true` when What's New has not opened by
/// itself yet, so the UI opens it now; it does so once, after the first tour.
pub async fn complete_tour(core: &AppCore) -> Result<bool, IpcError> {
    let open_whats_new = !core.store.read(|s: &Settings| s.whats_new_shown);
    let entries = settings::save_tour_completed(&core.pool)
        .await
        .map_err(internal)?;
    let mut merged = Ok(());
    core.store
        .update::<Settings>(|s| merged = settings::merge(s, entries));
    merged.map_err(internal)?;
    Ok(open_whats_new)
}
