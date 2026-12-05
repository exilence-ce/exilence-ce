//! Reactive bridge between `exilence_core::Store` and GPUI `AppState`.

use std::collections::VecDeque;
use std::sync::Arc;

use exilence_core::state::Store;
use exilence_core::{AppCore, auto_snapshot, charts, diagnostics, settings, state};
use gpui_kit::{App, AppContext as _, AsyncApp, Entity};
use ipc::command::SettingsPatch;
use ipc::currency::{self, NumberFormat};
use ipc::slices::{NotificationKind, Notifications, Platform, Settings, Toast};
use ipc::{Event, Locale, MessageKey, SliceName, Slices};
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;

use crate::desktop::HostCommand;
use crate::theme::{self, Appearance};
use crate::updater::Updater;

/// The primary page: Net worth or Settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Route {
    #[default]
    NetWorth,
    Settings,
}

impl Route {
    /// Sidebar navigation order.
    pub const ALL: [Self; 2] = [Self::NetWorth, Self::Settings];

    /// The navigation label in the locale resources.
    pub const fn message_key(self) -> MessageKey {
        match self {
            Self::NetWorth => MessageKey::NavNetWorth,
            Self::Settings => MessageKey::NavSettings,
        }
    }
}

/// Snapshot of all core slices plus queued toasts for GPUI rendering.
#[derive(Clone, Debug, Default)]
pub struct UiSlices {
    pub slices: Slices,
    pub pending_toasts: VecDeque<Toast>,
}

impl UiSlices {
    /// Builds initial state from `AppCore::store.get(&SliceName::ALL)`.
    pub fn from_events(events: Vec<Event>) -> Self {
        let mut state = Self::default();
        for event in events {
            state.apply(event);
        }
        state
    }

    /// Applies one `ipc::Event` emitted by the core.
    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Session(v) => self.slices.session = v,
            Event::Status(v) => self.slices.status = v,
            Event::RateLimit(v) => self.slices.rate_limit = v,
            Event::Profiles(v) => self.slices.profiles = v,
            Event::Prices(v) => self.slices.prices = v,
            Event::NetWorth(v) => self.slices.net_worth = v,
            Event::Items(v) => self.slices.items = v,
            Event::Charts(v) => self.slices.charts = v,
            Event::Group(v) => self.slices.group = v,
            Event::Notifications(v) => self.slices.notifications = v,
            Event::Settings(v) => self.slices.settings = v,
            Event::Update(v) => self.slices.update = v,
            Event::LegacyImport(v) => self.slices.legacy_import = v,
            Event::Toast(toast) => self.pending_toasts.push_back(toast),
        }
    }
}

/// Shared GPUI entity holding `Arc<AppCore>` and mirrored UI slices.
pub struct AppState {
    pub core: Arc<AppCore>,
    pub updater: Arc<Updater>,
    pub host_tx: mpsc::UnboundedSender<HostCommand>,
    pub ui: UiSlices,
    /// Shared with views that resolve text outside a render, such as the
    /// sparkline tooltips.
    pub locale: Arc<Locale>,
    pub route: Route,
    pub selected_platform: Platform,
}

impl AppState {
    /// Creates `AppState` holding `ui`, the slices read by [`start`].
    fn new(
        core: Arc<AppCore>,
        updater: Arc<Updater>,
        host_tx: mpsc::UnboundedSender<HostCommand>,
        ui: UiSlices,
    ) -> Self {
        let selected_platform = ui.slices.settings.platform;
        Self {
            core,
            updater,
            host_tx,
            ui,
            locale: Arc::new(Locale::english()),
            route: Route::NetWorth,
            selected_platform,
        }
    }

    /// Formats `chaos` in the currently selected currency.
    pub fn format_currency(&self, chaos: f64, change: bool) -> String {
        let chosen = self.ui.slices.settings.currency;
        let value = if change {
            currency::format_change(chaos, chosen, &self.ui.slices.prices, NumberFormat::ENGLISH)
        } else {
            currency::format_value(chaos, chosen, &self.ui.slices.prices, NumberFormat::ENGLISH)
        };
        let suffix = self.locale.key(currency::short(chosen));
        format!("{value} {suffix}")
    }

    /// Persists `patch`, updates `Settings` slice, and notifies auto-snapshot.
    pub fn update_settings(&self, patch: SettingsPatch) {
        let core = Arc::clone(&self.core);
        self.core.spawn(async move {
            let entries = match settings::save(&core.pool, &patch).await {
                Ok(entries) => entries,
                Err(error) => {
                    log::warn!("updating settings failed: {error}");
                    return;
                }
            };
            let old = core.store.read(Settings::clone);
            let mut merged = Ok(());
            core.store
                .update::<Settings>(|s| merged = settings::merge(s, entries));
            if let Err(error) = merged {
                log::warn!("merging settings failed: {error}");
                return;
            }
            auto_snapshot::settings_changed(&core, &old);
            if let Some(on) = patch.debug_mode {
                diagnostics::set_debug_mode(&core, on);
            }
            if patch.chart_time_span.is_some() {
                charts::push(&core).await;
            }
        });
    }

