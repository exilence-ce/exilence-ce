//! Root GPUI window shell matching original Exilence CE layout:
//! black title strip, collapsible nav drawer, crimson gradient toolbar, and right drawers.

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{Local, TimeZone as _};
use exilence_core::{auth, diagnostics, github, links, onboarding, profiles, snapshot};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, TitleBar, h_flex,
    v_flex, window_corner_radii,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, AnyWindowHandle, AppContext as _, AsyncApp, Bounds, Context, Entity,
    FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ObjectFit,
    ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, Subscription, WeakEntity, Window, anchored, div, img, px, rgb, rgba,
};
use ipc::command::{IssueTemplate, SettingsPatch};
use ipc::links as allowed_links;
use ipc::slices::{LoginState, NotificationKind, Toast, UpdateState};
use ipc::{Locale, Message, MessageKey};

use crate::state::{AppState, Route};
use crate::theme::{self, ui_px};
use crate::views::dashboard::{DashboardView, currency_tooltip};
use crate::views::group::GroupView;
use crate::views::legacy_import::LegacyImportView;
use crate::views::login;
use crate::views::overlay;
use crate::views::profiles::ProfilesView;
use crate::views::settings::SettingsView;
use crate::views::snapshots::SnapshotsView;
use crate::views::tour::{self, TourStep};

/// The navigation drawer's width, open and closed, and the Group drawer's,
/// at 100 % UI scale.
const NAV_WIDTH_OPEN: f32 = 240.0;
const NAV_WIDTH_CLOSED: f32 = 57.0;
const GROUP_DRAWER_WIDTH: f32 = 460.0;
/// The narrowest toolbar, at 100 % UI scale, that fits every control with
/// **Take snapshot**'s label (F15). Narrower, the button shows its icon only,
/// and the Group drawer covers the page instead of pushing it aside.
const TOOLBAR_FULL_WIDTH: f32 = 700.0;

/// What's New or Credits (F19).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InfoModal {
    WhatsNew,
    Credits,
}

/// The markdown an info dialog shows, read from the client repository.
enum InfoText {
    Loading,
    Loaded(SharedString),
    Unavailable,
}

/// Top-level window view coordinating auth routing, chrome, drawers, and toasts.
pub struct ShellView {
    app_state: Entity<AppState>,
    dashboard: Entity<DashboardView>,
    profiles: Entity<ProfilesView>,
    group: Entity<GroupView>,
    snapshots: Entity<SnapshotsView>,
    settings: Entity<SettingsView>,
    legacy_import: Entity<LegacyImportView>,
    overlay_window: Option<AnyWindowHandle>,
    group_open: bool,
    group_progress: f32,
    group_anim_last: Option<Instant>,
    snapshots_open: bool,
    info: Option<(InfoModal, InfoText)>,
    /// The tour's step while it runs (F19).
    tour: Option<usize>,
    /// The tour ran this session, so it does not start again by itself.
    tour_ended: bool,
    tour_focus: FocusHandle,
    toasts: ToastStack,
    _subscription: Subscription,
}

struct ShellSnapshot {
    route: Route,
    nav_open: bool,
    account_name: String,
    profiles: Vec<(String, String)>,
    active_profile_id: Option<String>,
    active_profile_name: String,
    snapshot_running: bool,
    snapshot_saving: bool,
    snapshot_count: u32,
    operation_running: bool,
    progress_label: Option<String>,
    rate_limited: bool,
    offline: bool,
    debug_mode: bool,
    ready: bool,
    league_has_tabs: bool,
    group_name: Option<String>,
    unread_notifications: u32,
    notification_items: Vec<(NotificationKind, String, Option<String>, String)>,
    has_legacy_offer: bool,
    divine_rate: Option<f64>,
    mirror_rate: Option<f64>,
    divine_icon: Option<String>,
    mirror_icon: Option<String>,
}

