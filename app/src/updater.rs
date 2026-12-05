//! Native minisign-verified autoupdater (F16, ADR 0003).
//!
//! Release builds (non-distro) check `latest.json` or `beta.json` on the
//! `updater` GitHub release at launch and every 5 minutes, download any newer
//! release for this platform, verify its minisign signature + signed version,
//! and install it when the user clicks the title bar banner.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use exilence_core::scheduler::Deadline;
use exilence_core::{AppCore, DISTRO_PACKAGE, auth, diagnostics, github, slot};
use ipc::slices::{ReleaseChannel, Update, UpdateState};
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::desktop::HostCommand;

/// Whether this build checks for updates: release builds not managed by a distro package manager.
pub const ENABLED: bool = cfg!(not(debug_assertions)) && !DISTRO_PACKAGE;

/// Time from the end of one check to the next, in milliseconds.
pub const CHECK_INTERVAL_MS: i64 = 5 * 60 * 1000;

/// Tag of the fixed GitHub release holding `latest.json` and `beta.json`.
const UPDATER_TAG: &str = "updater";

/// Base64-encoded minisign public key matching the release signing key.
const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEY1MUQyRDRCNTQ2N0JEMTgKUldRWXZXZFVTeTBkOVJKNlg5UTErakV0T1JPR3UvTUVEMlRBTFpUTnoxN3BIOEhIWS92UXlzVFQK";

#[derive(Debug, Deserialize)]
struct UpdateManifest {
    version: String,
    platforms: BTreeMap<String, PlatformAsset>,
}

#[derive(Debug, Deserialize)]
struct PlatformAsset {
    url: String,
    signature: String,
}

struct Ready {
    version: String,
    signature: String,
    bytes: Vec<u8>,
}

/// Manages background update checks, signature-verified downloads, and installs.
#[derive(Default)]
pub struct Updater {
    checking: AtomicBool,
    ready: Mutex<Option<Ready>>,
}

/// Whether this copy can choose its release channel (ADR 0006): not a distro
/// package, which its package manager updates, nor an `.rpm`, which only
/// stable releases carry because an RPM version cannot hold a prerelease.
pub fn channel_choice() -> bool {
    #[cfg(target_os = "linux")]
    let rpm = linux_package() == Some(LinuxPackage::Rpm);
    #[cfg(not(target_os = "linux"))]
    let rpm = false;
    offers_channel_choice(DISTRO_PACKAGE, rpm)
}

const fn offers_channel_choice(distro_package: bool, rpm: bool) -> bool {
    !distro_package && !rpm
}

/// How this copy was installed on Linux; its update entry and its installer
/// follow from it (ADR 0006).
#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinuxPackage {
    AppImage,
    Deb,
    Rpm,
}

/// Where a `.deb` or `.rpm` records its kind (`deb` or `rpm`), relative to the
/// binary's directory. The release workflow writes it into each package.
#[cfg(target_os = "linux")]
const PACKAGE_MARKER: &str = "../lib/exilence-ce-ng/package";

/// An AppImage sets `APPIMAGE`; a `.deb` or `.rpm` carries its marker.
/// Anything else (a distro package, a hand-built binary) has no update entry.
#[cfg(any(target_os = "linux", test))]
fn linux_package_from(appimage: bool, marker: Option<&str>) -> Option<LinuxPackage> {
    if appimage {
        return Some(LinuxPackage::AppImage);
    }
    match marker.map(str::trim) {
        Some("deb") => Some(LinuxPackage::Deb),
        Some("rpm") => Some(LinuxPackage::Rpm),
        _ => None,
    }
}

