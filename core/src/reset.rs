//! Reset data (F17, `client-schema.sql`): cancels a running Snapshot, signs
//! out (best effort), leaves a marker and restarts; the next start deletes all
//! Exilence CE NG local data before the database opens, so no file is still
//! in use. Logs stay (F20); legacy folders are never touched.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ipc::IpcError;

use crate::legacy_import::folders::{AppDataEnv, Os, legacy_folders};
use crate::{AppCore, auth, internal, slot};

/// The marker in the app data directory: the next start deletes the data.
pub const PENDING_FILE: &str = ".reset-data";

/// What the marker asks the next start to do. An empty marker (older builds)
/// is the default: delete everything.
#[derive(Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct Marker {
    /// `None`: everything. Otherwise only these paths, left by the delete of
    /// an earlier start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    left: Option<Vec<PathBuf>>,
}

impl Marker {
    /// The marker in `data_dir`, if there is one.
    fn read(data_dir: &Path) -> io::Result<Option<Self>> {
        let bytes = match fs::read(data_dir.join(PENDING_FILE)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if bytes.is_empty() {
            return Ok(Some(Self::default()));
        }
        Ok(Some(serde_json::from_slice(&bytes).unwrap_or_else(
            |error| {
                log::warn!("unreadable Reset data marker, deleting everything: {error}");
                Self::default()
            },
        )))
    }

    /// Writes the marker to `data_dir` in one step: a marker cut short would
    /// ask for everything.
    fn write(&self, data_dir: &Path) -> io::Result<()> {
        let partial = data_dir.join(format!("{PENDING_FILE}.partial"));
        fs::write(&partial, serde_json::to_vec(self)?)?;
        fs::rename(&partial, data_dir.join(PENDING_FILE))
    }
}

/// `reset_data` up to the restart: takes the operation slot from a running
/// Snapshot, stops background work, has the backend sign this Login out (best
/// effort, D19), marks `data_dir` for deletion and closes the database.
pub async fn prepare(core: &Arc<AppCore>, data_dir: &Path) -> Result<(), IpcError> {
    let _held = slot::cancel_and_hold(core).await;
    log::info!("resetting data");
    auth::stop_background_work(core);
    if let Err(error) = auth::sign_out_at_backend(core).await {
        log::warn!("cannot sign out before resetting data: {error}");
    }
    Marker::default().write(data_dir).map_err(internal)?;
    core.pool.close().await;
    Ok(())
}

/// The OS directories the app's own directories sit in (the app reads them
/// with `dirs`). Several may be one directory.
#[derive(Debug, Default)]
pub struct BaseDirs {
    pub data: Option<PathBuf>,
    pub local_data: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub cache: Option<PathBuf>,
    /// macOS `~/Library/WebKit`, where WKWebView kept an earlier Tauri
    /// build's data.
    pub webkit: Option<PathBuf>,
}

/// Where the app keeps its data, and what in there stays.
#[derive(Clone, Debug)]
pub struct Locations {
    /// Every directory named after the app: data, local data, config and
    /// cache, where an earlier Tauri build also kept its webview data.
    pub roots: Vec<PathBuf>,
    /// Never deleted, nor anything inside: the log directory and the legacy
    /// folders.
    pub keep: Vec<PathBuf>,
}

impl Locations {
    /// The directories named `app_dir` in each of `bases`, keeping `log_dir`
    /// and the legacy folders.
    pub fn of_app(app_dir: &str, bases: BaseDirs, log_dir: PathBuf) -> Self {
        let BaseDirs {
            data,
            local_data,
            config,
            cache,
            webkit,
        } = bases;
        let mut roots: Vec<_> = [data, local_data, config, cache, webkit]
            .into_iter()
            .flatten()
            .map(|base| base.join(app_dir))
            .collect();
        roots.sort();
        roots.dedup();
        let mut keep = vec![log_dir];
        keep.extend(
            legacy_folders(Os::CURRENT, &AppDataEnv::from_process())
                .into_iter()
                .map(|f| f.path),
        );
        Self { roots, keep }
    }

    /// Deletes everything under the roots except what is kept. Goes on past
    /// a failure.
    fn delete(&self) -> Failures {
        let mut failures = Failures::default();
        for root in &self.roots {
            if self.kept(root) {
                continue;
            }
            self.clear(root, &mut failures);
        }
        failures
    }