impl ShellView {
    /// Creates `ShellView` around `app_state`.
    pub fn new(app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let dashboard = cx.new(|cx| DashboardView::new(app_state.clone(), window, cx));
        let profiles = cx.new(|cx| ProfilesView::new(app_state.clone(), window, cx));
        let group = cx.new(|cx| GroupView::new(app_state.clone(), window, cx));
        let snapshots = cx.new(|cx| SnapshotsView::new(app_state.clone(), cx));
        let settings = cx.new(|cx| SettingsView::new(app_state.clone(), window, cx));
        let legacy_import = cx.new(|cx| LegacyImportView::new(app_state.clone(), cx));
        let _subscription = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            dashboard,
            profiles,
            group,
            snapshots,
            settings,
            legacy_import,
            overlay_window: None,
            group_open: false,
            group_progress: 0.0,
            group_anim_last: None,
            snapshots_open: false,
            info: None,
            tour: None,
            tour_ended: false,
            tour_focus: cx.focus_handle(),
            toasts: ToastStack::default(),
            _subscription,
        }
    }

    /// Opens What's New or Credits and reads its markdown from the client
    /// repository (F19, D11).
    fn open_info(&mut self, modal: InfoModal, cx: &mut Context<Self>) {
        self.info = Some((modal, InfoText::Loading));
        cx.notify();
        let core = Arc::clone(&self.app_state.read(cx).core);
        let (tx, rx) = tokio::sync::oneshot::channel();
        core.spawn({
            let core = Arc::clone(&core);
            async move {
                let text = match modal {
                    InfoModal::WhatsNew => onboarding::changelog(&core).await,
                    InfoModal::Credits => onboarding::credits(&core).await,
                };
                let _ = tx.send(text);
            }
        });
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Ok(text) = rx.await else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                if let Some((open, shown)) = &mut view.info
                    && *open == modal
                {
                    *shown = match text {
                        Ok(text) => InfoText::Loaded(text.into()),
                        Err(error) => {
                            log::warn!("cannot read {modal:?}: {error:?}");
                            InfoText::Unavailable
                        }
                    };
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Starts the tour at its first step (F19).
    fn start_tour(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tour = Some(0);
        window.focus(&self.tour_focus, cx);
    }

    /// Shows step `ix` of the tour, if there is one.
    fn show_tour_step(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < TourStep::ALL.len() {
            self.tour = Some(ix);
            cx.notify();
        }
    }

    /// Ends the tour; after the first one, What's New opens (F19).
    fn end_tour(&mut self, cx: &mut Context<Self>) {
        self.tour = None;
        self.tour_ended = true;
        cx.notify();
        let core = Arc::clone(&self.app_state.read(cx).core);
        let (tx, rx) = tokio::sync::oneshot::channel();
        core.spawn({
            let core = Arc::clone(&core);
            async move {
                let _ = tx.send(onboarding::complete_tour(&core).await);
            }
        });
        cx.spawn(
            async move |this: WeakEntity<Self>, cx: &mut AsyncApp| match rx.await {
                Ok(Ok(true)) => {
                    let _ = this.update(cx, |view, cx| view.open_info(InfoModal::WhatsNew, cx));
                }
                Ok(Ok(false)) | Err(_) => {}
                Ok(Err(error)) => log::warn!("cannot complete the tour: {error:?}"),
            },
        )
        .detach();
    }

    /// Shows every toast queued since the last render, each for six seconds.
    fn push_pending_toasts(&mut self, cx: &mut Context<Self>) {
        if self.app_state.read(cx).ui.pending_toasts.is_empty() {
            return;
        }
        let ids = self.app_state.update(cx, |state, _| {
            self.toasts
                .show(state.ui.pending_toasts.drain(..), &state.locale)
        });
        for id in ids {
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                cx.background_executor().timer(Duration::from_secs(6)).await;
                let _ = this.update(cx, |view, cx| {
                    view.toasts.dismiss(id);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// The toasts on screen, stacked bottom-left, newest at the bottom.
    fn render_toasts(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let mut stack = v_flex()
            .absolute()
            .bottom_4()
            .left_4()
            .w(ui_px(340.))
            .gap_2();
        for toast in &self.toasts.shown {
            let (accent, icon) = match toast.kind {
                NotificationKind::Info => (theme::primary_light(), IconName::Info),
                NotificationKind::Success => (theme::positive(), IconName::CircleCheck),
                NotificationKind::Warning => (cx.theme().warning, IconName::TriangleAlert),
                NotificationKind::Error => (theme::negative(), IconName::CircleAlert),
            };
            let id = toast.id;
            stack = stack.child(
                h_flex()
                    .id(("toast", id))
                    .w_full()
                    .p_3()
                    .gap_3()
                    .items_start()
                    .rounded_sm()
                    .bg(theme::modal_bg())
                    .border_1()
                    .border_color(theme::border_subtle())
                    .border_l_4()
                    .border_color(accent)
                    .child(Icon::new(icon).size(ui_px(16.)).text_color(accent))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_xs().font_semibold().child(toast.title.clone()))
                            .when_some(toast.description.clone(), |col, text| {
                                col.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_secondary())
                                        .child(text),
                                )
                            }),
                    )
                    .child(
                        Button::new(("dismiss-toast", id))
                            .ghost()
                            .xsmall()
                            .icon(IconName::X)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toasts.dismiss(id);
                                cx.notify();
                            })),
                    ),
            );
        }
        stack
    }

    fn snapshot(&self, cx: &Context<Self>) -> ShellSnapshot {
        let state = self.app_state.read(cx);
        let slices = &state.ui.slices;
        let active_id = slices.profiles.active_profile_id.clone();
        let active_profile_name = active_id
            .as_deref()
            .and_then(|id| slices.profiles.profiles.iter().find(|p| p.id == id))
            .map(|p| p.name.clone())
            .unwrap_or_else(|| state.locale.key(MessageKey::ShellNoProfile));
        let profiles = slices
            .profiles
            .profiles
            .iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        let progress_label = slices
            .status
            .snapshot_progress
            .map(|p| {
                state.locale.text(
                    &Message::new(MessageKey::StatusSnapshotProgress)
                        .arg("tab", p.tab)
                        .arg("count", p.count),
                )
            })
            .or_else(|| slices.status.message.as_ref().map(|m| state.locale.text(m)));
        let notification_items = slices
            .notifications
            .newest
            .iter()
            .map(|n| {
                let at = Local
                    .timestamp_millis_opt(n.at)
                    .earliest()
                    .map_or_else(|| n.at.to_string(), |dt| dt.format("%H:%M:%S").to_string());
                (
                    n.kind,
                    state.locale.text(&n.message),
                    n.description.as_ref().map(|d| state.locale.text(d)),
                    at,
                )
            })
            .collect();

        ShellSnapshot {
            route: state.route,
            nav_open: slices.settings.nav_drawer_open,
            account_name: slices.session.account_name.clone().unwrap_or_default(),
            profiles,
            active_profile_id: active_id,
            active_profile_name,
            snapshot_running: slices.status.snapshot_running,
            snapshot_saving: slices.status.snapshot_saving,
            snapshot_count: slices.net_worth.snapshot_count,
            operation_running: slices.status.operation_running,
            progress_label,
            rate_limited: slices.rate_limit.cooldown_until.is_some(),
            offline: slices.session.offline,
            debug_mode: slices.status.debug_mode,
            ready: slices.session.ready,
            league_has_tabs: slices.session.league_has_tabs,
            group_name: slices.group.name.clone(),
            unread_notifications: slices.notifications.unread,
            notification_items,
            has_legacy_offer: slices.legacy_import.offer.is_some(),
            divine_rate: slices.prices.divine_rate,
            mirror_rate: slices.prices.mirror_rate,
            divine_icon: slices.prices.divine_icon.clone(),
            mirror_icon: slices.prices.mirror_icon.clone(),
        }
    }

    fn render_top_bar(&self, cx: &mut Context<Self>) -> TitleBar {
        let diag_state = self.app_state.clone();
        let shell_view = cx.entity();
        let support_popover = Popover::new("support-popover")
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("support-menu-btn")
                    .ghost()
                    .xsmall()
                    .icon(IconName::CircleQuestionMark),
            )
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let diag_state = diag_state.clone();
                let pop_discord = popover.clone();
                let pop_whats_new = popover.clone();
                let pop_tour = popover.clone();
                let pop_bug = popover.clone();
                let pop_feat = popover.clone();
                let pop_diag = popover.clone();
                let pop_kofi = popover.clone();
                let pop_credits = popover;
                let core_bug = Arc::clone(&diag_state.read(cx).core);
                let core_feat = Arc::clone(&core_bug);
                let view_wn = shell_view.clone();
                let view_tour = shell_view.clone();
                let view_cr = shell_view.clone();
                let signed_in = diag_state.read(cx).ui.slices.session.login == LoginState::SignedIn;
                let locale = &diag_state.read(cx).locale;
                let discord_label = locale.key(MessageKey::SupportDiscord);
                let whats_new_label = locale.key(MessageKey::SupportWhatsNew);
                let tour_label = locale.key(MessageKey::SupportRetakeTour);
                let bug_label = locale.key(MessageKey::SupportBugReport);
                let feature_label = locale.key(MessageKey::SupportFeatureRequest);
                let diag_label = locale.key(MessageKey::ExportDiagnostics);
                let support_label = locale.key(MessageKey::SupportUs);
                let credits_label = locale.key(MessageKey::SupportCredits);
                v_flex()
                    .w(ui_px(210.))
                    .gap_1()
                    .child(
                        Button::new("sup-discord")
                            .ghost()
                            .xsmall()
                            .justify_start()
                            .label(discord_label)
                            .on_click(move |_, window, cx| {
                                let _ = links::open(allowed_links::DISCORD);
                                pop_discord.update(cx, |p, cx| p.dismiss(window, cx));
                            }),
                    )
                    .child(
                        Button::new("sup-whats-new")
                            .ghost()
                            .xsmall()
                            .justify_start()
                            .icon(IconName::Star)
                            .label(whats_new_label)
                            .on_click(move |_, window, cx| {
                                view_wn.update(cx, |this, cx| {
                                    this.open_info(InfoModal::WhatsNew, cx);
                                });
                                pop_whats_new.update(cx, |p, cx| p.dismiss(window, cx));
                            }),
                    )
                    .when(signed_in, |menu| {
                        menu.child(
                            Button::new("sup-retake-tour")
                                .ghost()
                                .xsmall()
                                .justify_start()
                                .icon(IconName::Map)
                                .label(tour_label)
                                .on_click(move |_, window, cx| {
                                    pop_tour.update(cx, |p, cx| p.dismiss(window, cx));
                                    view_tour.update(cx, |this, cx| {
                                        this.start_tour(window, cx);
                                        cx.notify();
                                    });
                                }),
                        )
                    })
                    .child(
                        Button::new("sup-bug")
                            .ghost()
                            .xsmall()
                            .justify_start()
                            .label(bug_label)
                            .on_click(move |_, window, cx| {
                                if let Err(error) =
                                    github::open_issue_template(&core_bug, IssueTemplate::BugReport)
                                {
                                    log::warn!("cannot open the issue template: {error}");
                                }
                                pop_bug.update(cx, |p, cx| p.dismiss(window, cx));
                            }),
                    )
                    .child(
                        Button::new("sup-feature")
                            .ghost()
                            .xsmall()
                            .justify_start()
                            .label(feature_label)
                            .on_click(move |_, window, cx| {
                                if let Err(error) = github::open_issue_template(
                                    &core_feat,
                                    IssueTemplate::FeatureRequest,
                                ) {
                                    log::warn!("cannot open the issue template: {error}");
                                }
                                pop_feat.update(cx, |p, cx| p.dismiss(window, cx));
                            }),
                    )
                    .child(
                        Button::new("sup-diag")
                            .ghost()
                            .xsmall()
                            .justify_start()
                            .label(diag_label)
                            .on_click(move |_, window, cx| {
                                let core = Arc::clone(&diag_state.read(cx).core);
                                core.spawn({
                                    let core = Arc::clone(&core);
                                    async move {
                                        let _ = diagnostics::export(&core).await;
                                    }
                                });
                                pop_diag.update(cx, |p, cx| p.dismiss(window, cx));
                            }),
                    )
                    .child(
                        Button::new("sup-kofi")
                            .ghost()
                            .xsmall()
                            .justify_start()
                            .icon(IconName::Heart)
                            .label(support_label)
                            .text_color(theme::primary_lighter())
                            .on_click(move |_, window, cx| {
                                let _ = links::open(allowed_links::KOFI);
                                pop_kofi.update(cx, |p, cx| p.dismiss(window, cx));
                            }),
                    )
                    .child(
                        Button::new("sup-credits")
                            .ghost()
                            .xsmall()
                            .justify_start()
                            .icon(IconName::Gift)
                            .label(credits_label)
                            .on_click(move |_, window, cx| {
                                view_cr.update(cx, |this, cx| {
                                    this.open_info(InfoModal::Credits, cx);
                                });
                                pop_credits.update(cx, |p, cx| p.dismiss(window, cx));
                            }),
                    )
            });

        let locale = &self.app_state.read(cx).locale;
        let app_title = locale.key(MessageKey::AppTitle).to_uppercase();
        let version_label = locale.text(
            &Message::new(MessageKey::TitleBarVersion).arg("version", env!("CARGO_PKG_VERSION")),
        );
        let kofi_label = locale.key(MessageKey::TitleBarKofi);
        TitleBar::new()
            .h(ui_px(35.))
            .bg(theme::title_bar())
            .border_b_0()
            .child(
                h_flex()
                    .flex_1()
                    .pr_2()
                    .justify_between()
                    .items_center()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_bold()
                                    .text_color(theme::primary_light())
                                    .child(app_title),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_secondary())
                                    .child(version_label),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .occlude()
                            .map(|row| {
                                let app_state = self.app_state.read(cx);
                                let locale = &app_state.locale;
                                match app_state.ui.slices.update.state.clone() {
                                    UpdateState::Downloading { version, percent } => row.child(
                                        h_flex()
                                            .gap_1p5()
                                            .items_center()
                                            .px_2()
                                            .h(ui_px(23.))
                                            .rounded_sm()
                                            .bg(rgba(0xffffff12))
                                            .child(
                                                Spinner::new()
                                                    .xsmall()
                                                    .color(theme::primary_lighter()),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().foreground)
                                                    .child(
                                                    locale.text(
                                                        &Message::new(
                                                            MessageKey::TitleBarUpdateDownloading,
                                                        )
                                                        .arg("version", version)
                                                        .arg("percent", u32::from(percent)),
                                                    ),
                                                ),
                                            ),
                                    ),
                                    UpdateState::Ready { version } => {
                                        let state_install = self.app_state.clone();
                                        row.child(
                                            Button::new("update-ready-btn")
                                                .primary()
                                                .xsmall()
                                                .h(ui_px(23.))
                                                .px_2()
                                                .rounded_sm()
                                                .icon(IconName::ArrowUp)
                                                .label(
                                                    locale.text(
                                                        &Message::new(MessageKey::TitleBarUpdateTo)
                                                            .arg("version", version),
                                                    ),
                                                )
                                                .on_click(move |_, _, cx| {
                                                    state_install.read(cx).install_update();
                                                }),
                                        )
                                    }
                                    _ => row,
                                }
                            })
                            .child(
                                Button::new("kofi-top")
                                    .ghost()
                                    .xsmall()
                                    .h(ui_px(23.))
                                    .px_2()
                                    .rounded_sm()
                                    .bg(rgb(0xffffff))
                                    .icon(IconName::Heart)
                                    .label(kofi_label)
                                    .text_color(rgb(0x151515))
                                    .on_click(|_, _, _| {
                                        let _ = links::open(allowed_links::KOFI);
                                    }),
                            )
                            .child(
                                div()
                                    .relative()
                                    .child(support_popover)
                                    .child(tour::target(TourStep::SupportPanel)),
                            ),
                    ),
            )
    }

    fn render_sidebar(&self, route: Route, nav_open: bool, cx: &gpui_kit::App) -> gpui_kit::Div {
        let nav_width = ui_px(if nav_open {
            NAV_WIDTH_OPEN
        } else {
            NAV_WIDTH_CLOSED
        });
        let nav_toggle_state = self.app_state.clone();
        let mut sidebar = v_flex()
            .w(nav_width)
            .h_full()
            .bg(theme::shell_bg())
            .border_r_1()
            .border_color(theme::border_subtle())
            .child(
                h_flex()
                    .h(ui_px(50.))
                    .px_2()
                    .when(nav_open, |el| el.justify_end())
                    .when(!nav_open, |el| el.justify_center())
                    .items_center()
                    .border_b_1()
                    .border_color(theme::border_subtle())
                    .child(
                        Button::new("nav-toggle")
                            .ghost()
                            .small()
                            .icon(if nav_open {
                                IconName::ChevronLeft
                            } else {
                                IconName::ChevronRight
                            })
                            .on_click(move |_, _, cx| {
                                nav_toggle_state.read(cx).update_settings(SettingsPatch {
                                    nav_drawer_open: Some(!nav_open),
                                    ..SettingsPatch::default()
                                });
                            }),
                    ),
            );
        for item in Route::ALL {
            let active = item == route;
            let state_handle = self.app_state.clone();
            let label = self.app_state.read(cx).locale.key(item.message_key());
            let icon = match item {
                Route::NetWorth => IconName::CircleDollarSign,
                Route::Settings => IconName::Settings,
            };
            let btn = Button::new(("nav", item as usize))
                .ghost()
                .w_full()
                .h(ui_px(48.))
                .when(nav_open, |b| {
                    b.justify_start().child(
                        h_flex()
                            .w_full()
                            .px_2()
                            .gap_4()
                            .items_center()
                            .child(icon)
                            .child(label),
                    )
                })
                .when(!nav_open, |b| b.icon(icon))
                .on_click(move |_, _, cx| {
                    state_handle.update(cx, |state, cx| {
                        state.route = item;
                        cx.notify();
                    });
                });
            let row = div()
                .relative()
                .when(active, |el| el.bg(theme::nav_active_bg()))
                .child(btn)
                .child(tour::target(match item {
                    Route::NetWorth => TourStep::NetWorth,
                    Route::Settings => TourStep::Settings,
                }));
            sidebar = sidebar.child(row);
        }
        sidebar
    }

    fn render_profile_controls(
        &self,
        snap: &ShellSnapshot,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let busy = snap.snapshot_running || snap.operation_running;
        let profile_items = snap.profiles.clone();
        let active_id = snap.active_profile_id.clone();
        let active_name = snap.active_profile_name.clone();
        let switch_state = self.app_state.clone();
        let remove_state = self.app_state.clone();
        let can_remove = !busy && profile_items.len() >= 2 && active_id.is_some();
        let locale = &self.app_state.read(cx).locale;
        let remove_label = locale.key(MessageKey::ProfileRemove);
        let remove_body = locale.key(MessageKey::ProfileRemoveBody);
        let cancel_label = locale.key(MessageKey::Cancel);
        let confirm_label = locale.key(MessageKey::ProfileRemoveConfirm);
        let edit_label = locale.key(MessageKey::ProfileEdit);
        let create_label = locale.key(MessageKey::ProfileCreate);

        let switcher = Popover::new("profile-switcher-popover")
            .anchor(Anchor::TopCenter)
            .offset(ui_px(8.))
            .trigger(
                Button::new("profile-switcher-trigger")
                    .ghost()
                    .small()
                    .min_w(ui_px(150.))
                    .tooltip(locale.key(MessageKey::ProfileSwitcher))
                    .disabled(busy || profile_items.is_empty())
                    .border_b_1()
                    .border_color(rgba(0xffffffb3))
                    .rounded_none()
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(active_name)
                            .child(IconName::ChevronDown),
                    ),
            )
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let mut list = v_flex().min_w(ui_px(180.)).gap_1();
                for (idx, (id, name)) in profile_items.iter().enumerate() {
                    let is_active = active_id.as_deref() == Some(id.as_str());
                    let id = id.clone();
                    let state = switch_state.clone();
                    let popover = popover.clone();
                    list = list.child(
                        h_flex()
                            .id(("profile-opt", idx))
                            .w_full()
                            .px_3()
                            .py_1p5()
                            .rounded_sm()
                            .items_center()
                            .justify_start()
                            .cursor_pointer()
                            .when(is_active, |row| {
                                row.bg(theme::nav_active_bg())
                                    .border_l_2()
                                    .border_color(theme::primary_light())
                            })
                            .when(!is_active, |row| row.hover(|s| s.bg(rgba(0xffffff14))))
                            .child(div().text_sm().truncate().child(name.clone()))
                            .on_click(move |_, window, cx| {
                                let core = Arc::clone(&state.read(cx).core);
                                let id = id.clone();
                                core.spawn({
                                    let core = Arc::clone(&core);
                                    async move {
                                        if let Err(error) = profiles::set_active(&core, id).await {
                                            log::warn!("set_active failed: {error}");
                                        }
                                    }
                                });
                                popover.update(cx, |p, cx| p.dismiss(window, cx));
                            }),
                    );
                }
                list
            });

        let remove_id = snap.active_profile_id.clone();
        let remove_control: gpui_kit::AnyElement = if can_remove {
            Popover::new("remove-profile-popover")
                .anchor(Anchor::TopRight)
                .trigger(
                    Button::new("remove-profile-btn")
                        .ghost()
                        .small()
                        .icon(IconName::Trash)
                        .tooltip(remove_label.clone()),
                )
                .content(move |_, _, cx| {
                    let popover = cx.entity();
                    let pop_cancel = popover.clone();
                    let state = remove_state.clone();
                    let id = remove_id.clone();
                    v_flex()
                        .w(ui_px(220.))
                        .gap_2()
                        .child(div().text_xs().child(remove_body.clone()))
                        .child(
                            h_flex()
                                .gap_2()
                                .justify_end()
                                .child(
                                    Button::new("cancel-remove-profile")
                                        .ghost()
                                        .xsmall()
                                        .label(cancel_label.clone())
                                        .on_click(move |_, window, cx| {
                                            pop_cancel.update(cx, |p, cx| p.dismiss(window, cx));
                                        }),
                                )
                                .child(
                                    Button::new("confirm-remove-profile")
                                        .danger()
                                        .xsmall()
                                        .label(confirm_label.clone())
                                        .on_click(move |_, window, cx| {
                                            if let Some(id) = id.clone() {
                                                let core = Arc::clone(&state.read(cx).core);
                                                core.spawn({
                                                    let core = Arc::clone(&core);
                                                    async move {
                                                        if let Err(error) =
                                                            profiles::remove(&core, id).await
                                                        {
                                                            log::warn!(
                                                                "remove profile failed: {error}"
                                                            );
                                                        }
                                                    }
                                                });
                                            }
                                            popover.update(cx, |p, cx| p.dismiss(window, cx));
                                        }),
                                ),
                        )
                })
                .into_any_element()
        } else {
            Button::new("remove-profile-btn")
                .ghost()
                .small()
                .icon(IconName::Trash)
                .tooltip(remove_label)
                .disabled(true)
                .into_any_element()
        };

        h_flex()
            .px_2()
            .gap_1()
            .items_center()
            .child(
                Button::new("edit-profile-btn")
                    .ghost()
                    .small()
                    .icon(IconName::Settings)
                    .tooltip(edit_label)
                    .disabled(busy || snap.active_profile_id.is_none())
                    .on_click(cx.listener(|this, _, window, cx| {
                        let active = {
                            let state = this.app_state.read(cx);
                            let id = state.ui.slices.profiles.active_profile_id.as_deref();
                            id.and_then(|id| {
                                state
                                    .ui
                                    .slices
                                    .profiles
                                    .profiles
                                    .iter()
                                    .find(|p| p.id == id)
                                    .cloned()
                            })
                        };
                        if let Some(profile) = active {
                            this.profiles
                                .update(cx, |p, cx| p.open_edit(profile, window, cx));
                        }
                    })),
            )
            .child(switcher)
            .child(
                Button::new("add-profile-btn")
                    .ghost()
                    .small()
                    .icon(IconName::Plus)
                    .tooltip(create_label)
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.profiles.update(cx, |p, cx| p.open_create(window, cx));
                    })),
            )
            .child(remove_control)
    }

    fn render_snapshot_controls(
        &self,
        snap: &ShellSnapshot,
        with_label: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let snap_state = self.app_state.clone();
        let cancel_state = self.app_state.clone();
        let can_snapshot = snap.ready
            && snap.league_has_tabs
            && !snap.operation_running
            && !snap.snapshot_running
            && !snap.rate_limited;
        let locale = &self.app_state.read(cx).locale;
        let take_label = locale.key(MessageKey::SnapshotTake);

        h_flex()
            .px_2()
            .gap_1()
            .items_center()
            .child(
                Button::new("take-snapshot")
                    .primary()
                    .small()
                    .border_1()
                    .border_color(rgba(0xffffff33))
                    .icon(IconName::RefreshCw)
                    .when(with_label, |button| {
                        button.px_3().label(take_label.to_uppercase())
                    })
                    .tooltip(take_label)
                    .disabled(!can_snapshot)
                    .on_click(move |_, _, cx| {
                        let core = Arc::clone(&snap_state.read(cx).core);
                        core.spawn({
                            let core = Arc::clone(&core);
                            async move {
                                if let Err(error) = snapshot::start(&core).await {
                                    log::warn!("snapshot start failed: {error}");
                                }
                            }
                        });
                    }),
            )
            .child(
                Button::new("cancel-snapshot")
                    .ghost()
                    .small()
                    .icon(IconName::CircleX)
                    .tooltip(locale.key(MessageKey::SnapshotCancel))
                    .disabled(!snap.snapshot_running || snap.snapshot_saving)
                    .on_click(move |_, _, cx| {
                        let core = Arc::clone(&cancel_state.read(cx).core);
                        snapshot::cancel(&core);
                    }),
            )
            .child(
                Button::new("drawer-snapshots")
                    .ghost()
                    .small()
                    .icon(IconName::ListX)
                    .tooltip(locale.key(MessageKey::SnapshotsRemove))
                    .disabled(
                        snap.snapshot_running
                            || snap.operation_running
                            || snap.active_profile_id.is_none()
                            || snap.snapshot_count == 0,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.snapshots_open = !this.snapshots_open;
                        cx.notify();
                    })),
            )
    }

    fn render_right_controls(&self, snap: &ShellSnapshot, cx: &mut Context<Self>) -> gpui_kit::Div {
        let sign_out_state = self.app_state.clone();
        let notif_state = self.app_state.clone();
        let account_name = snap.account_name.clone();
        let busy = snap.operation_running;
        let unread = snap.unread_notifications;
        let notification_items = snap.notification_items.clone();
        let warning_color = cx.theme().warning;
        let locale = &self.app_state.read(cx).locale;
        let notifications_empty = locale.key(MessageKey::NotificationsEmpty);
        let sign_out_label = locale.key(MessageKey::AccountSignOut);

        let notifs_popover = Popover::new("notifs-popover")
            .anchor(Anchor::TopRight)
            .on_open_change(move |open, _, cx| {
                if *open {
                    notif_state.read(cx).mark_notifications_read();
                }
            })
            .trigger(
                Button::new("drawer-notifs")
                    .ghost()
                    .small()
                    .icon(IconName::Bell)
                    .tooltip(locale.key(MessageKey::Notifications)),
            )
            .content(move |_, _, _| {
                let mut list = v_flex().w(ui_px(340.)).gap_2();
                if notification_items.is_empty() {
                    list = list.child(
                        div()
                            .text_xs()
                            .text_color(theme::text_secondary())
                            .child(notifications_empty.clone()),
                    );
                } else {
                    for (kind, title, desc, at) in &notification_items {
                        let title_color = match kind {
                            NotificationKind::Info => rgb(0xffffff).into(),
                            NotificationKind::Success => theme::positive(),
                            NotificationKind::Warning => warning_color,
                            NotificationKind::Error => theme::negative(),
                        };
                        list = list.child(
                            v_flex()
                                .w_full()
                                .min_w_0()
                                .gap_1()
                                .p_2()
                                .rounded_sm()
                                .border_1()
                                .border_color(theme::border_subtle())
                                .child(
                                    h_flex()
                                        .w_full()
                                        .gap_2()
                                        .items_start()
                                        .justify_between()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_xs()
                                                .font_semibold()
                                                .text_color(title_color)
                                                .child(title.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_xs()
                                                .text_color(theme::text_secondary())
                                                .child(at.clone()),
                                        ),
                                )
                                .when_some(desc.clone(), |card, text| {
                                    card.child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(theme::text_secondary())
                                            .child(text),
                                    )
                                }),
                        );
                    }
                }
                div()
                    .id("notifs-pop-scroll")
                    .max_h(ui_px(400.))
                    .overflow_y_scroll()
                    .child(list)
            });

        let account_tip = if account_name.is_empty() {
            locale.key(MessageKey::AccountMenu)
        } else {
            locale.text(
                &Message::new(MessageKey::AccountMenuSignedIn)
                    .arg("account", account_name.as_str()),
            )
        };
        let account_menu = Popover::new("account-menu-popover")
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("account-menu-btn")
                    .ghost()
                    .small()
                    .icon(IconName::CircleUser)
                    .tooltip(account_tip),
            )
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let state = sign_out_state.clone();
                v_flex()
                    .min_w(ui_px(160.))
                    .gap_2()
                    .when(!account_name.is_empty(), |col| {
                        col.child(
                            div()
                                .px_2()
                                .text_xs()
                                .text_color(theme::text_secondary())
                                .child(account_name.clone()),
                        )
                    })
                    .child(
                        h_flex()
                            .id("sign-out")
                            .w_full()
                            .px_3()
                            .py_1p5()
                            .rounded_sm()
                            .border_l_2()
                            .border_color(rgba(0x00000000))
                            .items_center()
                            .justify_start()
                            .gap_2()
                            .when(busy, |row| row.opacity(0.5))
                            .when(!busy, |row| {
                                row.cursor_pointer()
                                    .hover(|s| {
                                        s.bg(theme::nav_active_bg())
                                            .border_color(theme::primary_light())
                                    })
                                    .on_click(move |_, window, cx| {
                                        let core = Arc::clone(&state.read(cx).core);
                                        core.spawn({
                                            let core = Arc::clone(&core);
                                            async move {
                                                if let Err(error) = auth::sign_out(&core).await {
                                                    log::warn!("sign_out failed: {error}");
                                                }
                                            }
                                        });
                                        popover.update(cx, |p, cx| p.dismiss(window, cx));
                                    })
                            })
                            .child(Icon::new(IconName::LogOut).size(ui_px(14.)))
                            .child(div().text_sm().child(sign_out_label.clone())),
                    )
            });

        h_flex()
            .px_2()
            .gap_1()
            .items_center()
            .child(
                div()
                    .relative()
                    .child(notifs_popover)
                    .child(tour::target(TourStep::Notifications))
                    .when(unread > 0, |wrap| {
                        wrap.child(
                            div()
                                .absolute()
                                .top(ui_px(-2.))
                                .right(ui_px(-2.))
                                .min_w(ui_px(16.))
                                .h(ui_px(16.))
                                .px_1()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .bg(rgb(0x000000))
                                .text_xs()
                                .text_color(rgb(0xffffff))
                                .child(unread.to_string()),
                        )
                    }),
            )
            .child(account_menu)
    }

    fn render_toolbar(
        &self,
        snap: &ShellSnapshot,
        viewport_w: f32,
        toolbar_w: f32,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let in_group = snap.group_name.is_some();
        let locale = &self.app_state.read(cx).locale;
        let divine_label = locale.key(MessageKey::ToolbarDivineRate);
        let divine_value = snap.divine_rate.map(|c| format_divine_price(c, locale));
        let mirror_label = locale.key(MessageKey::ToolbarMirrorRate);
        let mirror_value = snap
            .mirror_rate
            .map(|c| format_mirror_price(c, snap.divine_rate, locale));
        let rate_limited_label = locale.key(MessageKey::ToolbarRateLimited);
        let offline_label = locale.key(MessageKey::ToolbarOffline);
        let debug_label = locale.key(MessageKey::DebugMarker);
        let overlay_label = locale.key(MessageKey::OverlayOpen);
        let group_label = locale.key(MessageKey::GroupOpen);

        h_flex()
            .h(ui_px(50.))
            .px_2()
            .items_center()
            .bg(theme::toolbar_gradient())
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .px_3()
                    .gap_3()
                    .items_center()
                    .when(viewport_w >= 920.0, |row| {
                        row.when_some(snap.divine_rate.filter(|&v| v > 0.0), |row, div_c| {
                            row.child(rate_pill(
                                "div-rate-pill",
                                &divine_label,
                                divine_value.unwrap_or_default(),
                                snap.divine_icon.clone(),
                                currency_tooltip(
                                    Some("Divine Orb".to_owned()),
                                    div_c,
                                    None,
                                    snap.divine_icon.clone(),
                                ),
                            ))
                        })
                    })
                    .when(viewport_w >= 1060.0, |row| {
                        row.when_some(snap.mirror_rate.filter(|&v| v > 0.0), |row, mir_c| {
                            row.child(rate_pill(
                                "mirror-rate-pill",
                                &mirror_label,
                                mirror_value.unwrap_or_default(),
                                snap.mirror_icon.clone(),
                                currency_tooltip(
                                    Some("Mirror of Kalandra".to_owned()),
                                    mir_c,
                                    snap.divine_rate,
                                    snap.divine_icon.clone(),
                                ),
                            ))
                        })
                    })
                    .when_some(snap.progress_label.clone(), |row, text| {
                        row.child(
                            h_flex()
                                .gap_1p5()
                                .items_center()
                                .min_w_0()
                                .child(Spinner::new().xsmall().color(theme::primary_lighter()))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(cx.theme().foreground)
                                        .child(text),
                                ),
                        )
                    })
                    .when(snap.rate_limited, |row| {
                        row.child(
                            h_flex()
                                .gap_1()
                                .items_center()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().warning)
                                .child(Icon::new(IconName::TriangleAlert).size(ui_px(13.)))
                                .child(rate_limited_label),
                        )
                    })
                    .when(snap.offline, |row| {
                        row.child(
                            h_flex()
                                .gap_1()
                                .items_center()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().warning)
                                .child(Icon::new(IconName::TriangleAlert).size(ui_px(13.)))
                                .child(offline_label),
                        )
                    })
                    .when(snap.debug_mode, |row| {
                        row.child(
                            div()
                                .text_xs()
                                .text_color(theme::primary_lighter())
                                .child(debug_label),
                        )
                    }),
            )
            .child(toolbar_divider())
            .child(
                self.render_profile_controls(snap, cx)
                    .relative()
                    .child(tour::target(TourStep::Profile)),
            )
            .child(toolbar_divider())
            .child(
                self.render_snapshot_controls(snap, toolbar_w >= TOOLBAR_FULL_WIDTH, cx)
                    .relative()
                    .child(tour::target(TourStep::Snapshot)),
            )
            .child(toolbar_divider())
            .child(
                h_flex()
                    .relative()
                    .px_2()
                    .items_center()
                    .child(tour::target(TourStep::Overlay))
                    .child(
                        Button::new("toggle-overlay")
                            .ghost()
                            .small()
                            .icon(IconName::CopyPlus)
                            .tooltip(overlay_label)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(handle) = this.overlay_window.take()
                                    && handle
                                        .update(cx, |_, window, _| window.remove_window())
                                        .is_ok()
                                {
                                    return;
                                }
                                match overlay::open_overlay(this.app_state.clone(), cx) {
                                    Ok(handle) => this.overlay_window = Some(handle),
                                    Err(error) => log::warn!("cannot open overlay: {error}"),
                                }
                            })),
                    ),
            )
            .child(toolbar_divider())
            .child(
                h_flex()
                    .relative()
                    .px_2()
                    .items_center()
                    .child(tour::target(TourStep::Group))
                    .child(
                        Button::new("drawer-group")
                            .ghost()
                            .small()
                            .icon(IconName::Users)
                            .tooltip(group_label)
                            .when(in_group, |btn| btn.text_color(theme::primary_lighter()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.group_open = !this.group_open;
                                if this.group_open
                                    && this.app_state.read(cx).ui.slices.settings.nav_drawer_open
                                {
                                    this.app_state.read(cx).update_settings(SettingsPatch {
                                        nav_drawer_open: Some(false),
                                        ..SettingsPatch::default()
                                    });
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(toolbar_divider())
            .child(self.render_right_controls(snap, cx))
    }

    /// What's New or Credits over the window, while one is open: the client
    /// repository's markdown, rendered (F19, D11).
    fn render_info_modal(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (modal, text) = self.info.as_ref()?;
        let locale = &self.app_state.read(cx).locale;
        let title = locale.key(match modal {
            InfoModal::WhatsNew => MessageKey::WhatsNewTitle,
            InfoModal::Credits => MessageKey::SupportCredits,
        });
        let body = match text {
            InfoText::Loaded(markdown) => TextView::markdown("info-markdown", markdown.clone())
                .text_sm()
                .into_any_element(),
            InfoText::Loading | InfoText::Unavailable => div()
                .text_sm()
                .text_color(theme::text_secondary())
                .child(locale.key(if matches!(text, InfoText::Loading) {
                    MessageKey::InfoDialogLoading
                } else {
                    MessageKey::InfoDialogUnavailable
                }))
                .into_any_element(),
        };
        let close_label = locale.key(MessageKey::InfoDialogClose);
        Some(
            div()
                .id("info-modal-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme::modal_backdrop())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.info = None;
                        cx.notify();
                    }),
                )
                .child(
                    v_flex()
                        .w(ui_px(560.))
                        .max_h(theme::dialog_height(600., window))
                        .p_5()
                        .gap_3()
                        .rounded_sm()
                        .bg(theme::modal_bg())
                        .border_1()
                        .border_color(theme::widget_divider())
                        .shadow_lg()
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .child(div().text_lg().font_semibold().child(title))
                                .child(
                                    Button::new("close-info-modal")
                                        .ghost()
                                        .small()
                                        .icon(IconName::X)
                                        .tooltip(close_label)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.info = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .id("info-modal-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .child(body),
                        ),
                )
                .into_any_element(),
        )
    }

    /// The tour's step `ix` over the window: the window dimmed except
    /// `target`, and the step's card beside it, or in the middle when the
    /// step has no target in view (F19).
    fn render_tour(
        &self,
        ix: usize,
        target: Option<Bounds<Pixels>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let step = TourStep::ALL[ix];
        let last = ix + 1 == TourStep::ALL.len();
        let locale = &self.app_state.read(cx).locale;
        let (body, body2) = step.body();
        let mut dots = h_flex().gap_1p5().items_center();
        for dot in 0..TourStep::ALL.len() {
            dots = dots.child(
                div()
                    .id(("tour-dot", dot))
                    .size(ui_px(8.))
                    .rounded_full()
                    .cursor_pointer()
                    .bg(if dot == ix {
                        theme::primary_light()
                    } else {
                        rgba(0xffffff40).into()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.show_tour_step(dot, cx))),
            );
        }
        let card = v_flex()
            .w(ui_px(400.))
            .p_4()
            .gap_2()
            .rounded_sm()
            .bg(theme::modal_bg())
            .border_1()
            .border_color(theme::widget_divider())
            .shadow_lg()
            .child(
                div()
                    .text_lg()
                    .font_semibold()
                    .child(locale.key(step.title())),
            )
            .child(div().text_sm().child(locale.key(body)))
            .when_some(body2, |card, body2| {
                card.child(div().text_sm().child(locale.key(body2)))
            })
            .child(
                h_flex()
                    .pt_2()
                    .justify_between()
                    .items_center()
                    .child(
                        Button::new("tour-back")
                            .ghost()
                            .small()
                            .label(locale.key(MessageKey::TourBack))
                            .disabled(ix == 0)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.show_tour_step(ix.saturating_sub(1), cx);
                            })),
                    )
                    .child(dots)
                    .child(
                        Button::new("tour-next")
                            .primary()
                            .small()
                            .label(locale.key(if last {
                                MessageKey::TourLetsBegin
                            } else {
                                MessageKey::TourNext
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if last {
                                    this.end_tour(cx);
                                } else {
                                    this.show_tour_step(ix + 1, cx);
                                }
                            })),
                    ),
            );
        let layer = div()
            .id("tour")
            .track_focus(&self.tour_focus)
            .occlude()
            .absolute()
            .inset_0()
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => this.end_tour(cx),
                    "right" => this.show_tour_step(ix + 1, cx),
                    "left" => this.show_tour_step(ix.saturating_sub(1), cx),
                    _ => {}
                }
            }))
            .child(tour::mask(target));
        match target {
            Some(target) => {
                let (position, anchor) =
                    tour::card_position(target, window.viewport_size(), ui_px(12.));
                layer.child(
                    anchored()
                        .position(position)
                        .anchor(anchor)
                        .snap_to_window_with_margin(ui_px(8.))
                        .child(card),
                )
            }
            None => layer.flex().items_center().justify_center().child(card),
        }
        .into_any_element()
    }
}