/// The update file entries a Linux copy reads, its own first. A `.deb` or
/// `.rpm` never takes the AppImage (`linux-x86_64`).
#[cfg(any(target_os = "linux", test))]
const fn linux_platform_keys(package: Option<LinuxPackage>) -> &'static [&'static str] {
    match package {
        Some(LinuxPackage::AppImage) => &["linux-x86_64-appimage", "linux-x86_64"],
        Some(LinuxPackage::Deb) => &["linux-x86_64-deb"],
        Some(LinuxPackage::Rpm) => &["linux-x86_64-rpm"],
        None => &[],
    }
}

#[cfg(target_os = "linux")]
static LINUX_PACKAGE: std::sync::LazyLock<Option<LinuxPackage>> = std::sync::LazyLock::new(|| {
    let marker = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join(PACKAGE_MARKER)))
        .and_then(|path| std::fs::read_to_string(path).ok());
    let package = linux_package_from(std::env::var_os("APPIMAGE").is_some(), marker.as_deref());
    log::info!(
        "installed as {}",
        match package {
            Some(LinuxPackage::AppImage) => "an AppImage",
            Some(LinuxPackage::Deb) => "a .deb",
            Some(LinuxPackage::Rpm) => "an .rpm",
            None => "no package the updater knows: no updates",
        }
    );
    package
});

#[cfg(target_os = "linux")]
fn linux_package() -> Option<LinuxPackage> {
    *LINUX_PACKAGE
}

/// Static update manifest file name for `channel`.
pub const fn update_file(channel: ReleaseChannel) -> &'static str {
    match channel {
        ReleaseChannel::Latest => "latest.json",
        ReleaseChannel::Beta => "beta.json",
    }
}

/// Download URL for `channel`'s update manifest on the `updater` release.
pub fn endpoint(channel: ReleaseChannel) -> String {
    format!(
        "https://github.com/{}/releases/download/{UPDATER_TAG}/{}",
        github::REPOSITORY,
        update_file(channel)
    )
}

/// Whether `remote` is a strictly higher semantic version than `current`.
pub fn is_update(current: &Version, remote: &Version) -> bool {
    remote.cmp_precedence(current).is_gt()
}

/// Download progress in percent; 0 while total size is unknown or zero.
pub fn percent(received: u64, total: Option<u64>) -> u8 {
    match total {
        Some(total) if total > 0 => u8::try_from(received.min(total) * 100 / total).unwrap_or(100),
        _ => 0,
    }
}

/// Next periodic update check timestamp by wall clock (Unix ms).
pub const fn next_check_at(checked_at: i64) -> i64 {
    checked_at + CHECK_INTERVAL_MS
}

/// Extracts the `version:<v>` field from a minisign trusted comment.
pub fn signed_version(trusted_comment: &str) -> Option<&str> {
    trusted_comment
        .split('\t')
        .find_map(|field| field.strip_prefix("version:"))
}

/// Verifies `bytes` against `signature_b64` and `pubkey_b64`, requiring the
/// signed trusted comment to bind `announced_version`.
pub fn verify_signature(
    bytes: &[u8],
    signature_b64: &str,
    pubkey_b64: &str,
    announced_version: &str,
) -> Result<(), String> {
    let pubkey_bytes = BASE64
        .decode(pubkey_b64.trim())
        .map_err(|e| format!("invalid updater pubkey base64: {e}"))?;
    let pubkey_str = std::str::from_utf8(&pubkey_bytes)
        .map_err(|e| format!("invalid updater pubkey utf8: {e}"))?;
    let public_key =
        PublicKey::decode(pubkey_str).map_err(|e| format!("invalid updater pubkey: {e}"))?;

    let sig_bytes = BASE64
        .decode(signature_b64.trim())
        .map_err(|e| format!("invalid signature base64: {e}"))?;
    let sig_str =
        std::str::from_utf8(&sig_bytes).map_err(|e| format!("invalid signature utf8: {e}"))?;
    let signature =
        Signature::decode(sig_str).map_err(|e| format!("invalid minisign signature: {e}"))?;

    if signed_version(signature.trusted_comment()) != Some(announced_version) {
        return Err(format!(
            "signature version mismatch for announced version {announced_version}"
        ));
    }

    public_key
        .verify(bytes, &signature, false)
        .map_err(|e| format!("signature verification failed: {e}"))
}

