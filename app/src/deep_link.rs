//! Deep-link OAuth scheme handling (`exilence-ce-ng://`) and single-instance
//! forwarding over a local loopback port.

use std::fs;
use std::io::{self, Write};
use std::net::{SocketAddr, TcpListener as StdTcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use exilence_core::{AppCore, auth};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::TcpListener;

const INSTANCE_PORT_FILE: &str = "instance.port";
const SHOW_COMMAND: &str = "SHOW";
const CONNECT_TIMEOUT: Duration = Duration::from_millis(250);

/// Returns the first `exilence-ce-ng://` URI passed in `args`.
pub fn extract_deep_link(args: impl IntoIterator<Item = String>) -> Option<String> {
    let prefix = format!("{}:", auth::DEEP_LINK_SCHEME);
    args.into_iter().find(|arg| {
        arg.get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(&prefix))
            && arg[prefix.len()..].starts_with("//")
    })
}

/// Registers `HKCU\Software\Classes\exilence-ce-ng` for current-user launches.
#[cfg(windows)]
pub fn register_scheme() -> io::Result<()> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    let exe = std::env::current_exe()?;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let base_path = format!(r"Software\Classes\{}", auth::DEEP_LINK_SCHEME);
    let (scheme_key, _) = hkcu.create_subkey(&base_path)?;
    scheme_key.set_value("", &"URL:Exilence CE NG Protocol")?;
    scheme_key.set_value("URL Protocol", &"")?;

    let (cmd_key, _) = scheme_key.create_subkey(r"shell\open\command")?;
    let command = format!("\"{}\" \"%1\"", exe.display());
    cmd_key.set_value("", &command)?;
    Ok(())
}

/// Registers nothing on non-Windows hosts in Milestone 1.
#[cfg(not(windows))]
pub fn register_scheme() -> io::Result<()> {
    Ok(())
}

/// If a running instance is listening on `data_dir/instance.port`, forwards
/// `deep_link` (or `SHOW`) to it and returns `true`.
pub fn try_forward_to_existing(data_dir: &Path, deep_link: Option<&str>) -> bool {
    let Ok(port_text) = fs::read_to_string(data_dir.join(INSTANCE_PORT_FILE)) else {
        return false;
    };
    let Ok(port) = port_text.trim().parse::<u16>() else {
        return false;
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) else {
        return false;
    };
    let payload = deep_link.unwrap_or(SHOW_COMMAND);
    writeln!(stream, "{payload}").is_ok() && stream.flush().is_ok()
}

/// Binds a loopback listener, writes `data_dir/instance.port`, and dispatches
/// incoming deep-link lines to `auth::open_deep_link`.
pub fn start_listener(data_dir: &Path, core: Arc<AppCore>) -> io::Result<()> {
    let runtime = core.runtime.clone();
    start_listener_with(data_dir, &runtime, move |line| {
        if line == SHOW_COMMAND {
            core.desktop.show_main_window();
        } else {
            auth::open_deep_link(&core, &line);
        }
    })
    .map(|_port| ())
}

fn start_listener_with(
    data_dir: &Path,
    runtime: &tokio::runtime::Handle,
    on_line: impl Fn(String) + Send + Sync + 'static,
) -> io::Result<u16> {
    fs::create_dir_all(data_dir)?;
    let std_listener = StdTcpListener::bind("127.0.0.1:0")?;
    let port = std_listener.local_addr()?.port();
    std_listener.set_nonblocking(true)?;
    fs::write(data_dir.join(INSTANCE_PORT_FILE), port.to_string())?;

    let handler = Arc::new(on_line);
    runtime.spawn(async move {
        let listener = match TcpListener::from_std(std_listener) {
            Ok(listener) => listener,
            Err(error) => {
                log::warn!("cannot wrap single-instance listener: {error}");
                return;
            }
        };
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                continue;
            };
            let handler = Arc::clone(&handler);
            tokio::spawn(async move {
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                while let Ok(read) = reader.read_line(&mut line).await {
                    if read == 0 {
                        break;
                    }
                    let trimmed = line.trim().to_owned();
                    if !trimmed.is_empty() {
                        handler(trimmed);
                    }
                    line.clear();
                }
            });
        }
    });
    Ok(port)
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc;

    use super::*;

    #[test]
    fn extract_deep_link_finds_scheme_arg() {
        let args = vec![
            "exilence-gpui.exe".to_owned(),
            "--debug".to_owned(),
            "exilence-ce-ng://auth/callback?code=abc&state=ng-1".to_owned(),
        ];
        assert_eq!(
            extract_deep_link(args).as_deref(),
            Some("exilence-ce-ng://auth/callback?code=abc&state=ng-1")
        );
        assert_eq!(extract_deep_link(["exilence-gpui.exe".to_owned()]), None);
    }

    #[tokio::test]
    async fn tcp_handoff_forwards_deep_link_to_listener() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        start_listener_with(dir.path(), &tokio::runtime::Handle::current(), move |line| {
            let _ = tx.send(line);
        })
        .unwrap();

        let forwarded = try_forward_to_existing(
            dir.path(),
            Some("exilence-ce-ng://auth/callback?code=42&state=ng-9"),
        );
        assert!(forwarded);
        let received = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            received,
            "exilence-ce-ng://auth/callback?code=42&state=ng-9"
        );
    }
}
