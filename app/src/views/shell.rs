//! Root GPUI window shell matching original Exilence CE layout:
//! black title strip, collapsible nav drawer, crimson gradient toolbar, and right drawers.

use std::sync::Arc;

use chrono::{Local, TimeZone as _};
use exilence_core::{auth, diagnostics, github, links, profiles, snapshot};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, px,
};
use ipc::command::{IssueTemplate, SettingsPatch};
use ipc::links as allowed_links;
use ipc::slices::{LoginState, NotificationKind, Toast};

use crate::state::{AppState, Route};
use crate::theme;
use crate::views::dashboard::DashboardView;
use crate::views::group::GroupView;
use crate::views::legacy_import::LegacyImportView;
use crate::views::login;
use crate::views::overlay;
use crate::views::profiles::ProfilesView;
use crate::views::settings::SettingsView;
use crate::views::snapshots::SnapshotsView;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum RightDrawer {
    #[default]
    None,
    Profiles,
    Snapshots,
    Group,
    Notifications,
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
    right_drawer: RightDrawer,
    support_open: bool,
    _subscription: Subscription,
}

struct ShellSnapshot {
    route: Route,
    nav_open: bool,
    account_name: String,
    active_profile_name: String,
    next_profile_id: Option<String>,
    snapshot_running: bool,
    snapshot_saving: bool,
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
            right_drawer: RightDrawer::None,
            support_open: false,
            _subscription,
        }
    }

    fn toggle_drawer(&mut self, drawer: RightDrawer, cx: &mut Context<Self>) {
        self.right_drawer = if self.right_drawer == drawer {
            RightDrawer::None
        } else {
            if drawer == RightDrawer::Notifications {
                self.app_state.read(cx).mark_notifications_read();
            }
            drawer
        };
        cx.notify();
    }

    fn push_pending_toasts(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.app_state.read(cx).ui.pending_toasts.is_empty() {
            return;
        }
        let app_state = self.app_state.clone();
        window.defer(cx, move |window, cx| {
            let drained: Vec<(Toast, String, Option<String>)> = app_state.update(cx, |state, _| {
                state
                    .ui
                    .pending_toasts
                    .drain(..)
                    .map(|toast| {
                        let title = state.locale.text(&toast.message);
                        let desc = toast.description.as_ref().map(|d| state.locale.text(d));
                        (toast, title, desc)
                    })
                    .collect()
            });
            for (toast, title, desc) in drained {
                let mut note = match toast.kind {
                    NotificationKind::Info => Notification::info(title),
                    NotificationKind::Success => Notification::success(title),
                    NotificationKind::Warning => Notification::warning(title),
                    NotificationKind::Error => Notification::error(title),
                };
                if let Some(desc) = desc {
                    note = note.title(desc);
                }
                window.push_notification(note, cx);
            }
        });
    }

    fn snapshot(&self, cx: &Context<Self>) -> ShellSnapshot {
        let state = self.app_state.read(cx);
        let slices = &state.ui.slices;
        let active_id = slices.profiles.active_profile_id.as_deref();
        let active_idx =
            active_id.and_then(|id| slices.profiles.profiles.iter().position(|p| p.id == id));
        let active_profile_name = active_idx
            .map(|i| slices.profiles.profiles[i].name.clone())
            .unwrap_or_else(|| "No profile".to_owned());
        let next_profile_id = if slices.profiles.profiles.len() > 1 {
            let next = active_idx.map_or(0, |i| (i + 1) % slices.profiles.profiles.len());
            Some(slices.profiles.profiles[next].id.clone())
        } else {
            None
        };
        let progress_label = slices
            .status
            .snapshot_progress
            .map(|p| format!("Fetching tab {}/{}", p.tab, p.count))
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
            active_profile_name,
            next_profile_id,
            snapshot_running: slices.status.snapshot_running,
            snapshot_saving: slices.status.snapshot_saving,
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
        }
    }

    fn render_top_bar(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        h_flex()
            .h(px(35.))
            .px_4()
            .justify_between()
            .items_center()
            .bg(theme::title_bar())
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_bold()
                            .text_color(theme::primary_light())
                            .child("EXILENCE CE NG"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_secondary())
                            .child(format!("v{}", env!("CARGO_PKG_VERSION"))),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new("kofi-top")
                            .ghost()
                            .xsmall()
                            .label("Support us")
                            .text_color(theme::primary_lighter())
                            .on_click(|_, _, _| {
                                let _ = links::open(allowed_links::KOFI);
                            }),
                    )
                    .child(
                        Button::new("support-menu-btn")
                            .ghost()
                            .xsmall()
                            .label("Support")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.support_open = !this.support_open;
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_support_menu(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let support_diag_state = self.app_state.clone();
        v_flex()
            .w(px(210.))
            .p_2()
            .gap_1()
            .rounded_sm()
            .bg(theme::paper())
            .border_1()
            .border_color(theme::border_subtle())
            .child(
                Button::new("sup-discord")
                    .ghost()
                    .xsmall()
                    .justify_start()
                    .label("Discord")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let _ = links::open(allowed_links::DISCORD);
                        this.support_open = false;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("sup-bug")
                    .ghost()
                    .xsmall()
                    .justify_start()
                    .label("Bug report")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let url = github::issue_template_url(
                            github::REPOSITORY,
                            IssueTemplate::BugReport,
                        );
                        let _ = links::open(&url);
                        this.support_open = false;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("sup-feature")
                    .ghost()
                    .xsmall()
                    .justify_start()
                    .label("Feature request")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let url = github::issue_template_url(
                            github::REPOSITORY,
                            IssueTemplate::FeatureRequest,
                        );
                        let _ = links::open(&url);
                        this.support_open = false;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("sup-diag")
                    .ghost()
                    .xsmall()
                    .justify_start()
                    .label("Export diagnostics")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let core = Arc::clone(&support_diag_state.read(cx).core);
                        core.spawn({
                            let core = Arc::clone(&core);
                            async move {
                                let _ = diagnostics::export(&core).await;
                            }
                        });
                        this.support_open = false;
                        cx.notify();
                    })),
            )
    }

    fn render_sidebar(&self, route: Route, nav_open: bool) -> gpui_kit::Div {
        let nav_width = if nav_open { px(240.) } else { px(57.) };
        let nav_toggle_state = self.app_state.clone();
        let mut sidebar = v_flex()
            .w(nav_width)
            .h_full()
            .bg(theme::background())
            .border_r_1()
            .border_color(theme::border_subtle())
            .child(
                h_flex()
                    .h(px(50.))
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
                            .label(if nav_open { "<" } else { ">" })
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
            let short = match item {
                Route::NetWorth => "$",
                Route::Settings => "⚙",
            };
            let label = if nav_open {
                format!("{short}   {}", item.label())
            } else {
                short.to_owned()
            };
            let row = div().when(active, |el| el.bg(theme::nav_active_bg())).child(
                Button::new(("nav", item as usize))
                    .ghost()
                    .label(label)
                    .w_full()
                    .h(px(48.))
                    .when(nav_open, |b| b.justify_start())
                    .on_click(move |_, _, cx| {
                        state_handle.update(cx, |state, cx| {
                            state.route = item;
                            cx.notify();
                        });
                    }),
            );
            sidebar = sidebar.child(row);
        }
        sidebar
    }

    fn render_toolbar(&self, snap: &ShellSnapshot, cx: &mut Context<Self>) -> gpui_kit::Div {
        let profile_state = self.app_state.clone();
        let snap_state = self.app_state.clone();
        let sign_out_state = self.app_state.clone();
        let next_profile_id = snap.next_profile_id.clone();

        let snap_button = if snap.snapshot_running {
            Button::new("cancel-snapshot")
                .danger()
                .small()
                .label("Cancel")
                .disabled(snap.snapshot_saving)
                .on_click(move |_, _, cx| {
                    let core = Arc::clone(&snap_state.read(cx).core);
                    snapshot::cancel(&core);
                })
        } else {
            let can_snapshot =
                snap.ready && snap.league_has_tabs && !snap.operation_running && !snap.rate_limited;
            Button::new("take-snapshot")
                .ghost()
                .small()
                .label("Snapshot")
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
                })
        };

        let notif_label = if snap.unread_notifications > 0 {
            format!("Alerts ({})", snap.unread_notifications)
        } else {
            "Alerts".to_owned()
        };
        let group_label = match &snap.group_name {
            Some(name) => format!("Group: {name}"),
            None => "Group".to_owned(),
        };

        h_flex()
            .h(px(50.))
            .px_2()
            .items_center()
            .bg(theme::toolbar_gradient())
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .px_3()
                    .gap_3()
                    .items_center()
                    .when_some(snap.progress_label.clone(), |row, text| {
                        row.child(div().text_xs().text_color(theme::text_secondary()).child(text))
                    })
                    .when(snap.rate_limited, |row| {
                        row.child(div().text_xs().text_color(cx.theme().warning).child("Rate limited"))
                    })
                    .when(snap.offline, |row| {
                        row.child(div().text_xs().text_color(cx.theme().warning).child("Offline"))
                    })
                    .when(snap.debug_mode, |row| {
                        row.child(div().text_xs().text_color(theme::primary_lighter()).child("DEBUG"))
                    }),
            )
            .child(toolbar_divider())
            .child(
                h_flex()
                    .px_2()
                    .gap_1()
                    .items_center()
                    .child(
                        Button::new("active-profile")
                            .ghost()
                            .small()
                            .label(snap.active_profile_name.clone())
                            .disabled(next_profile_id.is_none() || snap.operation_running)
                            .on_click(move |_, _, cx| {
                                let Some(next_id) = next_profile_id.clone() else {
                                    return;
                                };
                                let core = Arc::clone(&profile_state.read(cx).core);
                                core.spawn({
                                    let core = Arc::clone(&core);
                                    async move {
                                        if let Err(error) = profiles::set_active(&core, next_id).await {
                                            log::warn!("set_active failed: {error}");
                                        }
                                    }
                                });
                            }),
                    )
                    .child(
                        Button::new("drawer-profiles")
                            .ghost()
                            .small()
                            .label("Profiles")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_drawer(RightDrawer::Profiles, cx);
                            })),
                    ),
            )
            .child(toolbar_divider())
            .child(
                h_flex()
                    .px_2()
                    .gap_1()
                    .items_center()
                    .child(snap_button)
                    .child(
                        Button::new("drawer-snapshots")
                            .ghost()
                            .small()
                            .label("Snapshots")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_drawer(RightDrawer::Snapshots, cx);
                            })),
                    ),
            )
            .child(toolbar_divider())
            .child(
                h_flex().px_2().items_center().child(
                    Button::new("toggle-overlay")
                        .ghost()
                        .small()
                        .label("Overlay")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(handle) = this.overlay_window.take()
                                && handle.update(cx, |_, window, _| window.remove_window()).is_ok()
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
                h_flex().px_2().items_center().child(
                    Button::new("drawer-group")
                        .ghost()
                        .small()
                        .label(group_label)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_drawer(RightDrawer::Group, cx);
                        })),
                ),
            )
            .child(toolbar_divider())
            .child(
                h_flex()
                    .px_2()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new("drawer-notifs")
                            .ghost()
                            .small()
                            .label(notif_label)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_drawer(RightDrawer::Notifications, cx);
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_secondary())
                            .child(snap.account_name.clone()),
                    )
                    .child(
                        Button::new("sign-out")
                            .ghost()
                            .small()
                            .label("Sign Out")
                            .disabled(snap.operation_running)
                            .on_click(move |_, _, cx| {
                                let core = Arc::clone(&sign_out_state.read(cx).core);
                                core.spawn({
                                    let core = Arc::clone(&core);
                                    async move {
                                        if let Err(error) = auth::sign_out(&core).await {
                                            log::warn!("sign_out failed: {error}");
                                        }
                                    }
                                });
                            }),
                    ),
            )
    }

    fn render_drawer(
        &self,
        notification_items: Vec<(NotificationKind, String, Option<String>, String)>,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        match self.right_drawer {
            RightDrawer::None => None,
            RightDrawer::Profiles => Some(
                drawer_shell(px(640.), "Profiles", cx)
                    .child(div().flex_1().min_h_0().child(self.profiles.clone()))
                    .into_any_element(),
            ),
            RightDrawer::Snapshots => Some(
                drawer_shell(px(420.), "Snapshots", cx)
                    .child(div().flex_1().min_h_0().child(self.snapshots.clone()))
                    .into_any_element(),
            ),
            RightDrawer::Group => Some(
                drawer_shell(px(460.), "Group", cx)
                    .child(div().flex_1().min_h_0().child(self.group.clone()))
                    .into_any_element(),
            ),
            RightDrawer::Notifications => {
                let mut list = v_flex().gap_2();
                if notification_items.is_empty() {
                    list = list.child(
                        div()
                            .text_xs()
                            .text_color(theme::text_secondary())
                            .child("No notifications yet."),
                    );
                } else {
                    for (kind, title, desc, at) in notification_items {
                        let title_color = match kind {
                            NotificationKind::Info => gpui_kit::rgb(0xffffff).into(),
                            NotificationKind::Success => theme::positive(),
                            NotificationKind::Warning => cx.theme().warning,
                            NotificationKind::Error => theme::negative(),
                        };
                        list = list.child(
                            v_flex()
                                .gap_1()
                                .p_2()
                                .rounded_sm()
                                .border_1()
                                .border_color(theme::border_subtle())
                                .child(
                                    h_flex()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_semibold()
                                                .text_color(title_color)
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme::text_secondary())
                                                .child(at),
                                        ),
                                )
                                .when_some(desc, |card, text| {
                                    card.child(
                                        div()
                                            .text_xs()
                                            .text_color(theme::text_secondary())
                                            .child(text),
                                    )
                                }),
                        );
                    }
                }
                Some(
                    drawer_shell(px(340.), "Notifications", cx)
                        .child(
                            div()
                                .id("notifs-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .child(list),
                        )
                        .into_any_element(),
                )
            }
        }
    }
}

