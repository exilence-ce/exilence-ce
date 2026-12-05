//! Settings view built with `gpui_kit::component::setting`.

use std::sync::Arc;

use exilence_core::{diagnostics, github, legacy_import, reset};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::group_box::GroupBoxVariant;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::setting::{
    NumberFieldOptions, SettingField, SettingGroup, SettingItem, SettingPage, SettingSection,
    Settings,
};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState, SliderValue};
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, App, AppContext as _, AsyncApp, Context, Entity, InteractiveElement as _, IntoElement,
    ObjectFit, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, Subscription, WeakEntity, Window, div, img, px, rgb, rgba,
};
use ipc::command::{IssueTemplate, SettingsPatch};
use ipc::slices::{Currency, ExitAction, ReleaseChannel};

use crate::smooth_scroll;
use crate::state::AppState;
use crate::theme;
use crate::views::dashboard::{CHAOS_ORB_ICON, DIVINE_ORB_ICON};
use crate::views::prices::PricesView;

const EXALTED_ORB_ICON: &str =
    "https://web.poecdn.com/image/Art/2DItems/Currency/CurrencyAddModToRare.png";

fn exit_action_key(action: ExitAction) -> &'static str {
    match action {
        ExitAction::MinimizeToTray => "tray",
        ExitAction::Exit => "exit",
    }
}

fn exit_action_from_key(key: &str) -> ExitAction {
    match key {
        "exit" => ExitAction::Exit,
        _ => ExitAction::MinimizeToTray,
    }
}

fn currency_meta(currency: Currency, divine_icon: Option<&str>) -> (&'static str, String) {
    match currency {
        Currency::Chaos => ("Chaos", CHAOS_ORB_ICON.to_owned()),
        Currency::Exalted => ("Exalted", EXALTED_ORB_ICON.to_owned()),
        Currency::Divine => (
            "Divine",
            divine_icon
                .filter(|url| !url.is_empty())
                .unwrap_or(DIVINE_ORB_ICON)
                .to_owned(),
        ),
    }
}

fn update_settings_patch(app_state: &Entity<AppState>, cx: &App, patch: SettingsPatch) {
    app_state.read(cx).update_settings(patch);
}

fn group_header(title: &'static str, description: Option<&'static str>) -> SettingItem {
    SettingItem::render(move |_, _, _| {
        v_flex()
            .w_full()
            .gap_0p5()
            .pb_2()
            .border_b_1()
            .border_color(theme::border_subtle())
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(theme::text_secondary())
                    .child(title.to_uppercase()),
            )
            .when_some(description, |col, desc| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(theme::text_secondary())
                        .child(desc),
                )
            })
    })
    .keywords([title])
}

/// Application settings view with searchable sidebar and grouped setting pages.
pub struct SettingsView {
    app_state: Entity<AppState>,
    prices_view: Entity<PricesView>,
    opacity_slider: Entity<SliderState>,
    reset_armed: bool,
    resetting: bool,
    error: Option<String>,
    _subscription: Subscription,
    _opacity_sub: Subscription,
}

