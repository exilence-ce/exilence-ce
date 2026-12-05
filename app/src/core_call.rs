//! A view calling the core: a user action runs a public core function on
//! the core's runtime (client-architecture.md) and its answer comes back to
//! the view on the UI thread. Three ways in:
//!
//! - [`CoreCall`]: a call the user waits for. The view keeps one handle per
//!   thing it waits on; the handle holds busy, the error to show and which
//!   call is current. A newer call makes the view ignore an older call's
//!   answer; the older call still runs to its end, as core functions write
//!   to the database and the backend.
//! - [`run`]: the view gets the whole result.
//! - [`fire`]: nothing comes back; a failure is logged. Toasts are the
//!   core's (F18).
//!
//! A core task that ends without an answer (it panicked, or the runtime shut
//! down) answers [`IpcError::Internal`], so a busy handle never stays busy.

use std::fmt::Display;
use std::sync::Arc;

use exilence_core::AppCore;
use gpui_kit::{AsyncApp, Context, WeakEntity};
use ipc::{IpcError, Message};

/// A call the user waits for: busy until its answer, then the error to show,
/// if any.
#[derive(Default)]
pub struct CoreCall {
    busy: bool,
    error: Option<Message>,
    /// Counts the starts; an answer to an earlier one is stale.
    current: u64,
}

impl CoreCall {
    pub fn is_busy(&self) -> bool {
        self.busy
    }

    /// The last failure: the core's, or one set with [`CoreCall::fail`].
    pub fn error(&self) -> Option<&Message> {
        self.error.as_ref()
    }

    /// Shows `error` without calling the core, e.g. a form's own validation.
    pub fn fail(&mut self, error: impl Into<Message>) {
        self.error = Some(error.into());
    }

    pub fn clear_error(&mut self) {
        self.error = None;
    }

    /// Runs `call` on the core's runtime and is busy until it answers: `Ok`
    /// goes to `on_ok`, an error to [`CoreCall::error`]. `this` finds this
    /// handle in the view.
    pub fn start<V, T, F>(
        &mut self,
        cx: &mut Context<V>,
        core: &Arc<AppCore>,
        this: fn(&mut V) -> &mut CoreCall,
        call: impl FnOnce(Arc<AppCore>) -> F,
        on_ok: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
    ) where
        V: 'static,
        T: Send + 'static,
        F: Future<Output = Result<T, IpcError>> + Send + 'static,
    {
        self.busy = true;
        self.error = None;
        self.current += 1;
        let current = self.current;
        run(cx, core, call, move |view, result, cx| {
            let handle = this(view);
            if handle.current != current {
                return;
            }
            handle.busy = false;
            match result {
                Ok(value) => on_ok(view, value, cx),
                Err(error) => handle.error = Some(error.message()),
            }
            cx.notify();
        });
    }
}

/// Runs `call` on the core's runtime and hands its result to `on_done`;
/// nothing happens when the view is gone by then.
pub fn run<V, T, F>(
    cx: &mut Context<V>,
    core: &Arc<AppCore>,
    call: impl FnOnce(Arc<AppCore>) -> F,
    on_done: impl FnOnce(&mut V, Result<T, IpcError>, &mut Context<V>) + 'static,
) where
    V: 'static,
    T: Send + 'static,
    F: Future<Output = Result<T, IpcError>> + Send + 'static,
{
    let task = core.spawn(call(Arc::clone(core)));
    cx.spawn(async move |view: WeakEntity<V>, cx: &mut AsyncApp| {
        let result = task.await.unwrap_or_else(|error| {
            Err(exilence_core::internal(format_args!(
                "a core task ended without an answer: {error}"
            )))
        });
        let _ = view.update(cx, |view, cx| on_done(view, result, cx));
    })
    .detach();
}

