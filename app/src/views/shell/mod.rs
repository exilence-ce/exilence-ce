//! Root GPUI window shell matching original Exilence CE layout:
//! black title strip, collapsible nav drawer, crimson gradient toolbar, and right drawers.

mod dialogs;
mod layout;
mod toasts;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use chrono::{Local, TimeZone as _};
use exilence_core::{auth, diagnostics, github, links, profiles, snapshot};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, Size, StyledExt as _, TitleBar, h_flex, v_flex,
    window_corner_radii,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyWindowHandle, AppContext as _, Context, Entity, InteractiveElement as _,
    IntoElement, ObjectFit, ParentElement as _, Pixels, Render, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, Subscription, Window, canvas, div, img, px, radians, rgb, rgba,
};
use ipc::command::{IssueTemplate, SettingsPatch};
use ipc::links as allowed_links;
use ipc::slices::{LoginState, NotificationKind, UpdateState};
use ipc::{Locale, Message, MessageKey};

use crate::core_call;
use crate::icons::Material;
use crate::state::{AppState, Route};
use crate::theme::{self, ui_px};
use crate::views::dashboard::DashboardView;
use crate::views::dashboard::sparkline::currency_tooltip;
use crate::views::group::GroupView;
use crate::views::legacy_import::LegacyImportView;
use crate::views::login;
use crate::views::overlay;
use crate::views::profiles::{ProfileDialogEvent, ProfilesView};
use crate::views::settings::SettingsView;
use crate::views::snapshots::SnapshotsView;
use crate::views::tour::{self, TourEvent, TourStep, TourView};
use crate::views::widgets::PointerExt as _;
use crate::views::widgets::{OpenTrigger, menu_panel, menu_row, modal_backdrop};
use dialogs::{Dialog, InfoModal};
use layout::{DrawerMotion, GROUP_DRAWER_WIDTH, ShellLayout};
use toasts::ToastsView;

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
    group_drawer: DrawerMotion,
    /// The profile switcher's width as last drawn; its menu is at least as
    /// wide.
    switcher_width: Rc<Cell<Pixels>>,
    dialog: Option<Dialog>,
    tour: Entity<TourView>,
    toasts: Entity<ToastsView>,
    _subscription: Subscription,
    /// What's New after the first tour.
    _tour_events: Subscription,
    /// The Profile dialog closing itself.
    _profile_events: Subscription,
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
        let tour = cx.new(|cx| TourView::new(app_state.clone(), window, cx));
        let _tour_events = cx.subscribe(&tour, |this, _, event: &TourEvent, cx| match event {
            TourEvent::FirstEnded => this.open_info(InfoModal::WhatsNew, cx),
        });
        let _profile_events =
            cx.subscribe(
                &profiles,
                |this, _, event: &ProfileDialogEvent, cx| match event {
                    ProfileDialogEvent::Closed => this.close_dialog(cx),
                },
            );
        let toasts = cx.new(|cx| ToastsView::new(&app_state, cx));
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
            group_drawer: DrawerMotion::default(),
            switcher_width: Rc::default(),
            dialog: None,
            tour,
            toasts,
            _subscription,
            _tour_events,
            _profile_events,
        }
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
        let tour = self.tour.clone();
        let support_popover = Popover::new("support-popover")
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("support-menu-btn")
                    .cursor_pointer()
                    .ghost()
                    .xsmall()
                    .icon(Material::Help),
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
                let tour = tour.clone();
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
                            .cursor_pointer()
                            .ghost()
                            .xsmall()
                            .justify_start()
                            .icon(Material::Redirect)
                            .label(discord_label)
                            .on_click(move |_, window, cx| {
                                let _ = links::open(allowed_links::DISCORD);
                                pop_discord.update(cx, |p, cx| p.dismiss(window, cx));
                            }),
                    )
                    .child(
                        Button::new("sup-whats-new")
                            .cursor_pointer()
                            .ghost()
                            .xsmall()
                            .justify_start()
                            .icon(Material::Star)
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
                                .cursor_pointer()
                                .ghost()
                                .xsmall()
                                .justify_start()
                                .icon(Material::History)
                                .label(tour_label)
                                .on_click(move |_, window, cx| {
                                    pop_tour.update(cx, |p, cx| p.dismiss(window, cx));
                                    tour.update(cx, |tour, cx| tour.start(window, cx));
                                }),
                        )
                    })
                    .child(
                        Button::new("sup-bug")
                            .cursor_pointer()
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
                            .cursor_pointer()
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
                            .cursor_pointer()
                            .ghost()
                            .xsmall()
                            .justify_start()
                            .label(diag_label)
                            .on_click(move |_, window, cx| {
                                let core = Arc::clone(&diag_state.read(cx).core);
                                core_call::fire(
                                    &core,
                                    "exporting diagnostics",
                                    |core| async move { diagnostics::export(&core).await },
                                );
                                pop_diag.update(cx, |p, cx| p.dismiss(window, cx));
                            }),
                    )
                    .child(
                        Button::new("sup-kofi")
                            .cursor_pointer()
                            .ghost()
                            .xsmall()
                            .justify_start()
                            .icon(Material::Favorite)
                            .label(support_label)
                            .text_color(theme::primary_lighter())
                            .on_click(move |_, window, cx| {
                                let _ = links::open(allowed_links::KOFI);
                                pop_kofi.update(cx, |p, cx| p.dismiss(window, cx));
                            }),
                    )
                    .child(
                        Button::new("sup-credits")
                            .cursor_pointer()
                            .ghost()
                            .xsmall()
                            .justify_start()
                            .icon(Material::CardGiftcard)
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
                                                .cursor_pointer()
                                                .primary()
                                                .font_semibold()
                                                .xsmall()
                                                .h(ui_px(23.))
                                                .px_2()
                                                .rounded_sm()
                                                .icon(Material::ArrowUpward)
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
                                    .cursor_pointer()
                                    .ghost()
                                    .xsmall()
                                    .h(ui_px(23.))
                                    .px_2()
                                    .rounded_sm()
                                    .bg(rgb(0xffffff))
                                    .icon(Material::Favorite)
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

    fn render_sidebar(
        &self,
        route: Route,
        nav_open: bool,
        nav_width: f32,
        cx: &gpui_kit::App,
    ) -> gpui_kit::Div {
        let nav_width = ui_px(nav_width);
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
                            .cursor_pointer()
                            .ghost()
                            .with_size(Size::Size(ui_px(32.)))
                            .rounded_full()
                            .icon(if nav_open {
                                Material::ChevronLeft
                            } else {
                                Material::ChevronRight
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
                Route::NetWorth => Material::AttachMoney,
                Route::Settings => Material::Settings,
            };
            let btn = Button::new(("nav", item as usize))
                .cursor_pointer()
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
                            .child(Icon::new(icon).size(ui_px(24.)))
                            .child(label),
                    )
                })
                .when(!nav_open, |b| b.child(Icon::new(icon).size(ui_px(24.))))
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

        // Legacy's standard select: an underlined field with no fill, its
        // caret flipping while the menu is open; the menu opens right under
        // it, at least as wide, its options MUI menu items.
        let tooltip = locale.key(MessageKey::ProfileSwitcher);
        let disabled = busy || profile_items.is_empty();
        let field_width = Rc::clone(&self.switcher_width);
        let menu_width = Rc::clone(&self.switcher_width);
        let switcher = Popover::new("profile-switcher-popover")
            .anchor(Anchor::TopLeft)
            .offset(px(0.))
            .appearance(false)
            .trigger(OpenTrigger::new(move |open| {
                let button = Button::new("profile-switcher-trigger")
                    .ghost()
                    .small()
                    .min_w(ui_px(160.))
                    .max_w(ui_px(240.))
                    .px_0()
                    .bg(rgba(0x00000000))
                    .tooltip(tooltip)
                    .disabled_or_pointer(disabled)
                    .when(open, |b| b.border_b_2().border_color(rgb(0xffffff)))
                    .when(!open, |b| b.border_b_1().border_color(rgba(0xffffffb3)))
                    .rounded_none()
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(div().min_w_0().truncate().child(active_name))
                            .child(
                                Icon::new(Material::ArrowDropDown)
                                    .size(ui_px(24.))
                                    .when(open, |icon| icon.rotate(radians(std::f32::consts::PI))),
                            ),
                    );
                div()
                    .relative()
                    .child(button)
                    // Measures the field for the menu's width.
                    .child(
                        canvas(
                            move |bounds, _, _| field_width.set(bounds.size.width),
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .into_any_element()
            }))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                menu_panel()
                    .min_w(menu_width.get().max(ui_px(160.)))
                    .children(profile_items.iter().enumerate().map(|(idx, (id, name))| {
                        let is_active = active_id.as_deref() == Some(id.as_str());
                        let id = id.clone();
                        let state = switch_state.clone();
                        let popover = popover.clone();
                        menu_row(("profile-opt", idx), is_active)
                            .child(name.clone())
                            .on_click(move |_, window, cx| {
                                let core = Arc::clone(&state.read(cx).core);
                                let id = id.clone();
                                core_call::fire(&core, "set_active", |core| async move {
                                    profiles::set_active(&core, id).await
                                });
                                popover.update(cx, |p, cx| p.dismiss(window, cx));
                            })
                    }))
            });

        let remove_id = snap.active_profile_id.clone();
        let remove_control: gpui_kit::AnyElement = if can_remove {
            Popover::new("remove-profile-popover")
                .anchor(Anchor::TopRight)
                .trigger(
                    Button::new("remove-profile-btn")
                        .cursor_pointer()
                        .ghost()
                        .with_size(ribbon_size())
                        .rounded_full()
                        .icon(Material::Delete)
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
                                        .cursor_pointer()
                                        .ghost()
                                        .xsmall()
                                        .label(cancel_label.clone())
                                        .on_click(move |_, window, cx| {
                                            pop_cancel.update(cx, |p, cx| p.dismiss(window, cx));
                                        }),
                                )
                                .child(
                                    Button::new("confirm-remove-profile")
                                        .cursor_pointer()
                                        .danger()
                                        .xsmall()
                                        .label(confirm_label.clone())
                                        .on_click(move |_, window, cx| {
                                            if let Some(id) = id.clone() {
                                                let core = Arc::clone(&state.read(cx).core);
                                                core_call::fire(
                                                    &core,
                                                    "removing the profile",
                                                    |core| async move {
                                                        profiles::remove(&core, id).await
                                                    },
                                                );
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
                .with_size(ribbon_size())
                .rounded_full()
                .icon(Material::Delete)
                .tooltip(remove_label)
                .disabled_or_pointer(true)
                .into_any_element()
        };

        h_flex()
            .px_2()
            .gap_1()
            .items_center()
            .child(
                Button::new("edit-profile-btn")
                    .ghost()
                    .with_size(ribbon_size())
                    .rounded_full()
                    .icon(Material::Settings)
                    .tooltip(edit_label)
                    .disabled_or_pointer(busy || snap.active_profile_id.is_none())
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
                            this.open_dialog(Dialog::Profile, cx);
                        }
                    })),
            )
            .child(switcher)
            .child(
                Button::new("add-profile-btn")
                    .ghost()
                    .with_size(ribbon_size())
                    .rounded_full()
                    .icon(Material::Add)
                    .tooltip(create_label)
                    .disabled_or_pointer(busy)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.profiles.update(cx, |p, cx| p.open_create(window, cx));
                        this.open_dialog(Dialog::Profile, cx);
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
                    .font_semibold()
                    .border_1()
                    .border_color(rgba(0xffffff33))
                    .icon(Material::Update)
                    .when(with_label, |button| {
                        button.px_3().label(take_label.to_uppercase())
                    })
                    .tooltip(take_label)
                    .disabled_or_pointer(!can_snapshot)
                    .on_click(move |_, _, cx| {
                        let core = Arc::clone(&snap_state.read(cx).core);
                        core_call::fire(&core, "starting a snapshot", |core| async move {
                            snapshot::start(&core).await
                        });
                    }),
            )
            .child(
                Button::new("cancel-snapshot")
                    .ghost()
                    .with_size(ribbon_size())
                    .rounded_full()
                    .icon(Material::Cancel)
                    .tooltip(locale.key(MessageKey::SnapshotCancel))
                    .disabled_or_pointer(!snap.snapshot_running || snap.snapshot_saving)
                    .on_click(move |_, _, cx| {
                        let core = Arc::clone(&cancel_state.read(cx).core);
                        snapshot::cancel(&core);
                    }),
            )
            .child(
                Button::new("drawer-snapshots")
                    .ghost()
                    .with_size(ribbon_size())
                    .rounded_full()
                    .icon(Material::DeleteSweep)
                    .tooltip(locale.key(MessageKey::SnapshotsRemove))
                    .disabled_or_pointer(
                        snap.snapshot_running
                            || snap.operation_running
                            || snap.active_profile_id.is_none()
                            || snap.snapshot_count == 0,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_dialog(Dialog::RemoveSnapshots, cx);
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
                    .cursor_pointer()
                    .ghost()
                    .with_size(ribbon_size())
                    .rounded_full()
                    .icon(Material::Bell)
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
                    .cursor_pointer()
                    .ghost()
                    .with_size(ribbon_size())
                    .rounded_full()
                    .icon(Material::AccountCircle)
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
                                        core_call::fire(&core, "sign_out", |core| async move {
                                            auth::sign_out(&core).await
                                        });
                                        popover.update(cx, |p, cx| p.dismiss(window, cx));
                                    })
                            })
                            .child(Icon::new(Material::Logout).size(ui_px(14.)))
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
        layout: &ShellLayout,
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
                    .when(layout.divine_rate, |row| {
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
                    .when(layout.mirror_rate, |row| {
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
                                .child(Icon::new(Material::Warning).size(ui_px(13.)))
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
                                .child(Icon::new(Material::Warning).size(ui_px(13.)))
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
                self.render_snapshot_controls(snap, layout.snapshot_label, cx)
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
                            .cursor_pointer()
                            .ghost()
                            .with_size(ribbon_size())
                            .rounded_full()
                            .icon(Material::AddToPhotos)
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
                            .cursor_pointer()
                            .ghost()
                            .with_size(ribbon_size())
                            .rounded_full()
                            .icon(Material::Group)
                            .tooltip(group_label)
                            .when(in_group, |btn| btn.text_color(theme::primary_lighter()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.group_drawer.toggle();
                                if this.group_drawer.is_open()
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
}

impl Render for ShellView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let top_bar = self.render_top_bar(cx);
        let radii = window_corner_radii(window, cx);
        let root = v_flex()
            .relative()
            .size_full()
            .overflow_hidden()
            .rounded_tl(radii.top_left)
            .rounded_tr(radii.top_right)
            .rounded_bl(radii.bottom_left)
            .rounded_br(radii.bottom_right)
            .bg(theme::background())
            .child(top_bar);

        let login_state = self.app_state.read(cx).ui.slices.session.login;
        if login_state != LoginState::SignedIn {
            let dialog = self.render_dialog(false, window, cx);
            return root
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(login::render(&self.app_state, window, cx)),
                )
                .children(dialog)
                .child(self.tour.clone())
                .child(self.toasts.clone())
                .into_any_element();
        }

        let snap = self.snapshot(cx);
        if self.group_drawer.advance(Instant::now()) {
            window.request_animation_frame();
        }
        let layout = ShellLayout::new(
            theme::unscaled(window.viewport_size().width),
            snap.nav_open,
            self.group_drawer.width(),
        );
        let sidebar = self
            .render_sidebar(snap.route, snap.nav_open, layout.nav_width, cx)
            .rounded_bl(radii.bottom_left);
        let toolbar = self.render_toolbar(&snap, &layout, cx);
        let route_view = div().flex_1().min_h_0().child(match snap.route {
            Route::NetWorth => self.dashboard.clone().into_any_element(),
            Route::Settings => self.settings.clone().into_any_element(),
        });
        let group_title = self.app_state.read(cx).locale.key(MessageKey::GroupOpen);
        let group_drawer = self.group_drawer.is_shown().then(|| {
            div()
                .w(ui_px(self.group_drawer.width()))
                .h_full()
                .overflow_hidden()
                .flex_shrink_0()
                .child(
                    drawer_shell(ui_px(GROUP_DRAWER_WIDTH), &group_title, cx)
                        .child(div().flex_1().min_h_0().child(self.group.clone())),
                )
        });
        let (pushed_group, covering_group) = if layout.group_pushes {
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
        let dialog = self.render_dialog(true, window, cx);

        root.child(
            h_flex()
                .flex_1()
                .min_h_0()
                .child(sidebar)
                .child(main_col)
                .when_some(pushed_group, |row, d| row.child(d)),
        )
        .children(dialog)
        .when(snap.has_legacy_offer, |root| {
            root.child(modal_backdrop("legacy-modal-backdrop").child(self.legacy_import.clone()))
        })
        .child(self.tour.clone())
        .child(self.toasts.clone())
        .into_any_element()
    }
}

/// A toolbar icon button's size: 28 px round, its icon 21 px (legacy's
/// 20 px icons).
fn ribbon_size() -> Size {
    Size::Size(ui_px(28.))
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

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, point};

    use super::dialogs::InfoText;
    use super::*;
    use crate::test_support::{app_state, test_core};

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

    #[gpui::test]
    fn f2_f19_a_click_beside_closes_credits_but_not_the_profile_dialog(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let test = test_core();
        let state = app_state(cx, &test.core);
        state.update(cx, |state, cx| {
            state.ui.slices.session.login = LoginState::SignedIn;
            state.ui.slices.settings.tour_completed = true;
            cx.notify();
        });
        let shown = state.clone();
        let (shell, cx) = cx.add_window_view(|window, cx| ShellView::new(shown, window, cx));
        let beside = point(px(5.), px(400.));
        let open = |cx: &mut gpui::VisualTestContext| {
            shell.read_with(cx, |shell, _| match shell.dialog {
                Some(Dialog::Profile) => "profile",
                Some(Dialog::Info(..)) => "info",
                Some(Dialog::RemoveSnapshots) => "snapshots",
                None => "none",
            })
        };

        shell.update(cx, |shell, cx| shell.open_dialog(Dialog::Profile, cx));
        cx.run_until_parked();
        cx.simulate_click(beside, Modifiers::none());
        assert_eq!(open(cx), "profile");
        shell.update(cx, |shell, cx| {
            shell.profiles.update(cx, ProfilesView::close)
        });
        assert_eq!(open(cx), "none", "Cancel closes it");

        shell.update(cx, |shell, cx| {
            shell.open_dialog(Dialog::Info(InfoModal::Credits, InfoText::Unavailable), cx);
        });
        cx.run_until_parked();
        cx.simulate_click(beside, Modifiers::none());
        assert_eq!(open(cx), "none");
    }
}