impl Render for ShellView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.push_pending_toasts(cx);

        let top_bar = self.render_top_bar(cx);
        let radii = window_corner_radii(window, cx);

        let login_state = self.app_state.read(cx).ui.slices.session.login;
        if login_state != LoginState::SignedIn {
            self.tour = None;
            tour::begin_frame(None, cx);
            let info_modal = self.render_info_modal(window, cx);
            return v_flex()
                .relative()
                .size_full()
                .overflow_hidden()
                .rounded_tl(radii.top_left)
                .rounded_tr(radii.top_right)
                .rounded_bl(radii.bottom_left)
                .rounded_br(radii.bottom_right)
                .bg(theme::background())
                .child(top_bar)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(login::render(&self.app_state, window, cx)),
                )
                .when_some(info_modal, |root, modal| root.child(modal))
                .when(!self.toasts.shown.is_empty(), |root| {
                    root.child(self.render_toasts(cx))
                })
                .into_any_element();
        }

        let snap = self.snapshot(cx);
        if self.tour.is_none()
            && !self.tour_ended
            && !snap.has_legacy_offer
            && !self.app_state.read(cx).ui.slices.settings.tour_completed
        {
            self.start_tour(window, cx);
        }
        let tour_target = tour::begin_frame(self.tour.map(|ix| TourStep::ALL[ix]), cx);
        let tour_layer = self
            .tour
            .map(|ix| self.render_tour(ix, tour_target, window, cx));
        let info_modal = self.render_info_modal(window, cx);
        let sidebar = self
            .render_sidebar(snap.route, snap.nav_open, cx)
            .rounded_bl(radii.bottom_left);
        let viewport_w = theme::unscaled(window.viewport_size().width);
        let nav_w = if snap.nav_open {
            NAV_WIDTH_OPEN
        } else {
            NAV_WIDTH_CLOSED
        };
        let group_pushes = viewport_w - nav_w - GROUP_DRAWER_WIDTH >= TOOLBAR_FULL_WIDTH;
        let group_w = if group_pushes {
            GROUP_DRAWER_WIDTH * self.group_progress
        } else {
            0.0
        };
        let toolbar = self.render_toolbar(&snap, viewport_w, viewport_w - nav_w - group_w, cx);
        let route_view = match snap.route {
            Route::NetWorth => div()
                .flex_1()
                .min_h_0()
                .child(self.dashboard.clone())
                .into_any_element(),
            Route::Settings => div()
                .flex_1()
                .min_h_0()
                .child(self.settings.clone())
                .into_any_element(),
        };
        let group_target = if self.group_open { 1.0 } else { 0.0 };
        let now = Instant::now();
        let dt = self
            .group_anim_last
            .map_or(1.0 / 60.0, |prev| (now - prev).as_secs_f32());
        let (next_progress, anim_done) =
            step_drawer_progress(self.group_progress, group_target, dt);
        self.group_progress = next_progress;
        if anim_done {
            self.group_anim_last = None;
        } else {
            self.group_anim_last = Some(now);
            window.request_animation_frame();
        }
        let group_title = self.app_state.read(cx).locale.key(MessageKey::GroupOpen);
        let group_drawer = (self.group_progress > 0.005).then(|| {
            div()
                .w(ui_px(GROUP_DRAWER_WIDTH * self.group_progress))
                .h_full()
                .overflow_hidden()
                .flex_shrink_0()
                .child(
                    drawer_shell(ui_px(GROUP_DRAWER_WIDTH), &group_title, cx)
                        .child(div().flex_1().min_h_0().child(self.group.clone())),
                )
        });
        // Too narrow to push the page aside, the Group drawer covers it below
        // the toolbar, which keeps every control.
        let (pushed_group, covering_group) = if group_pushes {
            (group_drawer, None)
        } else {
            (None, group_drawer)
        };
        let main_col = v_flex().flex_1().h_full().min_w_0().child(toolbar).child(
            v_flex()
                .relative()
                .flex_1()
                .min_h_0()
                .child(route_view)
                .when_some(covering_group, |area, drawer| {
                    area.child(drawer.absolute().top_0().right_0().bottom_0())
                }),
        );
        let profile_modal_open = self.profiles.read(cx).is_open();
        let snapshots_modal_open = self.snapshots_open;

        v_flex()
            .relative()
            .size_full()
            .overflow_hidden()
            .rounded_tl(radii.top_left)
            .rounded_tr(radii.top_right)
            .rounded_bl(radii.bottom_left)
            .rounded_br(radii.bottom_right)
            .bg(theme::background())
            .child(top_bar)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(sidebar)
                    .child(main_col)
                    .when_some(pushed_group, |row, d| row.child(d)),
            )
            .when(snap.has_legacy_offer, |root| {
                root.child(
                    div()
                        .id("legacy-modal-backdrop")
                        .occlude()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme::modal_backdrop())
                        .child(self.legacy_import.clone()),
                )
            })
            .when_some(info_modal, |root, modal| root.child(modal))
            .when(profile_modal_open, |root| {
                root.child(
                    div()
                        .id("profile-modal-backdrop")
                        .occlude()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme::modal_backdrop())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.profiles.update(cx, |p, cx| p.close(cx));
                            }),
                        )
                        .child(self.profiles.clone()),
                )
            })
            .when(snapshots_modal_open, |root| {
                root.child(
                    div()
                        .id("snapshots-modal-backdrop")
                        .occlude()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme::modal_backdrop())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.snapshots_open = false;
                                cx.notify();
                            }),
                        )
                        .child(
                            v_flex()
                                .w(ui_px(480.))
                                .h(theme::dialog_height(540., window))
                                .p_5()
                                .gap_3()
                                .rounded_sm()
                                .bg(theme::modal_bg())
                                .border_1()
                                .border_color(theme::widget_divider())
                                .shadow_lg()
                                .occlude()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(
                                    h_flex()
                                        .justify_between()
                                        .items_center()
                                        .child(
                                            div().text_lg().font_semibold().child(
                                                self.app_state
                                                    .read(cx)
                                                    .locale
                                                    .key(MessageKey::SnapshotsRemove),
                                            ),
                                        )
                                        .child(
                                            Button::new("close-snapshots-modal")
                                                .ghost()
                                                .small()
                                                .icon(IconName::X)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.snapshots_open = false;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .child(div().flex_1().min_h_0().child(self.snapshots.clone())),
                        ),
                )
            })
            .when_some(tour_layer, |root, layer| root.child(layer))
            .when(!self.toasts.shown.is_empty(), |root| {
                root.child(self.render_toasts(cx))
            })
            .into_any_element()
    }
}

