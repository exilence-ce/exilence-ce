//! The core's state: every slice, each pushed whole to subscribers whenever
//! it changes (ADR 0005).
//!
//! Every event goes out through [`Store`], one at a time, serialized by
//! `events`. A push that computes its slice from other state (the database,
//! the Group, other slices) takes its slice's push lock before it reads that
//! state and holds it until the slice went out: its [`Pushing`].
//! Otherwise a push that read before a change could land after the push of
//! that change, and the slice would keep the older value.

use std::marker::PhantomData;
use std::sync::{Mutex, MutexGuard, OnceLock};

use ipc::slices::{Notification, NotificationKind, Notifications, Toast};
use ipc::{Event, Message, Slice, SliceName, Slices};
use tokio::sync::broadcast;

use crate::AppCore;

/// Capacity of the state broadcast channel.
const EVENT_CHANNEL_CAPACITY: usize = 256;

/// Synchronous hook invoked while `Store::events` is held.
type EventHook = Box<dyn Fn(&Event) + Send + Sync>;

/// The push lock of slice `S`, managed by the core once per slice that is
/// computed from other state: one push of `S` at a time, so a push never
/// overwrites a newer one.
pub struct Pushing<S>(tokio::sync::Mutex<()>, PhantomData<fn() -> S>);

impl<S> Default for Pushing<S> {
    fn default() -> Self {
        Self(tokio::sync::Mutex::default(), PhantomData)
    }
}

impl<S> Pushing<S> {
    /// Waits until no other push of `S` holds the lock.
    pub async fn lock(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.0.lock().await
    }
}

/// The state store, managed by [`AppCore`].
pub struct Store {
    slices: Mutex<Slices>,
    /// Held while an event goes out so updates arrive in causal order.
    events: Mutex<()>,
    tx: broadcast::Sender<Event>,
    on_event: OnceLock<EventHook>,
}

impl Default for Store {
    fn default() -> Self {
        Self::new(Slices::default())
    }
}

impl Store {
    /// A store holding `slices`.
    pub fn new(slices: Slices) -> Self {
        let (tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        Self {
            slices: Mutex::new(slices),
            events: Mutex::default(),
            tx,
            on_event: OnceLock::new(),
        }
    }

    /// Registers a synchronous event hook called under the `events` lock
    /// whenever a slice or toast event is emitted.
    pub fn set_on_event(&self, hook: impl Fn(&Event) + Send + Sync + 'static) {
        let _ = self.on_event.set(Box::new(hook));
    }

    /// Runs `f` while holding the event serialization lock, so that no event
    /// goes out while it runs.
    pub fn with_events_lock<T>(&self, f: impl FnOnce() -> T) -> T {
        let _events = self.events();
        f()
    }

    /// Subscribes to slice and toast events emitted after this call.
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }

    /// Reads slice `S` with `read`.
    pub fn read<S: Slice, T>(&self, read: impl FnOnce(&S) -> T) -> T {
        read(S::get(&self.lock()))
    }

    /// The current value of each named slice, in order.
    pub fn get(&self, names: &[SliceName]) -> Vec<Event> {
        let slices = self.lock();
        names.iter().map(|&name| slices.event(name)).collect()
    }

    /// Changes slice `S` with `change`, then broadcasts the whole new slice,
    /// serialised in place. Updates go out in the order they were made, so
    /// the last event of a slice holds its current value. The event goes out
    /// after the slice lock is released, so subscribers may read the store.
    pub fn update<S: Slice>(&self, change: impl FnOnce(&mut S)) {
        let _events = self.events();
        let event = {
            let mut slices = self.lock();
            let slice = S::get_mut(&mut slices);
            change(slice);
            slices.event(S::NAME)
        };
        if let Some(hook) = self.on_event.get() {
            hook(&event);
        }
        let _ = self.tx.send(event);
    }

    /// Broadcasts a transient toast without modifying a slice.
    pub fn send_toast(&self, toast: Toast) {
        let _events = self.events();
        let event = Event::Toast(toast);
        if let Some(hook) = self.on_event.get() {
            hook(&event);
        }
        let _ = self.tx.send(event);
    }

    fn lock(&self) -> MutexGuard<'_, Slices> {
        // A panicking change leaves a valid, if partly changed, slice; keep
        // serving it rather than failing every later command.
        self.slices.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn events(&self) -> MutexGuard<'_, ()> {
        self.events.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// How many notifications the list keeps (F18).
pub const NOTIFICATIONS_KEPT: usize = 10;

/// Adds a notification to the list, newest first, keeping the newest
/// [`NOTIFICATIONS_KEPT`] (F18). A failure is also shown as a toast; other
/// kinds are list-only.
pub fn notify(
    core: &AppCore,
    kind: NotificationKind,
    message: Message,
    description: Option<Message>,
) {
    let at = core.scheduler.now();
    let toast_too = (kind == NotificationKind::Error).then(|| Toast {
        kind,
        message: message.clone(),
        description: description.clone(),
    });
    // The list first: whoever reacts to the toast finds it already listed.
    core.store.update::<Notifications>(|n| {
        let id = n.newest.first().map_or(1, |newest| newest.id + 1);
        n.newest.insert(
            0,
            Notification {
                id,
                at,
                kind,
                message,
                description,
            },
        );
        n.newest.truncate(NOTIFICATIONS_KEPT);
        n.unread += 1;
    });
    if let Some(t) = toast_too {
        toast(core, t);
    }
}

/// [`notify`], alias preserved for existing callers.
pub fn push(
    core: &AppCore,
    kind: NotificationKind,
    message: Message,
    description: Option<Message>,
) {
    notify(core, kind, message, description);
}

/// Shows a transient toast (F18).
pub fn toast(core: &AppCore, toast: Toast) {
    core.store.send_toast(toast);
}

/// Clears the unread count (F18).
pub fn mark_notifications_read(core: &AppCore) {
    core.store.update::<Notifications>(|n| n.unread = 0);
}
