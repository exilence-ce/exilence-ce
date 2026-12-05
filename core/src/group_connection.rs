//! The Group connection (client-background-work.md, in a Group; D22, D25).
//! The Group stream is dead after [`SILENCE_MS`] without any event, the
//! heartbeat included, on a stream error, or when it ends without
//! `Superseded`. The client is then offline (`session.offline`: "Not
//! connected to server" in the toolbar, F18) and reconnects with the
//! [backoff](crate::scheduler::backoff_ms). Each attempt: the token check
//! (D6), `StartSession`, its answer applied, the pending Snapshot removals
//! sent again (D5), `OpenGroupStream` with the newest Snapshot held per
//! member as cursors, keeping the player selection (F13), the Group upload
//! queue drained (D27); then the client is online and auto-snapshot is due
//! at once (F4). GGG data and prices are not reloaded.
//!
//! Without `group_name`, or with `NOT_IN_GROUP` on the stream open, the
//! grace ran out (D22): the client has left the Group, notes it and goes on
//! solo. `Superseded`, as an event or a status, leaves the client offline
//! until restarted with its Group closed and the upload queue cleared;
//! `SESSION_EXPIRED` sends the user to login.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use ipc::slices::{NotificationKind, Session};
use ipc::{IpcError, MessageKey};
use wire::v1::ErrorReason;

use crate::AppCore;
use crate::auth::{self, TokenCheck};
use crate::scheduler::Deadline;
use crate::state;
use crate::{auto_snapshot, group, group_upload_queue, internal, session_start, snapshot_removal};

/// How long the Group stream may stay silent before it counts as dead: two
/// 30 s heartbeats and some (ADR 0004).
pub const SILENCE_MS: i64 = 75_000;

/// The Group connection's state, managed by the core; memory only.
#[derive(Default)]
pub struct GroupConnection {
    /// The stream was lost and the reconnect loop runs.
    lost: AtomicBool,
    /// Failed reconnect attempts since the loss: n of the backoff.
    failed: AtomicU32,
}

/// Whether the reconnect loop runs: the account is in a Group without its
/// stream.
pub fn reconnecting(core: &AppCore) -> bool {
    core.group_connection.lost.load(Ordering::SeqCst)
}

fn set_offline(core: &AppCore, offline: bool) {
    if core.store.read(|s: &Session| s.offline) == offline {
        return;
    }
    core.store.update::<Session>(|s| s.offline = offline);
}

/// A Group stream opened: online, and the silence watch starts.
pub(crate) fn opened(core: &AppCore) {
    core.group_connection.lost.store(false, Ordering::SeqCst);
    core.group_connection.failed.store(0, Ordering::SeqCst);
    core.scheduler.clear(Deadline::GroupReconnect);
    heard(core);
    set_offline(core, false);
}

/// An event came on the Group stream: silent for [`SILENCE_MS`] from now
/// means dead.
pub(crate) fn heard(core: &AppCore) {
    core.scheduler
        .set_in(Deadline::GroupStreamSilence, SILENCE_MS);
}

/// No Group any more (left, grace out, superseded, signed out): nothing to
/// watch or reconnect, and not offline.
pub(crate) fn closed(core: &AppCore) {
    core.group_connection.lost.store(false, Ordering::SeqCst);
    core.group_connection.failed.store(0, Ordering::SeqCst);
    core.scheduler.clear(Deadline::GroupStreamSilence);
    core.scheduler.clear(Deadline::GroupReconnect);
    set_offline(core, false);
}

/// [`SILENCE_MS`] passed without an event: the stream is dead.
pub fn silent(core: &AppCore) {
    if group::detach(core) {
        lost(core, "75 s without an event");
    }
}

/// The Group stream is dead (`why`): offline, and the first reconnect
/// attempt after the backoff, unless the loop runs already.
pub(crate) fn lost(core: &AppCore, why: &str) {
    core.scheduler.clear(Deadline::GroupStreamSilence);
    if core.group_connection.lost.swap(true, Ordering::SeqCst) {
        return;
    }
    core.group_connection.failed.store(0, Ordering::SeqCst);
    let wait = core.scheduler.backoff(0);
    log::warn!("Group connection lost ({why}); reconnecting in {wait} ms");
    core.scheduler.set_in(Deadline::GroupReconnect, wait);
    set_offline(core, true);
}

/// One reconnect attempt; a failure schedules the next after the backoff.
pub async fn reconnect(core: &Arc<AppCore>) {
    if !reconnecting(core) || core.backend.check_superseded().is_err() {
        return;
    }
    if auth::check_token(core).await == TokenCheck::SentToLogin {
        return;
    }
    let response = match session_start::start_session(core).await {
        Ok(Some(response)) => response,
        // Signed out meanwhile.
        Ok(None) => return,
        Err(error) => return failed(core, error).await,
    };
    let in_group = response.group_name.is_some();
    if let Err(error) = session_start::apply(core, response).await {
        return failed(core, internal(error)).await;
    }
    snapshot_removal::send_pending(core).await;
    if !in_group {
        return grace_ran_out(core).await;
    }
    match group::open_stream(core).await {
        Ok(()) => {
            log::info!("reconnected to the Group");
            group_upload_queue::rejoined(core).await;
            auto_snapshot::group_reconnected(core);
        }
        Err(IpcError::Backend {
            reason: ErrorReason::NotInGroup,
        }) => grace_ran_out(core).await,
        Err(error) => failed(core, error).await,
    }
}

/// A failed reconnect attempt: login for an expired session, nothing once
/// superseded ([`superseded`] handled it) or no longer reconnecting, else
/// the next attempt after the backoff.
async fn failed(core: &Arc<AppCore>, error: IpcError) {
    match error {
        IpcError::SessionExpired => auth::send_to_login(core).await,
        IpcError::Superseded => {}
        error if reconnecting(core) => {
            let failed = core.group_connection.failed.fetch_add(1, Ordering::SeqCst) + 1;
            let wait = core.scheduler.backoff(failed);
            log::info!("Group reconnect failed ({error}); retrying in {wait} ms");
            core.scheduler.set_in(Deadline::GroupReconnect, wait);
        }
        error => log::info!("Group reconnect stopped ({error})"),
    }
}

/// The grace ran out while reconnecting (D22): the client has left the
/// Group, notes it, and goes on solo.
async fn grace_ran_out(core: &Arc<AppCore>) {
    if !reconnecting(core) {
        return;
    }
    log::info!("the Group's grace ran out: left the Group");
    group::close(core).await;
    state::notify(
        core,
        NotificationKind::Warning,
        MessageKey::ErrorNotInGroup.into(),
        None,
    );
}

/// Another Login of the account took over (D22, D25): a Group is closed
/// (the drawer follows `session.superseded`), its upload queue cleared, and
/// a client that was in one stays offline until restarted.
pub(crate) fn superseded(core: &Arc<AppCore>) {
    let in_group = group::in_group(core);
    group::close_now(core);
    if in_group {
        set_offline(core, true);
    }
}