    /// Marks all notifications as read.
    pub fn mark_notifications_read(&self) {
        self.core.store.update::<Notifications>(|n| n.unread = 0);
    }

    /// Installs a downloaded update and restarts into it.
    pub fn install_update(&self) {
        let core = Arc::clone(&self.core);
        let updater = Arc::clone(&self.updater);
        let host_tx = self.host_tx.clone();
        self.core.spawn(async move {
            if let Err(error) = updater.install(&core, &host_tx).await {
                log::error!("installing update failed: {error}");
                state::push(
                    &core,
                    NotificationKind::Error,
                    MessageKey::TitleBarUpdateReady.into(),
                    None,
                );
            }
        });
    }
}

/// Every slice as it is now, and a subscription to every event after it: no
/// event goes out between the read and the subscribe.
fn read_and_subscribe(store: &Store) -> (UiSlices, broadcast::Receiver<Event>) {
    store.with_events_lock(|| {
        (
            UiSlices::from_events(store.get(SliceName::ALL)),
            store.subscribe(),
        )
    })
}

/// Creates the `AppState` entity from the core's slices and spawns the
/// `core.subscribe()` -> GPUI entity update bridge.
pub fn start(
    core: Arc<AppCore>,
    updater: Arc<Updater>,
    host_tx: mpsc::UnboundedSender<HostCommand>,
    cx: &mut App,
) -> Entity<AppState> {
    let (ui, mut rx) = read_and_subscribe(&core.store);
    theme::apply_ui_scale(ui.slices.settings.ui_scale, cx);
    theme::apply(Appearance::of(&ui.slices.settings), cx);
    let app_state = cx.new(|_| AppState::new(Arc::clone(&core), updater, host_tx, ui));
    let (tx, mut gpui_rx) = mpsc::unbounded_channel::<Vec<Event>>();
    core.spawn({
        let core = Arc::clone(&core);
        async move {
            loop {
                match rx.recv().await {
                    Ok(event) => {
                        if tx.send(vec![event]).is_err() {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(_)) => {
                        let snapshot = core.store.get(SliceName::ALL);
                        if tx.send(snapshot).is_err() {
                            break;
                        }
                    }
                    Err(RecvError::Closed) => break,
                }
            }
        }
    });

    cx.spawn({
        let app_state = app_state.clone();
        async move |cx: &mut AsyncApp| {
            while let Some(events) = gpui_rx.recv().await {
                cx.update(|cx| {
                    let (ui_scale, appearance) = app_state.update(cx, |state, cx| {
                        let before = Appearance::of(&state.ui.slices.settings);
                        for event in events {
                            state.ui.apply(event);
                        }
                        cx.notify();
                        let settings = &state.ui.slices.settings;
                        let after = Appearance::of(settings);
                        (settings.ui_scale, (after != before).then_some(after))
                    });
                    theme::apply_ui_scale(ui_scale, cx);
                    if let Some(appearance) = appearance {
                        theme::apply(appearance, cx);
                    }
                });
            }
        }
    })
    .detach();
    app_state
}

#[cfg(test)]
mod tests {
    use ipc::MessageKey;
    use ipc::slices::{LoginState, NotificationKind, Session};

    use super::*;

    #[test]
    fn apply_updates_slices_and_queues_toasts() {
        let mut ui = UiSlices::default();
        ui.apply(Event::Session(Session {
            login: LoginState::SignedIn,
            account_name: Some("Exile#1234".to_owned()),
            ..Session::default()
        }));
        ui.apply(Event::Toast(Toast {
            kind: NotificationKind::Success,
            message: MessageKey::NotificationSignedOut.into(),
            description: None,
        }));

        assert_eq!(ui.slices.session.login, LoginState::SignedIn);
        assert_eq!(
            ui.slices.session.account_name.as_deref(),
            Some("Exile#1234")
        );
        assert_eq!(ui.pending_toasts.len(), 1);
    }

    #[test]
    fn a_slice_pushed_after_the_initial_read_reaches_the_app_state() {
        let store = Store::default();
        let (mut ui, mut rx) = read_and_subscribe(&store);
        assert_eq!(ui.slices.session.login, LoginState::default());

        store.update::<Session>(|s| s.login = LoginState::SignedIn);
        ui.apply(rx.try_recv().unwrap());

        assert_eq!(ui.slices.session.login, LoginState::SignedIn);
    }
}