    /// Deletes `left`, what the delete of an earlier start left, and nothing
    /// else: data written since then stays. Skips a path outside the roots
    /// or kept.
    fn delete_left(&self, left: &[PathBuf]) -> Failures {
        let mut failures = Failures::default();
        for path in left {
            if !self.roots.iter().any(|root| path.starts_with(root)) || self.kept(path) {
                log::warn!("Reset data does not delete {}", path.display());
                continue;
            }
            let file_type = match fs::symlink_metadata(path) {
                Ok(metadata) => Ok(metadata.file_type()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => Err(error),
            };
            if let Err(error) = remove(path, file_type) {
                failures.add_left(path, error);
            }
        }
        failures
    }

    /// Whether `path` is kept or inside a kept directory.
    fn kept(&self, path: &Path) -> bool {
        self.keep.iter().any(|k| path.starts_with(k))
    }

    fn clear(&self, dir: &Path, failures: &mut Failures) {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return,
            Err(error) => return failures.add(dir, error),
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    failures.add(dir, error);
                    continue;
                }
            };
            let path = entry.path();
            if self.kept(&path) {
                continue;
            }
            if self.keep.iter().any(|k| k.starts_with(&path)) {
                self.clear(&path, failures);
                continue;
            }
            if let Err(error) = remove(&path, entry.file_type()) {
                failures.add_left(&path, error);
            }
        }
    }
}

/// Removes `path`, a directory with all inside; a symlink is removed, never
/// followed.
fn remove(path: &Path, file_type: io::Result<fs::FileType>) -> io::Result<()> {
    if file_type?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// What a delete could not remove, each failure logged.
#[derive(Default)]
struct Failures {
    /// Entries still there, which a later start deletes. A directory that
    /// cannot be listed is not among them: what it holds may be newer.
    left: Vec<PathBuf>,
    /// The first failure, naming its path.
    first: Option<io::Error>,
}

impl Failures {
    /// `error` deleting `path`.
    fn add(&mut self, path: &Path, error: io::Error) {
        let error = cannot_delete(path, error);
        log::error!("{error}");
        self.first.get_or_insert(error);
    }

    /// `error` deleting `path`, which stays for a later start.
    fn add_left(&mut self, path: &Path, error: io::Error) {
        self.add(path, error);
        self.left.push(path.to_owned());
    }
}

/// `error` deleting `path`, naming it.
fn cannot_delete(path: &Path, error: io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        format!("cannot delete {}: {error}", path.display()),
    )
}