fn toolbar_divider() -> gpui_kit::Div {
    div().h_full().w(px(1.)).bg(theme::toolbar_divider())
}

fn step_drawer_progress(current: f32, target: f32, dt_secs: f32) -> (f32, bool) {
    let diff = target - current;
    if diff.abs() < 0.005 {
        return (target, true);
    }
    let alpha = 1.0 - (-16.0 * dt_secs.clamp(0.001, 0.05)).exp();
    (current + diff * alpha, false)
}

fn drawer_shell(
    width: gpui_kit::Pixels,
    title: &str,
    _cx: &mut Context<ShellView>,
) -> gpui_kit::Div {
    v_flex()
        .w(width)
        .h_full()
        .gap_2()
        .p_3()
        .border_l_1()
        .border_color(theme::border_subtle())
        .bg(theme::shell_bg())
        .child(div().font_semibold().child(title.to_owned()))
}

fn format_divine_price(div_chaos: f64, locale: &Locale) -> String {
    let chaos = locale.key(MessageKey::CurrencyChaos);
    format!("{div_chaos:.1} {chaos}")
}

fn format_mirror_price(mirror_chaos: f64, divine_rate: Option<f64>, locale: &Locale) -> String {
    match divine_rate {
        Some(d) if d > 0.0 => {
            let divs = mirror_chaos / d;
            let divine = locale.key(MessageKey::CurrencyDivine);
            if divs >= 10.0 {
                format!("{divs:.0} {divine}")
            } else {
                format!("{divs:.1} {divine}")
            }
        }
        _ => {
            let chaos = locale.key(MessageKey::CurrencyChaos);
            format!("{mirror_chaos:.0} {chaos}")
        }
    }
}