fn platform_keys() -> &'static [&'static str] {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        &["windows-x86_64"]
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        &["darwin-aarch64"]
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        &["darwin-x86_64"]
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        linux_platform_keys(linux_package())
    }
    #[cfg(not(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
    )))]
    {
        &[]
    }
}

fn set_state(core: &AppCore, state: UpdateState) {
    if core.store.read(|u: &Update| u.state == state) {
        return;
    }
    core.store.update::<Update>(|u| u.state = state);
}

impl Updater {
    /// Checks for updates in the background if enabled, not already checking, and no update is ready.
    pub fn check_now(self: &Arc<Self>, core: &Arc<AppCore>) {
        let ready = self
            .ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some();
        if !ENABLED || ready || self.checking.swap(true, Ordering::SeqCst) {
            return;
        }
        let this = Arc::clone(self);
        let core_handle = Arc::clone(core);
        core.spawn(async move {
            let ready = this.check_and_download(&core_handle).await;
            this.checking.store(false, Ordering::SeqCst);
            if ready {
                core_handle.scheduler.clear(Deadline::UpdateCheck);
            } else {
                core_handle.scheduler.set(
                    Deadline::UpdateCheck,
                    next_check_at(core_handle.scheduler.now()),
                );
            }
        });
    }

    async fn check_and_download(&self, core: &Arc<AppCore>) -> bool {
        let channel = core.store.read(|u: &Update| u.channel);
        match self.try_download(core, channel).await {
            Ok(ready) => ready,
            Err(error) => {
                log::error!("update check on {channel:?} failed: {error}");
                set_state(core, UpdateState::None);
                false
            }
        }
    }

    async fn try_download(
        &self,
        core: &Arc<AppCore>,
        channel: ReleaseChannel,
    ) -> Result<bool, String> {
        let client = ninja::http::client(auth::user_agent())
            .map_err(|e| format!("cannot build update HTTP client: {e}"))?;

        let manifest: UpdateManifest = client
            .get(endpoint(channel))
            .send()
            .await
            .map_err(|e| format!("update manifest request failed: {e}"))?
            .error_for_status()
            .map_err(|e| format!("update manifest HTTP error: {e}"))?
            .json()
            .await
            .map_err(|e| format!("invalid update manifest JSON: {e}"))?;

        let current = Version::parse(env!("CARGO_PKG_VERSION"))
            .map_err(|e| format!("invalid current version: {e}"))?;
        let remote = Version::parse(&manifest.version)
            .map_err(|e| format!("invalid remote version {}: {e}", manifest.version))?;
        if !is_update(&current, &remote) {
            set_state(core, UpdateState::None);
            return Ok(false);
        }

        let Some(asset) = platform_keys()
            .iter()
            .find_map(|key| manifest.platforms.get(*key))
        else {
            set_state(core, UpdateState::None);
            return Ok(false);
        };

        let version = manifest.version.clone();
        set_state(
            core,
            UpdateState::Available {
                version: version.clone(),
            },
        );

        let mut response = client
            .get(&asset.url)
            .timeout(std::time::Duration::from_secs(300))
            .send()
            .await
            .map_err(|e| format!("update download request failed: {e}"))?
            .error_for_status()
            .map_err(|e| format!("update download HTTP error: {e}"))?;

        let total = response.content_length();
        let mut bytes = Vec::with_capacity(total.unwrap_or(0) as usize);
        let mut received = 0u64;
        let mut shown = None;

        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| format!("update download stream failed: {e}"))?
        {
            received += chunk.len() as u64;
            bytes.extend_from_slice(&chunk);
            let pct = percent(received, total);
            if shown != Some(pct) {
                shown = Some(pct);
                set_state(
                    core,
                    UpdateState::Downloading {
                        version: version.clone(),
                        percent: pct,
                    },
                );
            }
        }

