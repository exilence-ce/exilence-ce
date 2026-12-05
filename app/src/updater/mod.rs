//! Native minisign-verified autoupdater (F16, ADR 0003).
//!
//! Release builds (non-distro) check `latest.json` or `beta.json` on the
//! `updater` GitHub release at launch and every 5 minutes, download any newer
//! release for this platform, verify its minisign signature + signed version,
//! and install it when the user clicks the title bar banner. The flow lives
//! here; `source` fetches update files and `install` installs them.

mod install;
mod source;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use exilence_core::scheduler::Deadline;
use exilence_core::{AppCore, DISTRO_PACKAGE, diagnostics, slot};
use ipc::slices::{Update, UpdateState};
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use tokio::sync::mpsc;

use crate::desktop::HostCommand;
use install::{Installer, PlatformInstaller};
use source::{GithubSource, UpdateSource};

/// Whether this build checks for updates: release builds not managed by a distro package manager.
pub const ENABLED: bool = cfg!(not(debug_assertions)) && !DISTRO_PACKAGE;

/// Time from the end of one check to the next, in milliseconds.
pub const CHECK_INTERVAL_MS: i64 = 5 * 60 * 1000;

/// Base64-encoded minisign public key matching the release signing key.
const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEY1MUQyRDRCNTQ2N0JEMTgKUldRWXZXZFVTeTBkOVJKNlg5UTErakV0T1JPR3UvTUVEMlRBTFpUTnoxN3BIOEhIWS92UXlzVFQK";

/// What a build is and trusts: its version, the update file entries it
/// reads, its own first, and the key its updates are signed with.
#[derive(Clone, Copy, Debug)]
struct Release {
    version: &'static str,
    platform_keys: &'static [&'static str],
    pubkey: &'static str,
}

impl Release {
    fn this_build() -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION"),
            platform_keys: platform_keys(),
            pubkey: PUBKEY,
        }
    }
}

/// A downloaded update whose signature matched.
pub struct Ready {
    version: String,
    signature: String,
    bytes: Vec<u8>,
}

/// Checks for updates, downloads and verifies them, and installs them. Only
/// the updater writes the Update slice's state:
/// `None → Available → Downloading → Ready`, back to `None` when a check
/// fails.
pub struct Updater<S = GithubSource, I = PlatformInstaller> {
    release: Release,
    source: S,
    installer: I,
    checking: AtomicBool,
    ready: Mutex<Option<Ready>>,
}

impl Default for Updater {
    fn default() -> Self {
        Self::new(Release::this_build(), GithubSource, PlatformInstaller)
    }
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

impl<S: UpdateSource, I: Installer> Updater<S, I> {
    const fn new(release: Release, source: S, installer: I) -> Self {
        Self {
            release,
            source,
            installer,
            checking: AtomicBool::new(false),
            ready: Mutex::new(None),
        }
    }