/// At start, before the database opens: if Reset data left its marker in
/// `data_dir`, deletes the data of `locations`. What cannot be deleted is
/// left to the next start, recorded in the marker; the marker goes once
/// nothing is left.
pub fn finish_pending(data_dir: &Path, locations: &Locations) -> io::Result<()> {
    let Some(pending) = Marker::read(data_dir)? else {
        return Ok(());
    };
    let marker = data_dir.join(PENDING_FILE);
    let mut locations = locations.clone();
    locations.keep.push(marker.clone());
    let mut failures = match &pending.left {
        None => {
            log::info!("deleting local data (Reset data)");
            locations.delete()
        }
        Some(left) => {
            log::info!("deleting what Reset data left");
            locations.delete_left(left)
        }
    };
    let first = failures.first.take().map_or(Ok(()), Err);
    if !failures.left.is_empty() {
        let retry = Marker {
            left: Some(failures.left),
        };
        match retry.write(data_dir) {
            Ok(()) => return first,
            // The marker as it is would delete newer data too: what is
            // left stays instead.
            Err(error) => log::error!("cannot record what Reset data left: {error}"),
        }
    }
    let removed = fs::remove_file(&marker).map_err(|error| cannot_delete(&marker, error));
    first.and(removed)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"x").unwrap();
    }

    /// Legacy folders under `app_data` as legacy finds them on Windows, each
    /// with a file in it.
    fn legacy(app_data: &Path) -> Vec<PathBuf> {
        let env = AppDataEnv {
            app_data: Some(OsString::from(app_data)),
            ..AppDataEnv::default()
        };
        let folders: Vec<_> = legacy_folders(Os::Windows, &env)
            .into_iter()
            .map(|f| f.path)
            .collect();
        for folder in &folders {
            touch(&folder.join("IndexedDB").join("000003.log"));
        }
        folders
    }

    #[test]
    fn f17_reset_data_deletes_every_app_directory_and_keeps_logs_and_legacy_folders() {
        let home = tempfile::tempdir().unwrap();
        let base = |name: &str| Some(home.path().join(name));
        let app = "com.exilence.exilence-ce-ng";
        let logs = home.path().join("data").join(app).join("logs");
        let left = [
            home.path().join("data").join(app).join("exilence-ce-ng.db"),
            home.path()
                .join("local")
                .join(app)
                .join("EBWebView")
                .join("Cookies"),
            home.path().join("config").join(app).join("settings.json"),
            home.path().join("cache").join(app).join("blob"),
            home.path()
                .join("webkit")
                .join(app)
                .join("WebsiteData")
                .join("x"),
        ];
        for file in &left {
            touch(file);
        }
        touch(&logs.join("exilence-ce-ng.log"));
        // The legacy apps' folders and another app's beside the app's own.
        let legacy = legacy(&home.path().join("config"));
        let neighbour = home.path().join("cache").join("other-app").join("blob");
        touch(&neighbour);
        let locations = Locations::of_app(
            app,
            BaseDirs {
                data: base("data"),
                local_data: base("local"),
                config: base("config"),
                cache: base("cache"),
                webkit: base("webkit"),
            },
            logs.clone(),
        );
        assert_eq!(locations.roots.len(), 5);

        assert!(locations.delete().first.is_none());

        for file in &left {
            assert!(!file.exists(), "{}", file.display());
        }
        assert!(logs.join("exilence-ce-ng.log").exists());
        for folder in &legacy {
            assert!(folder.join("IndexedDB").join("000003.log").exists());
        }
        assert!(neighbour.exists());
    }

    #[test]
    fn f17_reset_data_keeps_logs_and_legacy_folders_and_deletes_ng_data() {
        let app_data = tempfile::tempdir().unwrap();
        let ng = app_data.path().join("com.exilence.exilence-ce-ng");
        let cache = app_data
            .path()
            .join("cache")
            .join("com.exilence.exilence-ce-ng");
        let logs = ng.join("logs");
        let ng_files = [
            ng.join("exilence-ce-ng.db"),
            ng.join("exilence-ce-ng.db-wal"),
            ng.join("exilence-ce-ng.db-shm"),
            ng.join(".window-state.json"),
            ng.join("EBWebView").join("Default").join("Cookies"),
            cache.join("blob"),
        ];
        for file in &ng_files {
            touch(file);
        }
        touch(&logs.join("exilence-ce-ng.log"));
        let legacy = legacy(app_data.path());
        let mut keep = vec![logs.clone()];
        keep.extend(legacy.iter().cloned());
        let locations = Locations {
            roots: vec![ng.clone(), cache.clone()],
            keep,
        };

        assert!(locations.delete().first.is_none());

        for file in &ng_files {
            assert!(!file.exists(), "{}", file.display());
        }
        assert!(logs.join("exilence-ce-ng.log").exists());
        for folder in &legacy {
            assert!(folder.join("IndexedDB").join("000003.log").exists());
        }
        // Even a root holding the legacy folders leaves them alone.
        touch(&ng.join("exilence-ce-ng.db"));
        let parent = Locations {
            roots: vec![app_data.path().to_owned()],
            ..locations
        };
        assert!(parent.delete().first.is_none());
        assert!(!ng.join("exilence-ce-ng.db").exists());
        assert!(logs.join("exilence-ce-ng.log").exists());
        for folder in &legacy {
            assert!(folder.join("IndexedDB").join("000003.log").exists());
        }
    }

    #[test]
    fn f17_pending_reset_runs_once_at_start() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let locations = Locations {
            roots: vec![data.clone()],
            keep: vec![data.join("logs")],
        };
        touch(&data.join("exilence-ce-ng.db"));
        finish_pending(&data, &locations).unwrap();
        assert!(data.join("exilence-ce-ng.db").exists(), "no marker: kept");

        // Empty, as older builds write it: everything.
        fs::write(data.join(PENDING_FILE), b"").unwrap();
        touch(&data.join("logs").join("exilence-ce-ng.log"));
        finish_pending(&data, &locations).unwrap();
        assert!(!data.join("exilence-ce-ng.db").exists());
        assert!(!data.join(PENDING_FILE).exists());
        assert!(data.join("logs").join("exilence-ce-ng.log").exists());
    }

    /// Keeps `file` from being deleted until the returned guard drops.
    #[cfg(unix)]
    fn hold(file: &Path) -> impl Sized {
        use std::os::unix::fs::PermissionsExt;
        struct ReadOnly(PathBuf);
        impl Drop for ReadOnly {
            fn drop(&mut self) {
                fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let dir = file.parent().unwrap().to_owned();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
        ReadOnly(dir)
    }

    /// Keeps `file` from being deleted until the returned guard drops.
    #[cfg(windows)]
    fn hold(file: &Path) -> impl Sized {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(file)
            .unwrap()
    }

    #[test]
    fn f17_a_failed_delete_is_retried_at_the_next_start_without_newer_data() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let local = dir.path().join("local");
        let log = data.join("logs").join("exilence-ce-ng.log");
        let db = data.join("exilence-ce-ng.db");
        let window_state = data.join(".window-state.json");
        let cookies = local.join("EBWebView").join("Default").join("Cookies");
        for file in [&log, &db, &window_state, &cookies] {
            touch(file);
        }
        fs::write(data.join(PENDING_FILE), b"").unwrap();
        let locations = Locations {
            roots: vec![data.clone(), local.clone()],
            keep: vec![data.join("logs")],
        };

        let held = hold(&cookies);
        let error = finish_pending(&data, &locations).unwrap_err();
        drop(held);
        assert!(error.to_string().contains("EBWebView"), "{error}");
        assert!(!db.exists());
        assert!(!window_state.exists());
        // The restarted app's data.
        touch(&db);
        touch(&window_state);

        finish_pending(&data, &locations).unwrap();
        assert!(!local.join("EBWebView").exists());
        assert!(db.exists());
        assert!(window_state.exists());
        assert!(log.exists());
        assert!(!data.join(PENDING_FILE).exists());
    }
}