        verify_signature(&bytes, &asset.signature, PUBKEY, &version)?;

        *self.ready.lock().unwrap_or_else(PoisonError::into_inner) = Some(Ready {
            version: version.clone(),
            signature: asset.signature.clone(),
            bytes,
        });
        set_state(core, UpdateState::Ready { version });
        Ok(true)
    }

    /// Re-verifies the downloaded update, marks clean exit, launches the platform
    /// installer/replacement, and requests app quit.
    pub async fn install(
        self: &Arc<Self>,
        core: &Arc<AppCore>,
        host_tx: &mpsc::UnboundedSender<HostCommand>,
    ) -> Result<(), String> {
        let _held = slot::cancel_and_hold(core).await;

        let ready = self
            .ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .ok_or_else(|| "no downloaded update is ready".to_owned())?;

        if let Err(err) = verify_signature(&ready.bytes, &ready.signature, PUBKEY, &ready.version) {
            *self.ready.lock().unwrap_or_else(PoisonError::into_inner) = Some(ready);
            return Err(err);
        }

        diagnostics::mark_clean_exit(&core.pool).await;
        log::info!("installing update v{}", ready.version);

        // A package install waits for the admin password: off the async workers.
        let (ready, installed) = tokio::task::spawn_blocking(move || {
            let installed = apply_platform_install(&ready);
            (ready, installed)
        })
        .await
        .map_err(|e| format!("update install task failed: {e}"))?;
        if let Err(err) = installed {
            log::warn!("update v{} not installed: {err}", ready.version);
            *self.ready.lock().unwrap_or_else(PoisonError::into_inner) = Some(ready);
            if let Err(mark_err) = diagnostics::mark_running(&core.pool).await {
                log::warn!("cannot restore running session marker: {mark_err}");
            }
            return Err(err);
        }

        log::info!("update v{} installed, quitting", ready.version);
        let _ = host_tx.send(HostCommand::Quit);
        Ok(())
    }
}

#[cfg(target_os = "windows")]
fn apply_platform_install(ready: &Ready) -> Result<(), String> {
    let path = std::env::temp_dir().join(format!("exilence-ce-ng-update-{}.exe", ready.version));
    std::fs::write(&path, &ready.bytes)
        .map_err(|e| format!("cannot write installer to {}: {e}", path.display()))?;
    std::process::Command::new(&path)
        .arg("/S")
        .spawn()
        .map_err(|e| format!("cannot launch installer {}: {e}", path.display()))?;
    log::info!("started the installer {} /S", path.display());
    Ok(())
}

#[cfg(target_os = "macos")]
fn apply_platform_install(ready: &Ready) -> Result<(), String> {
    let current_exe =
        std::env::current_exe().map_err(|e| format!("cannot locate current executable: {e}"))?;
    let current_app = current_exe
        .ancestors()
        .find(|p| p.extension().is_some_and(|ext| ext == "app"))
        .ok_or_else(|| "automatic update requires running from a .app bundle".to_owned())?
        .to_path_buf();

    let stage_dir = std::env::temp_dir().join(format!("exilence-ce-ng-update-{}", ready.version));
    let _ = std::fs::remove_dir_all(&stage_dir);
    std::fs::create_dir_all(&stage_dir).map_err(|e| format!("cannot create staging dir: {e}"))?;
    let archive_path = stage_dir.join("update.app.tar.gz");
    std::fs::write(&archive_path, &ready.bytes)
        .map_err(|e| format!("cannot write update archive: {e}"))?;

    let status = std::process::Command::new("tar")
        .arg("-xzf")
        .arg(&archive_path)
        .arg("-C")
        .arg(&stage_dir)
        .status()
        .map_err(|e| format!("cannot run tar: {e}"))?;
    if !status.success() {
        return Err(format!("tar exited with status {status}"));
    }

    let extracted_app = std::fs::read_dir(&stage_dir)
        .map_err(|e| format!("cannot read staging dir: {e}"))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|p| p.extension().is_some_and(|ext| ext == "app"))
        .ok_or_else(|| "extracted archive did not contain a .app bundle".to_owned())?;
    log::info!("extracted {}", extracted_app.display());

    let backup_app = stage_dir.join("previous.app");
    std::fs::rename(&current_app, &backup_app)
        .map_err(|e| format!("cannot move current app bundle: {e}"))?;
    if let Err(err) = std::fs::rename(&extracted_app, &current_app) {
        let _ = std::fs::rename(&backup_app, &current_app);
        return Err(format!("cannot install new app bundle: {err}"));
    }
    log::info!("replaced {}", current_app.display());
    let _ = std::fs::remove_dir_all(&stage_dir);

    restart_after_exit(&current_app)
}