fn rate_pill(
    id: &'static str,
    label: &str,
    value: String,
    icon_url: Option<String>,
    tip: impl Fn(&mut Window, &mut gpui_kit::App) -> gpui_kit::AnyView + 'static,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    h_flex()
        .id(id)
        .gap_1p5()
        .px_2()
        .py_0p5()
        .rounded(px(4.))
        .bg(rgba(0x0e0e0ecc))
        .border_1()
        .border_color(rgba(0xffffff2e))
        .items_center()
        .tooltip(tip)
        .when_some(icon_url, |el, url| {
            el.child(img(url).size(ui_px(18.)).object_fit(ObjectFit::Contain))
        })
        .child(
            div()
                .text_xs()
                .text_color(theme::text_secondary())
                .child(label.to_owned()),
        )
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(theme::currency_gold())
                .child(value),
        )
}

/// A toast on screen until it times out or is dismissed (F18).
struct ShownToast {
    id: usize,
    kind: NotificationKind,
    title: String,
    description: Option<String>,
}

/// The toasts on screen, oldest first.
#[derive(Default)]
struct ToastStack {
    shown: Vec<ShownToast>,
    next_id: usize,
}

impl ToastStack {
    /// Shows each of `toasts`, in order; returns their ids.
    fn show(&mut self, toasts: impl Iterator<Item = Toast>, locale: &Locale) -> Vec<usize> {
        toasts
            .map(|toast| {
                let id = self.next_id;
                self.next_id += 1;
                self.shown.push(ShownToast {
                    id,
                    kind: toast.kind,
                    title: locale.text(&toast.message),
                    description: toast.description.as_ref().map(|d| locale.text(d)),
                });
                id
            })
            .collect()
    }

