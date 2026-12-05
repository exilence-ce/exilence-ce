//! Where updates come from: the channel's update file on the fixed `updater`
//! GitHub release, and each platform's file it names (ADR 0003).

use std::collections::BTreeMap;
use std::future::Future;
use std::time::Duration;

use exilence_core::{auth, github};
use ipc::slices::ReleaseChannel;
use serde::Deserialize;

/// Tag of the fixed GitHub release holding `latest.json` and `beta.json`.
const UPDATER_TAG: &str = "updater";

/// A channel's update file: the newest version and each platform's file.
#[derive(Debug, Deserialize)]
pub struct UpdateManifest {
    pub(super) version: String,
    pub(super) platforms: BTreeMap<String, PlatformAsset>,
}

/// One platform's update file and its minisign signature.
#[derive(Debug, Deserialize)]
pub struct PlatformAsset {
    pub(super) url: String,
    pub(super) signature: String,
}

/// Reads update files and downloads updates.
pub trait UpdateSource: Send + Sync + 'static {
    /// `channel`'s update file.
    fn manifest(
        &self,
        channel: ReleaseChannel,
    ) -> impl Future<Output = Result<UpdateManifest, String>> + Send;

    /// The file at `url`, telling `progress` the bytes received so far and
    /// the total, if known, after each chunk.
    fn download(
        &self,
        url: &str,
        progress: impl FnMut(u64, Option<u64>) + Send,
    ) -> impl Future<Output = Result<Vec<u8>, String>> + Send;
}

/// The update files on GitHub.
#[derive(Debug, Default)]
pub struct GithubSource;

impl UpdateSource for GithubSource {
    async fn manifest(&self, channel: ReleaseChannel) -> Result<UpdateManifest, String> {
        client()?
            .get(endpoint(channel))
            .send()
            .await
            .map_err(|e| format!("update manifest request failed: {e}"))?
            .error_for_status()
            .map_err(|e| format!("update manifest HTTP error: {e}"))?
            .json()
            .await
            .map_err(|e| format!("invalid update manifest JSON: {e}"))
    }

    async fn download(
        &self,
        url: &str,
        mut progress: impl FnMut(u64, Option<u64>) + Send,
    ) -> Result<Vec<u8>, String> {
        let mut response = client()?
            .get(url)
            .timeout(Duration::from_secs(300))
            .send()
            .await
            .map_err(|e| format!("update download request failed: {e}"))?
            .error_for_status()
            .map_err(|e| format!("update download HTTP error: {e}"))?;
        let total = response.content_length();
        let mut bytes = Vec::with_capacity(total.unwrap_or(0) as usize);
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| format!("update download stream failed: {e}"))?
        {
            bytes.extend_from_slice(&chunk);
            progress(bytes.len() as u64, total);
        }
        Ok(bytes)
    }
}

fn client() -> Result<reqwest::Client, String> {
    ninja::http::client(auth::user_agent())
        .map_err(|e| format!("cannot build update HTTP client: {e}"))
}

/// Static update manifest file name for `channel`.
const fn update_file(channel: ReleaseChannel) -> &'static str {
    match channel {
        ReleaseChannel::Latest => "latest.json",
        ReleaseChannel::Beta => "beta.json",
    }
}

/// Download URL for `channel`'s update manifest on the `updater` release.
fn endpoint(channel: ReleaseChannel) -> String {
    format!(
        "https://github.com/{}/releases/download/{UPDATER_TAG}/{}",
        github::REPOSITORY,
        update_file(channel)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f16_update_files_are_read_from_the_updater_release() {
        assert_eq!(
            endpoint(ReleaseChannel::Beta),
            "https://github.com/exilence-ce/exilence-ce/releases/download/updater/beta.json"
        );
        assert_eq!(
            endpoint(ReleaseChannel::Latest),
            "https://github.com/exilence-ce/exilence-ce/releases/download/updater/latest.json"
        );
    }

    #[test]
    fn f16_updater_http_client_builds_without_panic() {
        client().unwrap();
    }
}