    fn take_ready(&self) -> Option<Ready> {
        self.ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    fn keep_ready(&self, ready: Ready) {
        *self.ready.lock().unwrap_or_else(PoisonError::into_inner) = Some(ready);
    }

    /// Checks for updates in the background if this build updates itself.
    pub fn check_now(self: &Arc<Self>, core: &Arc<AppCore>) {
        if !ENABLED {
            return;
        }
        let this = Arc::clone(self);
        let core_handle = Arc::clone(core);
        core.spawn(async move { this.check(&core_handle).await });
    }

    /// One check, unless one runs or an update is ready: once one is ready,
    /// checking stops until the next start. Otherwise the next check is in
    /// five minutes.
    async fn check(&self, core: &Arc<AppCore>) {
        let ready = self
            .ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some();
        if ready || self.checking.swap(true, Ordering::SeqCst) {
            return;
        }
        let channel = core.store.read(|u: &Update| u.channel);
        let ready = match self.download(core, channel).await {
            Ok(ready) => ready,
            Err(error) => {
                log::error!("update check on {channel:?} failed: {error}");
                set_state(core, UpdateState::None);
                false
            }
        };
        self.checking.store(false, Ordering::SeqCst);
        if ready {
            core.scheduler.clear(Deadline::UpdateCheck);
        } else {
            core.scheduler
                .set(Deadline::UpdateCheck, next_check_at(core.scheduler.now()));
        }
    }

    /// Reads `channel`'s update file and downloads a newer update for this
    /// platform; returns whether one is ready.
    async fn download(
        &self,
        core: &Arc<AppCore>,
        channel: ipc::slices::ReleaseChannel,
    ) -> Result<bool, String> {
        let manifest = self.source.manifest(channel).await?;
        let current = Version::parse(self.release.version)
            .map_err(|e| format!("invalid current version: {e}"))?;
        let remote = Version::parse(&manifest.version)
            .map_err(|e| format!("invalid remote version {}: {e}", manifest.version))?;
        if !is_update(&current, &remote) {
            set_state(core, UpdateState::None);
            return Ok(false);
        }
        let Some(asset) = self
            .release
            .platform_keys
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
        let mut shown = None;
        let bytes = self
            .source
            .download(&asset.url, |received, total| {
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
            })
            .await?;
        verify_signature(&bytes, &asset.signature, self.release.pubkey, &version)?;

        self.keep_ready(Ready {
            version: version.clone(),
            signature: asset.signature.clone(),
            bytes,
        });
        set_state(core, UpdateState::Ready { version });
        Ok(true)
    }

    /// Re-verifies the downloaded update, cancels a running Snapshot, marks a
    /// clean exit, runs the installer and quits. A failed install keeps the
    /// update ready and the app running.
    pub async fn install(
        self: &Arc<Self>,
        core: &Arc<AppCore>,
        host_tx: &mpsc::UnboundedSender<HostCommand>,
    ) -> Result<(), String> {
        let _held = slot::cancel_and_hold(core).await;

        let ready = self
            .take_ready()
            .ok_or_else(|| "no downloaded update is ready".to_owned())?;

        if let Err(err) = verify_signature(
            &ready.bytes,
            &ready.signature,
            self.release.pubkey,
            &ready.version,
        ) {
            self.keep_ready(ready);
            return Err(err);
        }

        diagnostics::mark_clean_exit(&core.pool).await;
        log::info!("installing update v{}", ready.version);

        // A package install waits for the admin password: off the async workers.
        let this = Arc::clone(self);
        let (ready, installed) = tokio::task::spawn_blocking(move || {
            let installed = this.installer.install(&ready);
            (ready, installed)
        })
        .await
        .map_err(|e| format!("update install task failed: {e}"))?;
        if let Err(err) = installed {
            log::warn!("update v{} not installed: {err}", ready.version);
            self.keep_ready(ready);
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::future::Future;
    use std::sync::atomic::AtomicUsize;

    use ipc::Event;
    use ipc::slices::ReleaseChannel;

    use super::source::{PlatformAsset, UpdateManifest};
    use super::*;
    use crate::test_support::test_core;

    /// A minisign public key made for these tests, as the update files hold
    /// it: the key file's text in base64.
    const TEST_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEVGQ0RBQjg5Njc0NTIzMDEKUldRQkkwVm5pYXZONzcySlh4RUMyak40aTRtejJxM05wQmhyM1VQWmZpUTZoNEM2MkxhVGswLzYK";
    /// What [`TEST_SIGNATURE`] signs.
    const TEST_UPDATE: &[u8] = b"an update installer";
    /// [`TEST_PUBKEY`]'s signature of [`TEST_UPDATE`], trusted comment
    /// `timestamp:1700000000\tfile:update.bin\tversion:2.0.0`.
    const TEST_SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIG1pbmlzaWduIHNlY3JldCBrZXkKUlVRQkkwVm5pYXZONzJhREl3cjlZano2YklLVkFNMjZIeXo1cmNRRTdxaEp6aGd0M0VkSENJR1QxK0ZKVzlPbTFlbmxWazBWTlk5bXlxbDdjcmhoTW03Rms0dkxjdzhSdkFvPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzAwMDAwMDAwCWZpbGU6dXBkYXRlLmJpbgl2ZXJzaW9uOjIuMC4wCnJ6amE3QnUwNzQzcElpa1dRUERGS09keUVkNjVmZnpPRFVQeTBOdzR3dFJqM1gwdzBwa1ZnRmhCSW8vMkpQbVk2TVBjYk1oTE8zSlJkM2JpM3JiZEN3PT0K";
    /// The update file entry the fake build reads.
    const TEST_PLATFORM: &str = "test-x86_64";

    fn v(version: &str) -> Version {
        Version::parse(version).unwrap()
    }

    /// Update files announcing 2.0.0 for [`TEST_PLATFORM`], whose download
    /// is `bytes`, delivered in two halves.
    struct FakeSource {
        bytes: &'static [u8],
        manifests: AtomicUsize,
    }

    impl UpdateSource for FakeSource {
        fn manifest(
            &self,
            _: ReleaseChannel,
        ) -> impl Future<Output = Result<UpdateManifest, String>> + Send {
            self.manifests.fetch_add(1, Ordering::SeqCst);
            let asset = PlatformAsset {
                url: "https://updates.test/2.0.0".to_owned(),
                signature: TEST_SIGNATURE.to_owned(),
            };
            let manifest = UpdateManifest {
                version: "2.0.0".to_owned(),
                platforms: BTreeMap::from([(TEST_PLATFORM.to_owned(), asset)]),
            };
            async move { Ok(manifest) }
        }

        fn download(
            &self,
            _: &str,
            mut progress: impl FnMut(u64, Option<u64>) + Send,
        ) -> impl Future<Output = Result<Vec<u8>, String>> + Send {
            let bytes = self.bytes.to_vec();
            async move {
                let total = bytes.len() as u64;
                progress(total / 2, Some(total));
                progress(total, Some(total));
                Ok(bytes)
            }
        }
    }

    /// An installer that fails while `fails` is set.
    #[derive(Default)]
    struct FakeInstaller {
        fails: AtomicBool,
    }

    impl Installer for FakeInstaller {
        fn install(&self, _: &Ready) -> Result<(), String> {
            if self.fails.load(Ordering::SeqCst) {
                Err("the installer failed".to_owned())
            } else {
                Ok(())
            }
        }
    }

    type FakeUpdater = Arc<Updater<FakeSource, FakeInstaller>>;

    /// A build of `version` reading the update file entries `platform_keys`,
    /// trusting the test key, whose downloads are `bytes`.
    fn updater(
        version: &'static str,
        platform_keys: &'static [&'static str],
        bytes: &'static [u8],
    ) -> FakeUpdater {
        Arc::new(Updater::new(
            Release {
                version,
                platform_keys,
                pubkey: TEST_PUBKEY,
            },
            FakeSource {
                bytes,
                manifests: AtomicUsize::new(0),
            },
            FakeInstaller::default(),
        ))
    }

    /// The update states `check` went through.
    fn states_of_a_check(
        test: &crate::test_support::TestCore,
        updater: &FakeUpdater,
    ) -> Vec<UpdateState> {
        let mut events = test.core.store.subscribe();
        test.runtime.block_on(updater.check(&test.core));
        std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|event| match event {
                Event::Update(update) => Some(update.state),
                _ => None,
            })
            .collect()
    }

    fn next_check(test: &crate::test_support::TestCore) -> Option<i64> {
        test.core
            .scheduler
            .due_at(Deadline::UpdateCheck)
            .map(|at| at - test.core.scheduler.now())
    }

    #[test]
    fn f16_a_newer_signed_update_is_downloaded_then_ready_and_checking_stops() {
        let test = test_core();
        let updater = updater("1.9.0", &[TEST_PLATFORM], TEST_UPDATE);

        let version = || "2.0.0".to_owned();
        assert_eq!(
            states_of_a_check(&test, &updater),
            [
                UpdateState::Available { version: version() },
                UpdateState::Downloading {
                    version: version(),
                    // The first 9 of 19 bytes.
                    percent: 47
                },
                UpdateState::Downloading {
                    version: version(),
                    percent: 100
                },
                UpdateState::Ready { version: version() },
            ]
        );
        assert_eq!(next_check(&test), None);

        assert!(states_of_a_check(&test, &updater).is_empty());
        assert_eq!(updater.source.manifests.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn f16_d23_no_newer_version_or_no_file_for_this_platform_offers_nothing() {
        let test = test_core();
        for updater in [
            updater("2.0.0", &[TEST_PLATFORM], TEST_UPDATE),
            updater("1.9.0", &["another-platform"], TEST_UPDATE),
        ] {
            assert!(states_of_a_check(&test, &updater).is_empty());
            let next = next_check(&test).unwrap();
            assert!((CHECK_INTERVAL_MS - 1000..=CHECK_INTERVAL_MS).contains(&next));
            assert!(updater.take_ready().is_none());
        }
    }

    #[test]
    fn f16_an_update_whose_signature_fails_is_dropped() {
        let test = test_core();
        let updater = updater("1.9.0", &[TEST_PLATFORM], b"a tampered installer");

        let states = states_of_a_check(&test, &updater);
        assert_eq!(states.last(), Some(&UpdateState::None));
        assert!(updater.take_ready().is_none());
        assert!(next_check(&test).is_some(), "checking goes on");
    }

    #[test]
    fn f16_a_failed_install_keeps_the_update_ready_and_the_app_running() {
        let test = test_core();
        let updater = updater("1.9.0", &[TEST_PLATFORM], TEST_UPDATE);
        let (host_tx, mut host_rx) = mpsc::unbounded_channel();

        assert!(
            test.runtime
                .block_on(updater.install(&test.core, &host_tx))
                .is_err(),
            "nothing is downloaded yet"
        );
        states_of_a_check(&test, &updater);
        updater.installer.fails.store(true, Ordering::SeqCst);
        assert!(
            test.runtime
                .block_on(updater.install(&test.core, &host_tx))
                .is_err()
        );
        assert!(host_rx.try_recv().is_err(), "the app quit");
        assert_eq!(
            test.core.store.read(|u: &Update| u.state.clone()),
            UpdateState::Ready {
                version: "2.0.0".to_owned()
            }
        );

        updater.installer.fails.store(false, Ordering::SeqCst);
        test.runtime
            .block_on(updater.install(&test.core, &host_tx))
            .unwrap();
        assert_eq!(host_rx.try_recv().ok(), Some(HostCommand::Quit));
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
    fn f16_pubkey_decodes() {
        let decoded = BASE64.decode(PUBKEY).unwrap();
        let text = std::str::from_utf8(&decoded).unwrap();
        PublicKey::decode(text).unwrap();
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
}
