//! What the app's unit tests share: a core that reaches no server, and an
//! `AppState` around it.

use std::sync::Arc;

use exilence_core::{AppCore, Environment, clock, db, scheduler};
use gpui::{AppContext as _, Entity, TestAppContext};
use tokio::sync::mpsc;

use crate::desktop::GpuiDesktop;
use crate::state::{AppState, UiSlices};
use crate::updater::Updater;

/// A core on a temporary directory that reaches no server, and the runtime
/// it runs on.
pub struct TestCore {
    pub core: Arc<AppCore>,
    pub runtime: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

pub fn test_core() -> TestCore {
    let dir = tempfile::tempdir().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (host_tx, _) = mpsc::unbounded_channel();
    let core = runtime.block_on(async {
        let pool = db::open(dir.path()).await.unwrap();
        let nowhere = "http://127.0.0.1:9".to_owned();
        let environment = Environment {
            backend_url: nowhere.clone(),
            ggg_url: nowhere.clone(),
            ninja_url: nowhere.clone(),
            github_raw_url: nowhere,
            clock: Arc::new(clock::SystemClock),
            jitter: Arc::new(scheduler::OsJitter),
            desktop: Arc::new(GpuiDesktop::new(host_tx)),
            legacy_folders: Vec::new(),
        };
        let logs = dir.path().join("logs");
        AppCore::open(pool, environment, dir.path().to_path_buf(), logs, true)
            .await
            .unwrap()
    });
    TestCore {
        core,
        runtime,
        _dir: dir,
    }
}

/// An `AppState` around `core` with default slices; a test sets the slices
/// it needs. Unlike `state::start` it applies no theme, which is
/// process-wide.
pub fn app_state(cx: &mut TestAppContext, core: &Arc<AppCore>) -> Entity<AppState> {
    let (host_tx, _) = mpsc::unbounded_channel();
    cx.new(|_| {
        AppState::new(
            Arc::clone(core),
            Arc::new(Updater::default()),
            host_tx,
            UiSlices::default(),
        )
    })
}