impl Render for ShellView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.push_pending_toasts(window, cx);

        let top_bar = self.render_top_bar(cx);
        let support_menu = self.support_open.then(|| self.render_support_menu(cx));

        let login_state = self.app_state.read(cx).ui.slices.session.login;
        if login_state != LoginState::SignedIn {
            return v_flex()
                .size_full()
                .bg(theme::background())
                .child(top_bar)
                .when_some(support_menu, |el, menu| {
                    el.child(h_flex().justify_end().px_4().child(menu))
                })
                .child(div().flex_1().min_h_0().child(login::render(&self.app_state, window, cx)))
                .into_any_element();
        }

        let snap = self.snapshot(cx);
        let sidebar = self.render_sidebar(snap.route, snap.nav_open);
        let toolbar = self.render_toolbar(&snap, cx);
        let route_view = match snap.route {
            Route::NetWorth => {
                div().flex_1().min_h_0().child(self.dashboard.clone()).into_any_element()
            }
            Route::Settings => {
                div().flex_1().min_h_0().child(self.settings.clone()).into_any_element()
            }
        };
        let main_col = v_flex()
            .flex_1()
            .h_full()
            .min_w_0()
            .child(toolbar)
            .when(snap.has_legacy_offer, |col| col.child(self.legacy_import.clone()))
            .child(route_view);
        let drawer_el = self.render_drawer(snap.notification_items, cx);

        v_flex()
            .size_full()
            .bg(theme::background())
            .child(top_bar)
            .when_some(support_menu, |el, menu| {
                el.child(h_flex().justify_end().px_4().child(menu))
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(sidebar)
                    .child(main_col)
                    .when_some(drawer_el, |row, d| row.child(d)),
            )
            .into_any_element()
    }
}

fn toolbar_divider() -> gpui_kit::Div {
    div().h_full().w(px(1.)).bg(theme::toolbar_divider())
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
        .bg(theme::paper())
        .child(div().font_semibold().child(title.to_owned()))
}
