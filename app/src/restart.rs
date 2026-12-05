//! Starting the app again once this process has exited, after Reset data and
//! an update install. Started any earlier, the new instance would find this
//! one still running, hand over to it and exit.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Passed to the restarted app with this process's ID: it waits for that
/// process to exit before anything else.
const AFTER_EXIT: &str = "--after-exit";

/// How long a restarted app waits for the old process. Bounded, so a start
/// never hangs, also when the ID now names another process.
pub const EXIT_WAIT: Duration = Duration::from_secs(10);

/// What to start again: the AppImage, the macOS bundle, else the executable.
pub fn this_app() -> std::io::Result<PathBuf> {
    if cfg!(target_os = "linux")
        && let Some(appimage) = std::env::var_os("APPIMAGE")
    {
        return Ok(appimage.into());
    }
    let exe = std::env::current_exe()?;
    if cfg!(target_os = "macos")
        && let Some(bundle) = exe.ancestors().find(|p| is_bundle(p))
    {
        return Ok(bundle.to_owned());
    }
    Ok(exe)
}

/// Starts `app` (from [`this_app`], or the executable an update installed),
/// which waits for this process to exit.
pub fn after_exit(app: &Path) -> std::io::Result<()> {
    let pid = std::process::id().to_string();
    let mut command = if is_bundle(app) {
        let mut open = Command::new("open");
        open.arg("-n").arg(app).arg("--args");
        open
    } else {
        Command::new(app)
    };
    command.args([AFTER_EXIT, &pid]).spawn()?;
    log::info!("restarting {} once this process exits", app.display());
    Ok(())
}

/// At start: the process `--after-exit` names in `args`, if any, and whether
/// it exited within [`EXIT_WAIT`].
pub fn wait_for_previous(args: impl IntoIterator<Item = String>) -> Option<(u32, bool)> {
    let pid = previous(args)?;
    Some((pid, exilence_core::process::exited_within(pid, EXIT_WAIT)))
}

fn previous(args: impl IntoIterator<Item = String>) -> Option<u32> {
    let mut args = args.into_iter();
    args.find(|arg| arg == AFTER_EXIT)?;
    args.next()?.parse().ok()
}

fn is_bundle(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "app")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|&arg| arg.to_owned()).collect()
    }

    #[test]
    fn f17_a_restarted_app_reads_the_process_to_wait_for() {
        assert_eq!(previous(args(&["app", "--after-exit", "4242"])), Some(4242));
        assert_eq!(
            previous(args(&[
                "app",
                "--debug",
                "--after-exit",
                "7",
                "exilence-ce-ng://x"
            ])),
            Some(7)
        );
        assert_eq!(previous(args(&["app"])), None);
        assert_eq!(previous(args(&["app", "--after-exit"])), None);
        assert_eq!(previous(args(&["app", "--after-exit", "x"])), None);
    }
}