impl SettingsView {
    /// Creates `SettingsView` seeded from `app_state.ui.slices.settings`.
    pub fn new(app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let prices_view = cx.new(|cx| PricesView::new(app_state.clone(), window, cx));
        let opacity_slider = cx.new(|_| {
            SliderState::new()
                .min(10.0)
                .max(100.0)
                .step(5.0)
                .default_value(f32::from(theme::glass_opacity_pct()))
        });
        let opacity_state = app_state.clone();
        let _opacity_sub = cx.subscribe(&opacity_slider, move |_, _, ev: &SliderEvent, cx| {
            let SliderEvent::Change(SliderValue::Single(val)) = ev else {
                return;
            };
            let pct = val.round().clamp(10.0, 100.0) as u8;
            if pct != theme::glass_opacity_pct() {
                theme::set_glass_opacity_pct(pct);
                if theme::current() == theme::AppTheme::ModernDark {
                    theme::apply(theme::AppTheme::ModernDark, None, cx);
                }
                let data_dir = opacity_state.read(cx).core.data_dir.clone();
                theme::save_current_prefs(&data_dir);
                cx.notify();
            }
        });
        let _subscription = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            prices_view,
            opacity_slider,
            reset_armed: false,
            resetting: false,
            error: None,
            _subscription,
            _opacity_sub,
        }
    }

    fn reset_data(&mut self, cx: &mut Context<Self>) {
        self.resetting = true;
        let core = Arc::clone(&self.app_state.read(cx).core);
        let (tx, rx) = tokio::sync::oneshot::channel();
        core.spawn({
            let core = Arc::clone(&core);
            async move {
                let data_dir = core.data_dir.clone();
                let res = reset::prepare(&core, &data_dir).await;
                let _ = tx.send(res);
            }
        });
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Ok(res) = rx.await else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                view.resetting = false;
                match res {
                    Ok(()) => {
                        if let Err(error) = crate::restart::this_app()
                            .and_then(|app| crate::restart::after_exit(&app))
                        {
                            log::warn!("cannot restart after Reset data: {error}");
                        }
                        cx.quit();
                    }
                    Err(err) => {
                        view.error = Some(view.app_state.read(cx).locale.text(&err.message()));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn general_page(&self, cx: &App) -> SettingPage {
        let s_auto = self.app_state.clone();
        let s_min = self.app_state.clone();
        let s_exit = self.app_state.clone();
        let s_channel = self.app_state.clone();
        let channel_choice = self.app_state.read(cx).ui.slices.update.channel_choice;
        let s_low_conf = self.app_state.clone();
        let s_price_thresh = self.app_state.clone();
        let s_exempt = self.app_state.clone();
        let s_total_thresh = self.app_state.clone();

        let mut page = SettingPage::new("General")
            .icon(IconName::Settings)
            .description("Configure automatic snapshots, window behavior, and pricing thresholds.")
            .group(
                SettingGroup::new()
                    .item(group_header(
                        "Snapshots",
                        Some("Control how often Exilence captures your stash."),
                    ))
                    .item(
                        SettingItem::new(
                            "Auto Snapshot",
                            SettingField::switch(
                                {
                                    let st = s_auto.clone();
                                    move |cx| st.read(cx).ui.slices.settings.auto_snapshot
                                },
                                move |checked, cx| {
                                    update_settings_patch(
                                        &s_auto,
                                        cx,
                                        SettingsPatch {
                                            auto_snapshot: Some(checked),
                                            ..SettingsPatch::default()
                                        },
                                    );
                                },
                            )
                            .default_value(false),
                        )
                        .description("Automatically capture snapshots on a schedule."),
                    )
                    .item(
                        SettingItem::new(
                            "Snapshot Interval",
                            SettingField::number_input(
                                NumberFieldOptions {
                                    min: 5.0,
                                    max: 1000.0,
                                    step: 5.0,
                                },
                                {
                                    let st = s_min.clone();
                                    move |cx| {
                                        f64::from(
                                            st.read(cx).ui.slices.settings.auto_snapshot_minutes,
                                        )
                                    }
                                },
                                move |val, cx| {
                                    let minutes = val.round().clamp(5.0, 1000.0) as u32;
                                    update_settings_patch(
                                        &s_min,
                                        cx,
                                        SettingsPatch {
                                            auto_snapshot_minutes: Some(minutes),
                                            ..SettingsPatch::default()
                                        },
                                    );
                                },
                            )
                            .default_value(20.0),
                        )
                        .description("Minutes between automatic snapshots (5–1000)."),
                    ),
            )
            .group(
                SettingGroup::new().item(group_header("Window", None)).item(
                    SettingItem::new(
                        "Close Button Behavior",
                        SettingField::dropdown(
                            vec![
                                ("tray".into(), "Minimize to tray".into()),
                                ("exit".into(), "Exit app".into()),
                            ],
                            {
                                let st = s_exit.clone();
                                move |cx| {
                                    exit_action_key(st.read(cx).ui.slices.settings.exit_action)
                                        .into()
                                }
                            },
                            move |val: SharedString, cx| {
                                update_settings_patch(
                                    &s_exit,
                                    cx,
                                    SettingsPatch {
                                        exit_action: Some(exit_action_from_key(val.as_ref())),
                                        ..SettingsPatch::default()
                                    },
                                );
                            },
                        )
                        .default_value(SharedString::from("tray")),
                    )
                    .description(
                        "Choose whether closing the window hides to the system tray or exits.",
                    ),
                ),
            );
        if channel_choice {
            page = page.group(
                SettingGroup::new()
                    .item(group_header("Updates", None))
                    .item(
                    SettingItem::new(
                        "Release Channel",
                        SettingField::dropdown(
                            vec![
                                ("latest".into(), "Latest Stable".into()),
                                ("beta".into(), "Beta".into()),
                            ],
                            {
                                let st = s_channel.clone();
                                move |cx| match st.read(cx).ui.slices.settings.release_channel {
                                    ReleaseChannel::Latest => "latest".into(),
                                    ReleaseChannel::Beta => "beta".into(),
                                }
                            },
                            move |val: SharedString, cx| {
                                let release_channel = match val.as_ref() {
                                    "beta" => ReleaseChannel::Beta,
                                    _ => ReleaseChannel::Latest,
                                };
                                update_settings_patch(
                                    &s_channel,
                                    cx,
                                    SettingsPatch {
                                        release_channel: Some(release_channel),
                                        ..SettingsPatch::default()
                                    },
                                );
                            },
                        )
                        .default_value(SharedString::from("latest")),
                    )
                    .description(
                        "Choose stable releases or early beta builds. Takes effect after restart.",
                    ),
                ),
            );
        }
        page
            .group(
                SettingGroup::new()
                    .item(group_header(
                        "Pricing",
                        Some("Filter low-value items and low-confidence market listings."),
                    ))
                    .item(
                        SettingItem::new(
                            "Low-Confidence Pricing",
                            SettingField::switch(
                                {
                                    let st = s_low_conf.clone();
                                    move |cx| st.read(cx).ui.slices.settings.low_confidence_pricing
                                },
                                move |checked, cx| {
                                    update_settings_patch(
                                        &s_low_conf,
                                        cx,
                                        SettingsPatch {
                                            low_confidence_pricing: Some(checked),
                                            ..SettingsPatch::default()
                                        },
                                    );
                                },
                            )
                            .default_value(false),
                        )
                        .description("Include items with few poe.ninja listings."),
                    )
                    .item(
                        SettingItem::new(
                            "Item Price Threshold",
                            SettingField::number_input(
                                NumberFieldOptions {
                                    min: 0.0,
                                    max: 100.0,
                                    step: 0.5,
                                },
                                {
                                    let st = s_price_thresh.clone();
                                    move |cx| st.read(cx).ui.slices.settings.price_threshold
                                },
                                move |val, cx| {
                                    update_settings_patch(
                                        &s_price_thresh,
                                        cx,
                                        SettingsPatch {
                                            price_threshold: Some(val.clamp(0.0, 100.0)),
                                            ..SettingsPatch::default()
                                        },
                                    );
                                },
                            )
                            .default_value(0.0),
                        )
                        .description(
                            "Ignore individual items worth less than this amount (0–100 c).",
                        ),
                    )
                    .item(
                        SettingItem::new(
                            "Exempt Lifeforce & Rogue's Markers",
                            SettingField::switch(
                                {
                                    let st = s_exempt.clone();
                                    move |cx| {
                                        st.read(cx).ui.slices.settings.exempt_lifeforce_and_markers
                                    }
                                },
                                move |checked, cx| {
                                    update_settings_patch(
                                        &s_exempt,
                                        cx,
                                        SettingsPatch {
                                            exempt_lifeforce_and_markers: Some(checked),
                                            ..SettingsPatch::default()
                                        },
                                    );
                                },
                            )
                            .default_value(false),
                        )
                        .description(
                            "Always include Harvest Lifeforce and Rogue's Markers regardless of item threshold.",
                        ),
                    )
                    .item(
                        SettingItem::new(
                            "Total Price Threshold",
                            SettingField::number_input(
                                NumberFieldOptions {
                                    min: 0.0,
                                    max: 5000.0,
                                    step: 5.0,
                                },
                                {
                                    let st = s_total_thresh.clone();
                                    move |cx| st.read(cx).ui.slices.settings.total_price_threshold
                                },
                                move |val, cx| {
                                    update_settings_patch(
                                        &s_total_thresh,
                                        cx,
                                        SettingsPatch {
                                            total_price_threshold: Some(val.clamp(0.0, 5000.0)),
                                            ..SettingsPatch::default()
                                        },
                                    );
                                },
                            )
                            .default_value(0.0),
                        )
                        .description(
                            "Ignore stacks with total value below this amount (0–5000 c).",
                        ),
                    ),
            )
    }

    fn interface_page(&self, cx: &Context<Self>) -> SettingPage {
        let s_curr = self.app_state.clone();
        let view_theme = cx.entity();
        let view_opacity = cx.entity();
        let opacity_slider = self.opacity_slider.clone();

        let theme_dir = self.app_state.read(cx).core.data_dir.clone();
        let mut appearance = SettingGroup::new()
            .item(group_header("Appearance", None))
            .item(
                SettingItem::new(
                    "Theme",
                    SettingField::render({
                        let theme_dir = theme_dir.clone();
                        move |_, _, _| {
                            let active = theme::current();
                            let v1 = view_theme.clone();
                            let v2 = view_theme.clone();
                            let dir1 = theme_dir.clone();
                            let dir2 = theme_dir.clone();
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child({
                                    let btn = Button::new("theme-dark")
                                        .small()
                                        .label("Exilence Dark")
                                        .on_click(move |_, window, cx| {
                                            theme::apply(
                                                theme::AppTheme::ExilenceDark,
                                                Some(window),
                                                cx,
                                            );
                                            theme::save_current_prefs(&dir1);
                                            v1.update(cx, |_, cx| cx.notify());
                                        });
                                    if active == theme::AppTheme::ExilenceDark {
                                        btn.primary()
                                    } else {
                                        btn.outline()
                                    }
                                })
                                .child({
                                    let btn = Button::new("theme-modern-dark")
                                        .small()
                                        .label("Modern Dark")
                                        .on_click(move |_, window, cx| {
                                            theme::apply(
                                                theme::AppTheme::ModernDark,
                                                Some(window),
                                                cx,
                                            );
                                            theme::save_current_prefs(&dir2);
                                            v2.update(cx, |_, cx| cx.notify());
                                        });
                                    if active == theme::AppTheme::ModernDark {
                                        btn.primary()
                                    } else {
                                        btn.outline()
                                    }
                                })
                        }
                    })
                    .on_reset(
                        |_| theme::current() != theme::AppTheme::ExilenceDark,
                        {
                            let data_dir = self.app_state.read(cx).core.data_dir.clone();
                            move |window, cx| {
                                theme::apply(theme::AppTheme::ExilenceDark, Some(window), cx);
                                theme::save_current_prefs(&data_dir);
                            }
                        },
                    ),
                )
                .description("Switch between classic Exilence Dark and translucent Modern Dark."),
            );

        if theme::current() == theme::AppTheme::ModernDark {
            let view_accent = cx.entity();
            let view_accent_reset = cx.entity();
            appearance = appearance.item(
                SettingItem::new(
                    "Accent Color",
                    SettingField::render({
                        let accent_dir = theme_dir.clone();
                        move |_, _, _| {
                            let active_accent = theme::accent();
                            let mut row = h_flex().gap_2().items_center();
                            for swatch_accent in theme::AccentColor::ALL {
                                let selected = swatch_accent == active_accent;
                                let v = view_accent.clone();
                                let dir = accent_dir.clone();
                                row = row.child(
                                    div()
                                        .id(("accent-swatch", swatch_accent as usize))
                                        .w(px(24.))
                                        .h(px(24.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded_full()
                                        .border_2()
                                        .border_color(if selected {
                                            rgb(0xdedede)
                                        } else {
                                            rgba(0x00000000)
                                        })
                                        .cursor_pointer()
                                        .hover(|s| s.border_color(rgba(0xffffff55)))
                                        .tooltip(move |window, cx| {
                                            gpui_kit::component::tooltip::Tooltip::new(
                                                swatch_accent.name(),
                                            )
                                            .build(window, cx)
                                        })
                                        .on_click(move |_, window, cx| {
                                            theme::set_accent(swatch_accent);
                                            theme::apply(
                                                theme::AppTheme::ModernDark,
                                                Some(window),
                                                cx,
                                            );
                                            theme::save_current_prefs(&dir);
                                            v.update(cx, |_, cx| cx.notify());
                                        })
                                        .child(
                                            div()
                                                .w(px(16.))
                                                .h(px(16.))
                                                .rounded_full()
                                                .bg(swatch_accent.swatch()),
                                        ),
                                );
                            }
                            row
                        }
                    })
                    .on_reset(
                        |_| theme::accent() != theme::AccentColor::Pink,
                        {
                            let data_dir = self.app_state.read(cx).core.data_dir.clone();
                            move |window, cx| {
                                theme::set_accent(theme::AccentColor::Pink);
                                theme::apply(theme::AppTheme::ModernDark, Some(window), cx);
                                theme::save_current_prefs(&data_dir);
                                view_accent_reset.update(cx, |_, cx| cx.notify());
                            }
                        },
                    ),
                )
                .description("Highlight color for buttons, switches, and active navigation."),
            );
        }

        if theme::current() == theme::AppTheme::ModernDark && theme::GLASS_PLATFORM {
            let slider_for_reset = opacity_slider.clone();
            appearance = appearance.item(
                SettingItem::new(
                    "Glass Opacity",
                    SettingField::render(move |_, _, _| {
                        let pct = theme::glass_opacity_pct();
                        h_flex()
                            .gap_3()
                            .items_center()
                            .child(div().w(px(180.)).child(Slider::new(&opacity_slider)))
                            .child(
                                div()
                                    .w(px(40.))
                                    .text_sm()
                                    .text_color(theme::text_secondary())
                                    .child(format!("{pct}%")),
                            )
                    })
                    .on_reset(
                        |_| theme::glass_opacity_pct() != theme::DEFAULT_GLASS_OPACITY_PCT,
                        {
                            let data_dir = self.app_state.read(cx).core.data_dir.clone();
                            move |window, cx| {
                                theme::set_glass_opacity_pct(theme::DEFAULT_GLASS_OPACITY_PCT);
                                slider_for_reset.update(cx, |slider, cx| {
                                    slider.set_value(
                                        SliderValue::Single(f32::from(
                                            theme::DEFAULT_GLASS_OPACITY_PCT,
                                        )),
                                        window,
                                        cx,
                                    );
                                });
                                if theme::current() == theme::AppTheme::ModernDark {
                                    theme::apply(theme::AppTheme::ModernDark, Some(window), cx);
                                }
                                theme::save_current_prefs(&data_dir);
                                view_opacity.update(cx, |_, cx| cx.notify());
                            }
                        },
                    ),
                )
                .description("Adjust backdrop translucency for Modern Dark."),
            );
        }

        let smooth_dir = self.app_state.read(cx).core.data_dir.clone();
        appearance = appearance.item(
            SettingItem::new(
                "Smooth Scrolling",
                SettingField::switch(
                    |_| smooth_scroll::is_enabled(),
                    move |checked, _| {
                        smooth_scroll::set_enabled(checked);
                        theme::save_current_prefs(&smooth_dir);
                    },
                )
                .default_value(true),
            )
            .description("Interpolate mouse wheel scrolling in item and price tables."),
        );

        SettingPage::new("Interface")
            .icon(IconName::Palette)
            .description("Customize currency display, theme, transparency, and scrolling.")
            .group(
                SettingGroup::new()
                    .item(group_header("Currency", None))
                    .item(
                        SettingItem::new(
                            "Display Currency",
                            SettingField::render({
                                let st = s_curr.clone();
                                move |_, _, cx| {
                                    let (active_curr, divine_icon) = {
                                        let guard = st.read(cx);
                                        (
                                            guard.ui.slices.settings.currency,
                                            guard.ui.slices.prices.divine_icon.clone(),
                                        )
                                    };
                                    let (active_label, active_icon) =
                                        currency_meta(active_curr, divine_icon.as_deref());
                                    let pop_state = st.clone();
                                    Popover::new("settings-currency-pop")
                                        .anchor(Anchor::TopRight)
                                        .trigger(
                                            Button::new("settings-currency-btn")
                                                .outline()
                                                .small()
                                                .min_w(px(128.))
                                                .dropdown_caret(true)
                                                .child(
                                                    h_flex()
                                                        .gap_2()
                                                        .items_center()
                                                        .child(
                                                            img(active_icon)
                                                                .size(px(16.))
                                                                .object_fit(ObjectFit::Contain),
                                                        )
                                                        .child(active_label),
                                                ),
                                        )
                                        .content(move |_, _, cx| {
                                            let mut menu = v_flex().min_w(px(140.)).gap_1();
                                            for curr in [
                                                Currency::Chaos,
                                                Currency::Exalted,
                                                Currency::Divine,
                                            ] {
                                                let (label, icon_url) =
                                                    currency_meta(curr, divine_icon.as_deref());
                                                let selected = curr == active_curr;
                                                let click_state = pop_state.clone();
                                                let pop = cx.entity();
                                                menu = menu.child(
                                                    h_flex()
                                                        .id(("settings-curr-opt", curr as usize))
                                                        .gap_2()
                                                        .px_2()
                                                        .py_1p5()
                                                        .rounded_sm()
                                                        .items_center()
                                                        .justify_between()
                                                        .cursor_pointer()
                                                        .text_sm()
                                                        .when(selected, |row| {
                                                            row.bg(theme::nav_active_bg())
                                                        })
                                                        .hover(|s| s.bg(theme::nav_active_bg()))
                                                        .child(
                                                            h_flex()
                                                                .gap_2()
                                                                .items_center()
                                                                .child(
                                                                    img(icon_url)
                                                                        .size(px(16.))
                                                                        .object_fit(
                                                                            ObjectFit::Contain,
                                                                        ),
                                                                )
                                                                .child(label),
                                                        )
                                                        .when(selected, |row| {
                                                            row.child(
                                                                Icon::new(IconName::Check)
                                                                    .size(px(14.)),
                                                            )
                                                        })
                                                        .on_click(move |_, window, cx| {
                                                            update_settings_patch(
                                                                &click_state,
                                                                cx,
                                                                SettingsPatch {
                                                                    currency: Some(curr),
                                                                    ..SettingsPatch::default()
                                                                },
                                                            );
                                                            pop.update(cx, |s, cx| {
                                                                s.dismiss(window, cx)
                                                            });
                                                        }),
                                                );
                                            }
                                            menu
                                        })
                                }
                            })
                            .on_reset(
                                {
                                    let st = s_curr.clone();
                                    move |cx| {
                                        st.read(cx).ui.slices.settings.currency != Currency::Chaos
                                    }
                                },
                                move |_, cx| {
                                    update_settings_patch(
                                        &s_curr,
                                        cx,
                                        SettingsPatch {
                                            currency: Some(Currency::Chaos),
                                            ..SettingsPatch::default()
                                        },
                                    );
                                },
                            ),
                        )
                        .description("Currency unit used for net worth, charts, and item totals."),
                    ),
            )
            .group(appearance)
    }

    fn prices_page(&self, window: &Window) -> SettingPage {
        let prices_view = self.prices_view.clone();
        let height = (f32::from(window.viewport_size().height) - 210.0).max(380.0);
        SettingPage::new("Prices")
            .icon(IconName::CircleDollarSign)
            .resettable(false)
            .description("Browse poe.ninja prices and configure custom item overrides.")
            .group(
                SettingGroup::new().variant(GroupBoxVariant::Normal).item(
                    SettingItem::render(move |_, _, _| {
                        div().w_full().h(px(height)).child(prices_view.clone())
                    })
                    .keywords([
                        "prices",
                        "poe.ninja",
                        "custom",
                        "override",
                        "league",
                    ]),
                ),
            )
    }

    fn advanced_page(&self, cx: &Context<Self>) -> SettingPage {
        let debug_state = self.app_state.clone();
        let export_state = self.app_state.clone();
        let log_dir_state = self.app_state.clone();
        let legacy_state = self.app_state.clone();
        let bug_state = self.app_state.clone();
        let feature_state = self.app_state.clone();
        let view_reset = cx.entity();
        let reset_armed = self.reset_armed;
        let resetting = self.resetting;
        let error = self.error.clone();

        SettingPage::new("Advanced")
            .icon(IconName::Wrench)
            .description("Diagnostics, logs, legacy data import, feedback, and reset.")
            .group(
                SettingGroup::new()
                    .item(group_header("Diagnostics", None))
                    .item(
                        SettingItem::new(
                            "Debug Mode",
                            SettingField::switch(
                                {
                                    let st = debug_state.clone();
                                    move |cx| st.read(cx).ui.slices.status.debug_mode
                                },
                                move |checked, cx| {
                                    update_settings_patch(
                                        &debug_state,
                                        cx,
                                        SettingsPatch {
                                            debug_mode: Some(checked),
                                            ..SettingsPatch::default()
                                        },
                                    );
                                },
                            )
                            .default_value(false),
                        )
                        .description("Write verbose diagnostic logs to disk."),
                    )
                    .item(
                        SettingItem::new(
                            "Diagnostics Bundle",
                            SettingField::render(move |_, _, _| {
                                let st = export_state.clone();
                                Button::new("export-diag")
                                    .outline()
                                    .small()
                                    .label("Export Diagnostics")
                                    .on_click(move |_, _, cx| {
                                        let core = Arc::clone(&st.read(cx).core);
                                        core.spawn({
                                            let core = Arc::clone(&core);
                                            async move {
                                                let _ = diagnostics::export(&core).await;
                                            }
                                        });
                                    })
                            }),
                        )
                        .description("Export an anonymized diagnostics zip for troubleshooting."),
                    )
                    .item(
                        SettingItem::new(
                            "Log Folder",
                            SettingField::render(move |_, _, _| {
                                let st = log_dir_state.clone();
                                Button::new("open-logs")
                                    .outline()
                                    .small()
                                    .label("Open Log Folder")
                                    .on_click(move |_, _, cx| {
                                        let core = Arc::clone(&st.read(cx).core);
                                        let _ = diagnostics::open_log_folder(&core);
                                    })
                            }),
                        )
                        .description("Open the directory containing application log files."),
                    ),
            )
            .group(
                SettingGroup::new()
                    .item(group_header("Data & Migration", None))
                    .item(
                        SettingItem::new(
                            "Import from Exilence CE",
                            SettingField::render(move |_, _, _| {
                                let st = legacy_state.clone();
                                Button::new("scan-legacy")
                                    .outline()
                                    .small()
                                    .label("Scan & Import")
                                    .on_click(move |_, _, cx| {
                                        let core = Arc::clone(&st.read(cx).core);
                                        core.spawn({
                                            let core = Arc::clone(&core);
                                            async move {
                                                let _ = legacy_import::scan_command(&core).await;
                                            }
                                        });
                                    })
                            }),
                        )
                        .description("Scan for and import profiles from legacy Exilence CE."),
                    ),
            )
            .group(
                SettingGroup::new()
                    .item(group_header("Feedback", None))
                    .item(
                        SettingItem::new(
                            "Bug Report",
                            SettingField::render(move |_, _, _| {
                                let st = bug_state.clone();
                                Button::new("report-bug")
                                    .outline()
                                    .small()
                                    .label("Report Bug")
                                    .on_click(move |_, _, cx| {
                                        let url = github::issue_template_url(
                                            github::REPOSITORY,
                                            IssueTemplate::BugReport,
                                        );
                                        let _ = st.read(cx).core.desktop.open_url(&url);
                                    })
                            }),
                        )
                        .description("Open a pre-filled bug report on GitHub."),
                    )
                    .item(
                        SettingItem::new(
                            "Feature Request",
                            SettingField::render(move |_, _, _| {
                                let st = feature_state.clone();
                                Button::new("request-feature")
                                    .outline()
                                    .small()
                                    .label("Request Feature")
                                    .on_click(move |_, _, cx| {
                                        let url = github::issue_template_url(
                                            github::REPOSITORY,
                                            IssueTemplate::FeatureRequest,
                                        );
                                        let _ = st.read(cx).core.desktop.open_url(&url);
                                    })
                            }),
                        )
                        .description("Suggest an improvement or new feature on GitHub."),
                    ),
            )
            .group(
                SettingGroup::new()
                    .item(group_header(
                        "Danger Zone",
                        Some("Irreversible actions that wipe local data."),
                    ))
                    .item(
                        SettingItem::new(
                            "Reset Application Data",
                            SettingField::render(move |_, _, _| {
                                let v_confirm = view_reset.clone();
                                let v_cancel = view_reset.clone();
                                let v_arm = view_reset.clone();
                                v_flex()
                                    .gap_2()
                                    .items_end()
                                    .child(if reset_armed {
                                        h_flex()
                                            .gap_2()
                                            .child(
                                                Button::new("confirm-reset")
                                                    .danger()
                                                    .small()
                                                    .label("Confirm Reset Data & Restart")
                                                    .disabled(resetting)
                                                    .loading(resetting)
                                                    .on_click(move |_, _, cx| {
                                                        v_confirm.update(cx, |this, cx| {
                                                            this.reset_data(cx);
                                                        });
                                                    }),
                                            )
                                            .child(
                                                Button::new("cancel-reset")
                                                    .ghost()
                                                    .small()
                                                    .label("Cancel")
                                                    .on_click(move |_, _, cx| {
                                                        v_cancel.update(cx, |this, cx| {
                                                            this.reset_armed = false;
                                                            cx.notify();
                                                        });
                                                    }),
                                            )
                                            .into_any_element()
                                    } else {
                                        Button::new("arm-reset")
                                            .danger()
                                            .small()
                                            .label("Reset Data...")
                                            .on_click(move |_, _, cx| {
                                                v_arm.update(cx, |this, cx| {
                                                    this.reset_armed = true;
                                                    cx.notify();
                                                });
                                            })
                                            .into_any_element()
                                    })
                                    .when_some(error.clone(), |col, err| {
                                        col.child(
                                            div()
                                                .text_xs()
                                                .text_color(theme::negative())
                                                .child(err),
                                        )
                                    })
                            }),
                        )
                        .description("Delete all local profiles, snapshots, settings, and quit."),
                    ),
            )
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = Settings::new("app-settings")
            .sidebar_width(px(220.))
            .sidebar_size_range(px(180.)..px(300.))
            .with_group_variant(GroupBoxVariant::Fill)
            .section(
                SettingSection::new("Application")
                    .page(self.general_page(cx))
                    .page(self.interface_page(cx))
                    .page(self.prices_page(window)),
            )
            .section(SettingSection::new("System").page(self.advanced_page(cx)));

        div().size_full().bg(theme::pane_bg()).child(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_action_and_currency_meta_work() {
        for action in [ExitAction::MinimizeToTray, ExitAction::Exit] {
            assert_eq!(exit_action_from_key(exit_action_key(action)), action);
        }
        for curr in [Currency::Chaos, Currency::Exalted, Currency::Divine] {
            let (label, icon) = currency_meta(curr, None);
            assert!(!label.is_empty());
            assert!(icon.starts_with("https://web.poecdn.com/"));
        }
        assert_eq!(
            currency_meta(Currency::Divine, Some("https://web.poecdn.com/custom.png")).1,
            "https://web.poecdn.com/custom.png"
        );
    }
}