    fn dismiss(&mut self, id: usize) {
        self.shown.retain(|toast| toast.id != id);
    }
}

#[cfg(test)]
mod tests {
    use ipc::MessageKey;

    use super::*;

    #[test]
    fn currency_rate_formatting_works() {
        let locale = Locale::english();
        assert_eq!(format_divine_price(173.7, &locale), "173.7 c");
        assert_eq!(
            format_mirror_price(150_000.0, Some(150.0), &locale),
            "1000 div"
        );
        assert_eq!(format_mirror_price(750.0, Some(150.0), &locale), "5.0 div");
        assert_eq!(format_mirror_price(150_000.0, None, &locale), "150000 c");
    }

    #[test]
    fn drawer_progress_converges_open_and_closed() {
        let mut p = 0.0_f32;
        for _ in 0..60 {
            let (next, done) = step_drawer_progress(p, 1.0, 1.0 / 60.0);
            p = next;
            if done {
                break;
            }
        }
        assert_eq!(p, 1.0);
        for _ in 0..60 {
            let (next, done) = step_drawer_progress(p, 0.0, 1.0 / 60.0);
            p = next;
            if done {
                break;
            }
        }
        assert_eq!(p, 0.0);
    }

    #[test]
    fn f18_toasts_queued_between_renders_are_all_shown_until_each_is_dismissed() {
        let locale = Locale::english();
        let toast = |message: MessageKey| Toast {
            kind: NotificationKind::Error,
            message: message.into(),
            description: None,
        };
        let mut stack = ToastStack::default();

        let ids = stack.show(
            [
                toast(MessageKey::NotificationSnapshotFailed),
                toast(MessageKey::NotificationSignedOut),
            ]
            .into_iter(),
            &locale,
        );

        let titles = |stack: &ToastStack| -> Vec<String> {
            stack.shown.iter().map(|t| t.title.clone()).collect()
        };
        assert_eq!(
            titles(&stack),
            [
                locale.text(&MessageKey::NotificationSnapshotFailed.into()),
                locale.text(&MessageKey::NotificationSignedOut.into()),
            ]
        );
        stack.dismiss(ids[0]);
        assert_eq!(
            titles(&stack),
            [locale.text(&MessageKey::NotificationSignedOut.into())]
        );
    }
}