#[cfg(target_os = "linux")]
fn apply_platform_install(ready: &Ready) -> Result<(), String> {
    match linux_package() {
        Some(LinuxPackage::AppImage) => install_appimage(ready),
        Some(LinuxPackage::Deb) => install_package(ready, ".deb", &["dpkg", "-i"]),
        Some(LinuxPackage::Rpm) => install_package(ready, ".rpm", &["rpm", "-U"]),
        None => Err("this copy has no update entry".to_owned()),
    }
}

/// Replaces the running AppImage in place and starts it once this process
/// has exited.
#[cfg(target_os = "linux")]
fn install_appimage(ready: &Ready) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;

    let appimage_path = std::env::var_os("APPIMAGE")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| "APPIMAGE is not set".to_owned())?;
    let parent = appimage_path
        .parent()
        .ok_or_else(|| "AppImage path has no parent directory".to_owned())?;
    let tmp_path = parent.join(format!(".exilence-ce-ng-update-{}.AppImage", ready.version));
    std::fs::write(&tmp_path, &ready.bytes)
        .map_err(|e| format!("cannot write AppImage update: {e}"))?;
    std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("cannot mark updated AppImage executable: {e}"))?;
    std::fs::rename(&tmp_path, &appimage_path)
        .map_err(|e| format!("cannot replace AppImage: {e}"))?;
    log::info!("replaced {}", appimage_path.display());
    restart_after_exit(&appimage_path)
}