/// Runs `call` on the core's runtime; a failure is logged as `what` failing.
pub fn fire<F>(core: &Arc<AppCore>, what: &'static str, call: impl FnOnce(Arc<AppCore>) -> F)
where
    F: Future + Send + 'static,
    F::Output: Outcome,
{
    let future = call(Arc::clone(core));
    core.spawn(async move {
        if let Some(error) = future.await.failure() {
            log::warn!("{what} failed: {error}");
        }
    });
}

/// What [`fire`] logs of an answer.
pub trait Outcome {
    fn failure(self) -> Option<String>;
}

impl Outcome for () {
    fn failure(self) -> Option<String> {
        None
    }
}

impl<T, E: Display> Outcome for Result<T, E> {
    fn failure(self) -> Option<String> {
        self.err().map(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use exilence_core::{Environment, clock, db, scheduler};
    use gpui::{AppContext as _, Entity, TestAppContext};
    use ipc::MessageKey;
    use tokio::sync::{mpsc, oneshot};

    use super::*;
    use crate::desktop::GpuiDesktop;

    /// A core on a temporary directory that reaches no server, and the
    /// runtime it runs on.
    struct TestCore {
        core: Arc<AppCore>,
        _runtime: tokio::runtime::Runtime,
        _dir: tempfile::TempDir,
    }

    fn test_core() -> TestCore {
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
            _runtime: runtime,
            _dir: dir,
        }
    }

    #[derive(Default)]
    struct View {
        call: CoreCall,
        answers: Vec<u32>,
        results: Vec<Result<u32, IpcError>>,
    }

    fn view(cx: &mut TestAppContext) -> Entity<View> {
        cx.executor().allow_parking();
        cx.new(|_| View::default())
    }

    /// Runs the UI thread until `done` holds; the core answers on its own
    /// threads.
    fn until(cx: &mut TestAppContext, view: &Entity<View>, done: impl Fn(&View) -> bool) {
        for _ in 0..500 {
            cx.run_until_parked();
            if view.read_with(cx, |view, _| done(view)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("the core never answered");
    }

    fn start(
        cx: &mut TestAppContext,
        view: &Entity<View>,
        core: &Arc<AppCore>,
        answer: impl Future<Output = Result<u32, IpcError>> + Send + 'static,
    ) {
        view.update(cx, |view, cx| {
            view.call.start(
                cx,
                core,
                |view| &mut view.call,
                |_| answer,
                |view, n, _| {
                    view.answers.push(n);
                },
            );
        });
    }

    #[gpui::test]
    fn a_tracked_call_is_busy_until_its_answer(cx: &mut TestAppContext) {
        let test = test_core();
        let view = view(cx);
        let (tx, rx) = oneshot::channel();
        start(cx, &view, &test.core, async move { Ok(rx.await.unwrap()) });
        cx.run_until_parked();
        assert!(view.read_with(cx, |view, _| view.call.is_busy()));

        tx.send(7).unwrap();
        until(cx, &view, |view| !view.call.is_busy());
        view.read_with(cx, |view, _| {
            assert_eq!(view.answers, [7]);
            assert!(view.call.error().is_none());
        });
    }

    #[gpui::test]
    fn a_failed_call_shows_the_core_error_and_a_new_start_clears_it(cx: &mut TestAppContext) {
        let test = test_core();
        let view = view(cx);
        start(cx, &view, &test.core, async { Err(IpcError::Busy) });
        until(cx, &view, |view| !view.call.is_busy());
        view.read_with(cx, |view, _| {
            assert_eq!(view.call.error(), Some(&MessageKey::ErrorBusy.into()));
            assert!(view.answers.is_empty());
        });

        start(cx, &view, &test.core, async { Ok(1) });
        assert!(view.read_with(cx, |view, _| view.call.error().is_none()));
        until(cx, &view, |view| !view.call.is_busy());
    }

    #[gpui::test]
    fn a_core_task_without_an_answer_fails_and_is_no_longer_busy(cx: &mut TestAppContext) {
        let test = test_core();
        let view = view(cx);
        start(cx, &view, &test.core, async {
            panic!("the core task fails")
        });
        until(cx, &view, |view| !view.call.is_busy());
        view.read_with(cx, |view, _| {
            let error = view.call.error().expect("an error to show");
            assert_eq!(error.key, MessageKey::ErrorInternal);
        });
    }

    #[gpui::test]
    fn a_newer_call_makes_the_older_answer_stale(cx: &mut TestAppContext) {
        let test = test_core();
        let view = view(cx);
        let (older_tx, older_rx) = oneshot::channel();
        let (older_done_tx, older_done_rx) = oneshot::channel();
        start(cx, &view, &test.core, async move {
            let n = older_rx.await.unwrap();
            older_done_tx.send(()).unwrap();
            Ok(n)
        });
        start(cx, &view, &test.core, async { Ok(2) });
        until(cx, &view, |view| !view.call.is_busy());

        // The older call still runs to its end; its answer is ignored.
        older_tx.send(1).unwrap();
        test._runtime.block_on(older_done_rx).unwrap();
        for _ in 0..20 {
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(2));
        }
        view.read_with(cx, |view, _| {
            assert_eq!(view.answers, [2]);
            assert!(!view.call.is_busy());
        });
    }

    #[gpui::test]
    fn fail_shows_a_form_error_without_calling_the_core(cx: &mut TestAppContext) {
        let view = view(cx);
        view.update(cx, |view, _| {
            view.call.fail(MessageKey::ErrorProfileNameRequired)
        });
        view.read_with(cx, |view, _| {
            assert!(!view.call.is_busy());
            assert_eq!(
                view.call.error(),
                Some(&MessageKey::ErrorProfileNameRequired.into())
            );
        });
    }

    #[gpui::test]
    fn run_hands_over_the_whole_result(cx: &mut TestAppContext) {
        let test = test_core();
        let view = view(cx);
        view.update(cx, |_, cx| {
            run(
                cx,
                &test.core,
                |_| async { Err(IpcError::Offline) },
                |view: &mut View, result, _| {
                    view.results.push(result);
                },
            );
        });
        until(cx, &view, |view| !view.results.is_empty());
        view.read_with(cx, |view, _| {
            assert_eq!(view.results, [Err(IpcError::Offline)])
        });
    }

    #[test]
    fn fire_runs_the_call_and_logs_only_a_failure() {
        let test = test_core();
        let (tx, rx) = std::sync::mpsc::channel();
        fire(&test.core, "a test call", move |_| async move {
            tx.send(()).unwrap();
            Err::<(), _>(IpcError::Offline)
        });
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            Err::<(), _>(IpcError::Offline).failure().as_deref(),
            Some("offline")
        );
        assert_eq!(Ok::<_, IpcError>(3).failure(), None);
        assert_eq!(().failure(), None);
    }
}
