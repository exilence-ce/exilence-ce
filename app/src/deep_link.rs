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
    log::info!(r"registered HKCU\{base_path} to run {command}");
    Ok(())
}

/// Registers `<data_home>/applications/exilence-ce-ng-handler.desktop` and sets
/// it as the default handler for `exilence-ce-ng://`.
#[cfg(target_os = "linux")]
pub fn register_scheme() -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let data_home = dirs::data_local_dir()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no local data directory"))?;
    let apps_dir = write_linux_desktop_handler(&data_home, &exe)?;

    let _ = std::process::Command::new("update-desktop-database")
        .arg(&apps_dir)
        .status();

    let desktop_name = format!("{}-handler.desktop", auth::DEEP_LINK_SCHEME);
    let mime = format!("x-scheme-handler/{}", auth::DEEP_LINK_SCHEME);
    let desktop_path = apps_dir.join(&desktop_name);
    match std::process::Command::new("xdg-mime")
        .args(["default", &desktop_name, &mime])
        .status()
    {
        Ok(status) if status.success() => {
            log::info!("registered {} for {mime}", desktop_path.display());
            Ok(())
        }
        Ok(status) => Err(io::Error::other(format!("xdg-mime exited with {status}"))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            log::info!(
                "wrote {}; no xdg-mime to make it the {mime} default",
                desktop_path.display()
            );
            Ok(())
        }
        Err(error) => Err(error),
    }
}

#[cfg(target_os = "linux")]
fn write_linux_desktop_handler(data_home: &Path, exe: &Path) -> io::Result<std::path::PathBuf> {
    let apps_dir = data_home.join("applications");
    fs::create_dir_all(&apps_dir)?;
    let desktop_path = apps_dir.join(format!("{}-handler.desktop", auth::DEEP_LINK_SCHEME));
    let content = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Exilence-CE-NG\n\
         Exec=\"{exec}\" %u\n\
         Categories=Game;\n\
         Terminal=false\n\
         NoDisplay=true\n\
         MimeType=x-scheme-handler/{scheme};\n",
        exec = exe.display(),
        scheme = auth::DEEP_LINK_SCHEME,
    );
    if fs::read(&desktop_path).ok().as_deref() != Some(content.as_bytes()) {
        fs::write(&desktop_path, content)?;
    }
    Ok(apps_dir)
}

/// Registers nothing elsewhere: the macOS bundle declares the scheme in its
/// `CFBundleURLTypes`.
#[cfg(not(any(windows, target_os = "linux")))]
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
    let handed = writeln!(stream, "{payload}").and_then(|()| stream.flush());
    match &handed {
        Ok(()) => log::info!(
            "handed {} to the running instance on port {port}; exiting",
            without_query(payload)
        ),
        Err(error) => log::warn!(
            "cannot hand {} to the running instance on port {port}: {error}",
            without_query(payload)
        ),
    }
    handed.is_ok()
}

/// Binds a loopback listener, writes `data_dir/instance.port`, and dispatches
/// incoming deep-link lines to `auth::open_deep_link`.
pub fn start_listener(data_dir: &Path, core: Arc<AppCore>) -> io::Result<()> {
    let runtime = core.runtime.clone();
    start_listener_with(data_dir, &runtime, move |line| {
        log::info!("the running instance received {}", without_query(&line));
        if line == SHOW_COMMAND {
            core.desktop.show_main_window();
        } else {
            auth::open_deep_link(&core, &line);
        }
    })
    .map(|_port| ())
}

/// Hands links the system opened in this app to `auth::open_deep_link`. macOS
/// delivers `exilence-ce-ng://` links through the application's open-URLs
/// event, never in the program arguments (D20).
pub fn open_from_system(core: &Arc<AppCore>, urls: Vec<String>) {
    for url in urls {
        log::info!("the system opened {} in this app", without_query(&url));
        auth::open_deep_link(core, &url);
    }
}

/// The link up to its query or fragment: the query holds the authorization code.
fn without_query(link: &str) -> &str {
    link.find(['?', '#']).map_or(link, |end| &link[..end])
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

    #[test]
    fn d20_a_received_link_logs_without_its_query() {
        assert_eq!(
            without_query("exilence-ce-ng://auth/callback?code=secret&state=ng-1"),
            "exilence-ce-ng://auth/callback"
        );
        assert_eq!(
            without_query("exilence-ce-ng://auth/callback#code=secret"),
            "exilence-ce-ng://auth/callback"
        );
        assert_eq!(
            without_query("exilence-ce-ng://auth"),
            "exilence-ce-ng://auth"
        );
    }

    #[tokio::test]
    async fn tcp_handoff_forwards_deep_link_to_listener() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        start_listener_with(
            dir.path(),
            &tokio::runtime::Handle::current(),
            move |line| {
                let _ = tx.send(line);
            },
        )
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

    #[cfg(target_os = "linux")]
    #[test]
    fn f1_appimage_desktop_handler_opens_deep_links() {
        let dir = tempfile::tempdir().unwrap();
        let exe = Path::new("/tmp/exilence-gpui");
        let apps_dir = write_linux_desktop_handler(dir.path(), exe).unwrap();
        assert_eq!(apps_dir, dir.path().join("applications"));

        let desktop = fs::read_to_string(apps_dir.join("exilence-ce-ng-handler.desktop")).unwrap();
        assert!(
            desktop
                .lines()
                .any(|l| l == "Exec=\"/tmp/exilence-gpui\" %u")
        );
        assert!(
            desktop
                .lines()
                .any(|l| l == "MimeType=x-scheme-handler/exilence-ce-ng;")
        );
    }

    /// The desktop entry of the `.deb`, the `.rpm` and the AUR packages
    /// opens login links (F1) with the binary they install.
    #[test]
    fn f1_package_desktop_entry_opens_deep_links() {
        let entry = include_str!("../../packaging/linux/exilence-ce-ng.desktop");
        for line in [
            "Exec=exilence-ce-ng %u",
            "Icon=exilence-ce-ng",
            &format!("MimeType=x-scheme-handler/{};", auth::DEEP_LINK_SCHEME),
        ] {
            assert!(entry.lines().any(|l| l == line), "{line} missing:\n{entry}");
        }
    }
}
