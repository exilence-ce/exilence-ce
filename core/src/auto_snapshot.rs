//! Auto-snapshot (F4, client-background-work.md, auto-snapshot): the due
//! time is the scheduler's [`Deadline::AutoSnapshot`], memory only.
//!
//! | Event | Due time |
//! |---|---|
//! | Session ready after launch or sign-in, auto on | now |
//! | Group reconnect succeeded, auto on | now |
//! | Snapshot finished, failed or cancelled, auto on | now + interval |
//! | Auto turned on, interval changed while on | now + interval |
//! | Auto turned off, sign-out | cleared |
//!
//! When it comes and a Snapshot cannot start, it retries every
//! [`RETRY_MS`]; the backend is never asked (D26).

use std::sync::Arc;

use ipc::slices::Settings;

use crate::AppCore;
use crate::scheduler::Deadline;
use crate::{session_start, snapshot};

/// The wait before trying again when a due Snapshot cannot start (F4).
pub const RETRY_MS: i64 = 10_000;

fn auto(core: &AppCore) -> Option<i64> {
    core.store.read(|s: &Settings| {
        s.auto_snapshot
            .then_some(i64::from(s.auto_snapshot_minutes) * 60_000)
    })
}

/// With auto on and signed in, sets the due time `delay(interval)` ms from
/// now.
fn schedule(core: &AppCore, delay: impl FnOnce(i64) -> i64) {
    if let Some(interval) = auto(core)
        && session_start::signed_in(core)
    {
        core.scheduler
            .set_in(Deadline::AutoSnapshot, delay(interval));
    }
}

/// The session is ready after a launch or sign-in: due now.
pub fn session_ready(core: &AppCore) {
    schedule(core, |_| 0);
}

/// The Group stream reconnected: due now.
pub fn group_reconnected(core: &AppCore) {
    schedule(core, |_| 0);
}

/// A Snapshot, manual or auto, finished, failed or was cancelled: due one
/// interval from now.
pub fn snapshot_ended(core: &AppCore) {
    schedule(core, |interval| interval);
}

/// The settings changed from `old`: auto off clears the due time; auto
/// turned on or its interval changed sets it one interval from now.
pub fn settings_changed(core: &AppCore, old: &Settings) {
    let new = core.store.read(Settings::clone);
    if !new.auto_snapshot {
        clear(core);
    } else if !old.auto_snapshot || old.auto_snapshot_minutes != new.auto_snapshot_minutes {
        schedule(core, |interval| interval);
    }
}

/// Sign-out: no due time.
pub fn clear(core: &AppCore) {
    core.scheduler.clear(Deadline::AutoSnapshot);
}

/// The due time came: starts a Snapshot as `take_snapshot` does; when it
/// cannot start (start conditions, slot), due again in [`RETRY_MS`]. Once
/// started, its end sets the next due time.
pub fn fire(core: &Arc<AppCore>) {
    core.spawn({
        let core = Arc::clone(core);
        async move {
            if let Err(error) = snapshot::start(&core).await {
                log::debug!("auto-snapshot cannot start ({error}); retrying in 10 s");
                if auto(&core).is_some() && session_start::signed_in(&core) {
                    core.scheduler.set_in(Deadline::AutoSnapshot, RETRY_MS);
                }
            }
        }
    });
}