/// Installs a `.deb` or `.rpm` with its package manager, which asks for the
/// admin password through polkit (`pkexec`), then starts the new version once
/// this process has exited.
#[cfg(target_os = "linux")]
fn install_package(ready: &Ready, suffix: &str, command: &[&str]) -> Result<(), String> {
    use std::io::Write as _;

    // Before installing: once the binary is replaced, `/proc/self/exe` ends
    // in " (deleted)".
    let exe =
        std::env::current_exe().map_err(|e| format!("cannot locate current executable: {e}"))?;
    // Owner-only, random name: nobody swaps the verified package before root
    // installs it.
    let mut package = tempfile::Builder::new()
        .prefix(&format!("exilence-ce-ng-update-{}-", ready.version))
        .suffix(suffix)
        .tempfile()
        .map_err(|e| format!("cannot create the update package file: {e}"))?;
    package
        .write_all(&ready.bytes)
        .and_then(|()| package.flush())
        .map_err(|e| format!("cannot write the update package: {e}"))?;
    let status = std::process::Command::new("pkexec")
        .args(command)
        .arg(package.path())
        .status()
        .map_err(|e| format!("cannot run pkexec: {e}"))?;
    log::info!(
        "pkexec {} {}: {status}",
        command.join(" "),
        package.path().display()
    );
    if !status.success() {
        return Err(format!("{} exited with {status}", command.join(" ")));
    }
    restart_after_exit(&exe)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn restart_after_exit(app: &std::path::Path) -> Result<(), String> {
    crate::restart::after_exit(app).map_err(|e| format!("cannot restart {}: {e}", app.display()))
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn apply_platform_install(_ready: &Ready) -> Result<(), String> {
    Err("automatic updates are not supported on this platform".to_owned())
}

#[cfg(test)]
mod tests {
    use exilence_core::{Environment, clock, db, scheduler};

    use super::*;
    use crate::desktop::GpuiDesktop;

    /// A minisign public key made for these tests, as the update files hold
    /// it: the key file's text in base64.
    const TEST_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEVGQ0RBQjg5Njc0NTIzMDEKUldRQkkwVm5pYXZONzcySlh4RUMyak40aTRtejJxM05wQmhyM1VQWmZpUTZoNEM2MkxhVGswLzYK";
    /// What [`TEST_SIGNATURE`] signs.
    const TEST_UPDATE: &[u8] = b"an update installer";
    /// [`TEST_PUBKEY`]'s signature of [`TEST_UPDATE`], trusted comment
    /// `timestamp:1700000000\tfile:update.bin\tversion:2.0.0`.
    const TEST_SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIG1pbmlzaWduIHNlY3JldCBrZXkKUlVRQkkwVm5pYXZONzJhREl3cjlZano2YklLVkFNMjZIeXo1cmNRRTdxaEp6aGd0M0VkSENJR1QxK0ZKVzlPbTFlbmxWazBWTlk5bXlxbDdjcmhoTW03Rms0dkxjdzhSdkFvPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzAwMDAwMDAwCWZpbGU6dXBkYXRlLmJpbgl2ZXJzaW9uOjIuMC4wCnJ6amE3QnUwNzQzcElpa1dRUERGS09keUVkNjVmZnpPRFVQeTBOdzR3dFJqM1gwdzBwa1ZnRmhCSW8vMkpQbVk2TVBjYk1oTE8zSlJkM2JpM3JiZEN3PT0K";

    fn v(version: &str) -> Version {
        Version::parse(version).unwrap()
    }

    #[test]
    fn f16_a_signature_binds_the_update_bytes_and_version() {
        verify_signature(TEST_UPDATE, TEST_SIGNATURE, TEST_PUBKEY, "2.0.0").unwrap();

        let mut changed = TEST_UPDATE.to_vec();
        changed[0] ^= 1;
        assert!(verify_signature(&changed, TEST_SIGNATURE, TEST_PUBKEY, "2.0.0").is_err());

        // An update file announcing another version than the signed one.
        assert!(verify_signature(TEST_UPDATE, TEST_SIGNATURE, TEST_PUBKEY, "2.0.1").is_err());

        // The trusted comment rewritten to match it: its signature fails.
        let text = String::from_utf8(BASE64.decode(TEST_SIGNATURE).unwrap()).unwrap();
        let rewritten = BASE64.encode(text.replace("version:2.0.0", "version:2.0.1"));
        assert!(verify_signature(TEST_UPDATE, &rewritten, TEST_PUBKEY, "2.0.1").is_err());

        // The release key did not sign it.
        assert!(verify_signature(TEST_UPDATE, TEST_SIGNATURE, PUBKEY, "2.0.0").is_err());
    }

    #[test]
    fn f16_install_update_without_a_downloaded_update_fails() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (host_tx, mut host_rx) = mpsc::unbounded_channel();
        let installed = runtime.block_on(async {
            let pool = db::open(dir.path()).await.unwrap();
            // Nothing listens there: the test reaches no server.
            let nowhere = "http://127.0.0.1:9".to_owned();
            let environment = Environment {
                backend_url: nowhere.clone(),
                ggg_url: nowhere.clone(),
                ninja_url: nowhere.clone(),
                github_raw_url: nowhere,
                clock: Arc::new(clock::SystemClock),
                jitter: Arc::new(scheduler::OsJitter),
                desktop: Arc::new(GpuiDesktop::new(host_tx.clone())),
                legacy_folders: Vec::new(),
            };
            let core = AppCore::open(
                pool,
                environment,
                dir.path().to_path_buf(),
                dir.path().join("logs"),
                true,
            )
            .await
            .unwrap();
            Arc::new(Updater::default()).install(&core, &host_tx).await
        });
        assert!(installed.is_err());
        assert!(host_rx.try_recv().is_err(), "the app quit");
    }

    #[test]
    fn f16_pubkey_decodes() {
        let decoded = BASE64.decode(PUBKEY).unwrap();
        let text = std::str::from_utf8(&decoded).unwrap();
        PublicKey::decode(text).unwrap();
    }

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
    fn f16_each_linux_package_reads_its_own_update_entry() {
        assert_eq!(
            linux_platform_keys(linux_package_from(true, None)),
            ["linux-x86_64-appimage", "linux-x86_64"]
        );
        // An AppImage is an AppImage, whatever lies beside a binary.
        assert_eq!(
            linux_package_from(true, Some("deb")),
            Some(LinuxPackage::AppImage)
        );
        assert_eq!(
            linux_platform_keys(linux_package_from(false, Some("deb\n"))),
            ["linux-x86_64-deb"]
        );
        assert_eq!(
            linux_platform_keys(linux_package_from(false, Some("rpm"))),
            ["linux-x86_64-rpm"]
        );
        // No marker and no AppImage: no entry, so never the AppImage.
        assert!(linux_platform_keys(linux_package_from(false, None)).is_empty());
        assert!(linux_platform_keys(linux_package_from(false, Some("snap"))).is_empty());
    }

    #[test]
    fn f16_an_rpm_or_distro_package_offers_no_release_channel() {
        assert!(offers_channel_choice(false, false));
        assert!(!offers_channel_choice(false, true));
        assert!(!offers_channel_choice(true, false));
    }

    #[test]
    fn d23_only_a_higher_version_is_an_update() {
        assert!(is_update(&v("2.0.0-beta.3"), &v("2.0.0")));
        assert!(is_update(&v("2.0.0-beta.9"), &v("2.0.0-beta.10")));
        assert!(is_update(&v("2.0.0"), &v("2.0.1")));
        assert!(!is_update(&v("2.0.0"), &v("2.0.0")));
        assert!(!is_update(&v("2.0.0"), &v("2.0.0+rebuild")));
    }

    #[test]
    fn d23_switching_from_beta_to_latest_stable_never_downgrades() {
        let installed = v("2.1.0-beta.2");
        assert!(!is_update(&installed, &v("2.0.1")));
        assert!(is_update(&installed, &v("2.1.0")));
    }

    #[test]
    fn f16_download_progress_in_percent() {
        assert_eq!(percent(0, Some(200)), 0);
        assert_eq!(percent(50, Some(200)), 25);
        assert_eq!(percent(200, Some(200)), 100);
        assert_eq!(percent(300, Some(200)), 100);
        assert_eq!(percent(100, None), 0);
        assert_eq!(percent(100, Some(0)), 0);
    }

    #[test]
    fn f16_checks_every_five_minutes_by_wall_clock() {
        let checked_at = 1_700_000_000_000;
        assert_eq!(next_check_at(checked_at), checked_at + 300_000);
    }

    #[test]
    fn f16_signed_version_parser_extracts_tab_separated_version() {
        assert_eq!(
            signed_version("timestamp:1700000000\tfile:app.tar.gz\tversion:2.0.0-beta.4"),
            Some("2.0.0-beta.4")
        );
        assert_eq!(
            signed_version("timestamp:1700000000\tfile:app.tar.gz"),
            None
        );
    }

    #[test]
    fn f16_updater_http_client_builds_without_panic() {
        ninja::http::client(auth::user_agent()).unwrap();
    }
}
