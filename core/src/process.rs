//! Waiting for another process to exit: a restarted app waits for the one
//! that restarted it (Reset data, an update install).

use std::time::Duration;

/// Whether process `pid` is gone (or cannot be found) within `bound`.
#[cfg(unix)]
pub fn exited_within(pid: u32, bound: Duration) -> bool {
    // 0 and negative IDs name process groups.
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return true;
    };
    if pid == 0 {
        return true;
    }
    let start = std::time::Instant::now();
    loop {
        // SAFETY: signal 0 sends nothing; it only checks that `pid` exists.
        if unsafe { libc::kill(pid, 0) } == -1
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            return true;
        }
        if start.elapsed() >= bound {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Whether process `pid` is gone (or cannot be found) within `bound`.
#[cfg(windows)]
pub fn exited_within(pid: u32, bound: Duration) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    // SAFETY: no pointers; a null handle means no such process.
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if process.is_null() {
        return true;
    }
    // Below `INFINITE` (`u32::MAX`).
    let millis = u32::try_from(bound.as_millis()).unwrap_or(u32::MAX - 1);
    // SAFETY: `process` is an open handle, closed right after.
    let waited = unsafe { WaitForSingleObject(process, millis) };
    // SAFETY: as above, closed once.
    unsafe { CloseHandle(process) };
    waited != WAIT_TIMEOUT
}

#[cfg(test)]
mod tests {
    use std::process::{Child, Command, Stdio};
    use std::thread;
    use std::time::Instant;

    use super::*;

    /// A process that runs until the test ends it, standing in for the app
    /// that restarts.
    fn long_running() -> Child {
        let (program, args): (&str, &[&str]) = if cfg!(windows) {
            ("ping", &["-n", "120", "127.0.0.1"])
        } else {
            ("sleep", &["120"])
        };
        Command::new(program)
            .args(args)
            .stdout(Stdio::null())
            .spawn()
            .unwrap()
    }

    #[test]
    fn f17_a_restarted_app_goes_on_once_the_old_process_exited() {
        let mut old = long_running();
        let pid = old.id();
        let waiting =
            thread::spawn(move || (exited_within(pid, Duration::from_secs(10)), Instant::now()));
        // The old process quits a while after the restart.
        thread::sleep(Duration::from_millis(300));
        let exiting = Instant::now();
        old.kill().unwrap();
        old.wait().unwrap();

        let (exited, finished) = waiting.join().unwrap();
        assert!(exited);
        assert!(finished >= exiting, "went on while the old process ran");
        assert!(
            finished - exiting < Duration::from_secs(5),
            "waited past the exit"
        );
    }

    #[test]
    fn f17_a_restarted_app_waits_for_an_old_process_that_never_exits_only_so_long() {
        // Still running, or its ID taken by another process.
        let mut old = long_running();
        let start = Instant::now();
        let exited = exited_within(old.id(), Duration::from_millis(200));
        let waited = start.elapsed();
        old.kill().unwrap();
        old.wait().unwrap();

        assert!(!exited);
        // Windows timeouts may end a timer tick early.
        assert!(waited >= Duration::from_millis(150), "{waited:?}");
        assert!(waited < Duration::from_secs(3), "{waited:?}");
    }
}
