//! Tauri event bridge over `exilence_core::state`.

use std::sync::Arc;

use exilence_core::AppCore;
pub use exilence_core::state::{NOTIFICATIONS_KEPT, Pushing, Store, notify, push, toast};
use tauri::{AppHandle, Emitter, EventId, Listener, Manager, Runtime};

/// Emits every `exilence-core` event synchronously to the Tauri webviews under
/// the store's `events` serialization lock.
pub fn attach<R: Runtime>(app: &AppHandle<R>, core: &AppCore) {
    let app = app.clone();
    core.store.set_on_event(move |event| {
        let payload = match serde_json::to_string(event) {
            Ok(payload) => payload,
            Err(error) => {
                log::error!("cannot serialize event {}: {error}", event.name());
                return;
            }
        };
        if let Err(error) = app.emit_str(event.name(), payload) {
            log::error!("cannot emit event {}: {error}", event.name());
        }
    });
}

/// Registers a Rust-side `handler` for event `name` on `target` (the app or
/// a window), never while an event goes out. The handler must not emit.
pub fn listen<R: Runtime, L: Listener<R> + Manager<R>>(
    target: &L,
    name: &str,
    handler: impl Fn(tauri::Event) + Send + 'static,
) -> EventId {
    let core = target.state::<Arc<AppCore>>();
    core.store.with_events_lock(|| target.listen(name, handler))
}
