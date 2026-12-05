//! How a verified update is installed on each platform (F16): the NSIS setup
//! on Windows, the `.app` bundle replaced on macOS, the AppImage replaced or
//! the `.deb` / `.rpm` installed through `pkexec` on Linux (ADR 0006).

use super::Ready;
#[cfg(target_os = "linux")]
use super::{LinuxPackage, linux_package};

/// Installs a downloaded, verified update. Blocking: a package install waits
/// for the admin password.
pub trait Installer: Send + Sync + 'static {
    fn install(&self, ready: &Ready) -> Result<(), String>;
}

/// This platform's installer.
#[derive(Debug, Default)]
pub struct PlatformInstaller;

impl Installer for PlatformInstaller {
    fn install(&self, ready: &Ready) -> Result<(), String> {
        apply_platform_install(ready)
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
