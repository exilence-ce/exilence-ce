//! Settings view built with `gpui_kit::component::setting`.

use std::sync::Arc;

use exilence_core::settings::GLASS_OPACITY;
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
    Anchor, App, AppContext as _, AsyncApp, Axis, Context, Entity, InteractiveElement as _,
    IntoElement, ObjectFit, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription, WeakEntity,
    Window, div, img, rgb, rgba,
};
use ipc::MessageKey;
use ipc::command::{IssueTemplate, SettingsPatch};
use ipc::slices::{
    AccentColor, AppTheme, Currency, DEFAULT_GLASS_OPACITY, ExitAction, ReleaseChannel,
};

use crate::state::AppState;
use crate::theme::{self, ui_px};
use crate::views::dashboard::{CHAOS_ORB_ICON, DIVINE_ORB_ICON};
use crate::views::prices::PricesView;

/// The narrowest window, at 100 % UI scale, whose Settings rows fit the exit
/// action and theme fields beside their titles.
const WIDE_FIELDS_MIN_WINDOW_WIDTH: f32 = 1200.0;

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

fn currency_meta(currency: Currency, divine_icon: Option<&str>) -> (MessageKey, String) {
    match currency {
        Currency::Chaos => (MessageKey::SettingsCurrencyChaos, CHAOS_ORB_ICON.to_owned()),
        Currency::Exalted => (
            MessageKey::SettingsCurrencyExalted,
            EXALTED_ORB_ICON.to_owned(),
        ),
        Currency::Divine => (
            MessageKey::SettingsCurrencyDivine,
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

fn group_header(title: SharedString, description: Option<SharedString>) -> SettingItem {
    let keyword = title.clone();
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
            .when_some(description.clone(), |col, desc| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(theme::text_secondary())
                        .child(desc),
                )
            })
    })
    .keywords([keyword])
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
        let glass_opacity = app_state.read(cx).ui.slices.settings.glass_opacity;
        let opacity_slider = cx.new(|_| {
            SliderState::new()
                .min(*GLASS_OPACITY.start() as f32)
                .max(*GLASS_OPACITY.end() as f32)
                .step(5.0)
                .default_value(glass_opacity as f32)
        });
        let opacity_state = app_state.clone();
        let _opacity_sub = cx.subscribe(&opacity_slider, move |_, _, ev: &SliderEvent, cx| {
            let SliderEvent::Change(SliderValue::Single(val)) = ev else {
                return;
            };
            let pct = (val.round() as u32).clamp(*GLASS_OPACITY.start(), *GLASS_OPACITY.end());
            if pct != opacity_state.read(cx).ui.slices.settings.glass_opacity {
                update_settings_patch(
                    &opacity_state,
                    cx,
                    SettingsPatch {
                        glass_opacity: Some(pct),
                        ..SettingsPatch::default()
                    },
                );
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

    fn general_page(&self, wide_fields: Axis, cx: &App) -> SettingPage {
        let s_auto = self.app_state.clone();
        let s_min = self.app_state.clone();
        let s_exit = self.app_state.clone();
        let s_channel = self.app_state.clone();
        let channel_choice = self.app_state.read(cx).ui.slices.update.channel_choice;
        let s_low_conf = self.app_state.clone();
        let s_price_thresh = self.app_state.clone();
        let s_exempt = self.app_state.clone();
        let s_total_thresh = self.app_state.clone();
        let locale = &self.app_state.read(cx).locale;
        let t = |key| SharedString::from(locale.key(key));

        let mut page = SettingPage::new(t(MessageKey::SettingsTabGeneral))
            .icon(IconName::Settings)
            .description(t(MessageKey::SettingsGeneralDescription))
            .group(
                SettingGroup::new()
                    .item(group_header(
                        t(MessageKey::SettingsSectionSnapshot),
                        Some(t(MessageKey::SettingsSnapshotsDescription)),
                    ))
                    .item(
                        SettingItem::new(
                            t(MessageKey::SettingsAutoSnapshot),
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
                        .description(t(MessageKey::SettingsAutoSnapshotHelp)),
                    )
                    .item(
                        SettingItem::new(
                            t(MessageKey::SettingsAutoSnapshotMinutes),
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
                        .description(t(MessageKey::SettingsAutoSnapshotMinutesHelp)),
                    ),
            )
            .group(
                SettingGroup::new()
                    .item(group_header(t(MessageKey::SettingsSectionExitAction), None))
                    .item(
                        SettingItem::new(
                            t(MessageKey::SettingsExitAction),
                            SettingField::dropdown(
                                vec![
                                    (
                                        "tray".into(),
                                        t(MessageKey::SettingsExitActionMinimizeToTray),
                                    ),
                                    ("exit".into(), t(MessageKey::SettingsExitActionExit)),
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
                        .description(t(MessageKey::SettingsExitActionHelp))
                        .layout(wide_fields),
                    ),
            );
        if channel_choice {
            page = page.group(
                SettingGroup::new()
                    .item(group_header(
                        t(MessageKey::SettingsSectionReleaseChannel),
                        None,
                    ))
                    .item(
                        SettingItem::new(
                            t(MessageKey::SettingsReleaseChannel),
                            SettingField::dropdown(
                                vec![
                                    ("latest".into(), t(MessageKey::SettingsReleaseChannelLatest)),
                                    ("beta".into(), t(MessageKey::SettingsReleaseChannelBeta)),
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
                        .description(t(MessageKey::SettingsReleaseChannelNote)),
                    ),
            );
        }
        page.group(
            SettingGroup::new()
                .item(group_header(
                    t(MessageKey::SettingsSectionPricing),
                    Some(t(MessageKey::SettingsPricingDescription)),
                ))
                .item(
                    SettingItem::new(
                        t(MessageKey::SettingsLowConfidencePricing),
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
                    .description(t(MessageKey::SettingsLowConfidencePricingHelp)),
                )
                .item(
                    SettingItem::new(
                        t(MessageKey::SettingsPriceThreshold),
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
                    .description(t(MessageKey::SettingsPriceThresholdHelp)),
                )
                .item(
                    SettingItem::new(
                        t(MessageKey::SettingsExemptLifeforceAndMarkers),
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
                    .description(t(MessageKey::SettingsExemptLifeforceAndMarkersHelp)),
                )
                .item(
                    SettingItem::new(
                        t(MessageKey::SettingsTotalPriceThreshold),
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
                    .description(t(MessageKey::SettingsTotalPriceThresholdHelp)),
                ),
        )
    }

    fn interface_page(&self, wide_fields: Axis, cx: &Context<Self>) -> SettingPage {
        let s_curr = self.app_state.clone();
        let s_scale = self.app_state.clone();
        let opacity_slider = self.opacity_slider.clone();
        let state = self.app_state.read(cx);
        let theme_now = state.ui.slices.settings.theme;
        let locale = &state.locale;
        let t = |key| SharedString::from(locale.key(key));
        let exilence_dark = t(MessageKey::SettingsThemeExilenceDark);
        let modern_dark = t(MessageKey::SettingsThemeModernDark);

        let mut appearance = SettingGroup::new()
            .item(group_header(t(MessageKey::SettingsAppearance), None))
            .item(
                SettingItem::new(
                    t(MessageKey::SettingsUiScale),
                    SettingField::number_input(
                        NumberFieldOptions {
                            min: 50.0,
                            max: 150.0,
                            step: 10.0,
                        },
                        {
                            let st = s_scale.clone();
                            move |cx| f64::from(st.read(cx).ui.slices.settings.ui_scale)
                        },
                        move |val, cx| {
                            let pct = ((val / 10.0).round() * 10.0).clamp(50.0, 150.0) as u32;
                            update_settings_patch(
                                &s_scale,
                                cx,
                                SettingsPatch {
                                    ui_scale: Some(pct),
                                    ..SettingsPatch::default()
                                },
                            );
                        },
                    )
                    .default_value(100.0),
                )
                .description(t(MessageKey::SettingsUiScaleHelp)),
            )
            .item(
                SettingItem::new(
                    t(MessageKey::SettingsTheme),
                    SettingField::render({
                        let st = self.app_state.clone();
                        move |_, _, cx| {
                            let active = st.read(cx).ui.slices.settings.theme;
                            let button =
                                |id: &'static str, label: SharedString, theme: AppTheme| {
                                    let st = st.clone();
                                    let button = Button::new(id).small().label(label).on_click(
                                        move |_, _, cx| {
                                            update_settings_patch(
                                                &st,
                                                cx,
                                                SettingsPatch {
                                                    theme: Some(theme),
                                                    ..SettingsPatch::default()
                                                },
                                            );
                                        },
                                    );
                                    if active == theme {
                                        button.primary()
                                    } else {
                                        button.outline()
                                    }
                                };
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(button(
                                    "theme-dark",
                                    exilence_dark.clone(),
                                    AppTheme::ExilenceDark,
                                ))
                                .child(button(
                                    "theme-modern-dark",
                                    modern_dark.clone(),
                                    AppTheme::ModernDark,
                                ))
                        }
                    })
                    .on_reset(
                        {
                            let st = self.app_state.clone();
                            move |cx| st.read(cx).ui.slices.settings.theme != AppTheme::default()
                        },
                        {
                            let st = self.app_state.clone();
                            move |_, cx| {
                                update_settings_patch(
                                    &st,
                                    cx,
                                    SettingsPatch {
                                        theme: Some(AppTheme::default()),
                                        ..SettingsPatch::default()
                                    },
                                );
                            }
                        },
                    ),
                )
                .description(t(MessageKey::SettingsThemeHelp))
                .layout(wide_fields),
            );

        if theme_now == AppTheme::ModernDark {
            let accent_names = AccentColor::ALL.map(|accent| t(accent.message_key()));
            let st = self.app_state.clone();
            appearance = appearance.item(
                SettingItem::new(
                    t(MessageKey::SettingsAccentColor),
                    SettingField::render(move |_, _, cx| {
                        let active_accent = st.read(cx).ui.slices.settings.accent_color;
                        let mut row = h_flex().gap_2().items_center();
                        for (swatch_accent, name) in
                            AccentColor::ALL.into_iter().zip(accent_names.clone())
                        {
                            let selected = swatch_accent == active_accent;
                            let st = st.clone();
                            row = row.child(
                                div()
                                    .id(("accent-swatch", swatch_accent as usize))
                                    .w(ui_px(24.))
                                    .h(ui_px(24.))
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
                                        gpui_kit::component::tooltip::Tooltip::new(name.clone())
                                            .build(window, cx)
                                    })
                                    .on_click(move |_, _, cx| {
                                        update_settings_patch(
                                            &st,
                                            cx,
                                            SettingsPatch {
                                                accent_color: Some(swatch_accent),
                                                ..SettingsPatch::default()
                                            },
                                        );
                                    })
                                    .child(
                                        div()
                                            .w(ui_px(16.))
                                            .h(ui_px(16.))
                                            .rounded_full()
                                            .bg(theme::accent_swatch(swatch_accent)),
                                    ),
                            );
                        }
                        row
                    })
                    .on_reset(
                        {
                            let st = self.app_state.clone();
                            move |cx| {
                                st.read(cx).ui.slices.settings.accent_color
                                    != AccentColor::default()
                            }
                        },
                        {
                            let st = self.app_state.clone();
                            move |_, cx| {
                                update_settings_patch(
                                    &st,
                                    cx,
                                    SettingsPatch {
                                        accent_color: Some(AccentColor::default()),
                                        ..SettingsPatch::default()
                                    },
                                );
                            }
                        },
                    ),
                )
                .description(t(MessageKey::SettingsAccentColorHelp)),
            );
        }

        if theme_now == AppTheme::ModernDark && theme::GLASS_PLATFORM {
            let st = self.app_state.clone();
            appearance = appearance.item(
                SettingItem::new(
                    t(MessageKey::SettingsGlassOpacity),
                    SettingField::render(move |_, _, cx| {
                        let pct = st.read(cx).ui.slices.settings.glass_opacity;
                        h_flex()
                            .gap_3()
                            .items_center()
                            .child(div().w(ui_px(180.)).child(Slider::new(&opacity_slider)))
                            .child(
                                div()
                                    .w(ui_px(40.))
                                    .text_sm()
                                    .text_color(theme::text_secondary())
                                    .child(format!("{pct}%")),
                            )
                    })
                    .on_reset(
                        {
                            let st = self.app_state.clone();
                            move |cx| {
                                st.read(cx).ui.slices.settings.glass_opacity
                                    != DEFAULT_GLASS_OPACITY
                            }
                        },
                        {
                            let st = self.app_state.clone();
                            let slider = self.opacity_slider.clone();
                            move |window, cx| {
                                slider.update(cx, |slider, cx| {
                                    slider.set_value(
                                        SliderValue::Single(DEFAULT_GLASS_OPACITY as f32),
                                        window,
                                        cx,
                                    );
                                });
                                update_settings_patch(
                                    &st,
                                    cx,
                                    SettingsPatch {
                                        glass_opacity: Some(DEFAULT_GLASS_OPACITY),
                                        ..SettingsPatch::default()
                                    },
                                );
                            }
                        },
                    ),
                )
                .description(t(MessageKey::SettingsGlassOpacityHelp)),
            );
        }

        let s_smooth = self.app_state.clone();
        appearance = appearance.item(
            SettingItem::new(
                t(MessageKey::SettingsSmoothScrolling),
                SettingField::switch(
                    {
                        let st = s_smooth.clone();
                        move |cx| st.read(cx).ui.slices.settings.smooth_scrolling
                    },
                    move |checked, cx| {
                        update_settings_patch(
                            &s_smooth,
                            cx,
                            SettingsPatch {
                                smooth_scrolling: Some(checked),
                                ..SettingsPatch::default()
                            },
                        );
                    },
                )
                .default_value(true),
            )
            .description(t(MessageKey::SettingsSmoothScrollingHelp)),
        );

        SettingPage::new(t(MessageKey::SettingsTabUi))
            .icon(IconName::Palette)
            .description(t(MessageKey::SettingsInterfaceDescription))
            .group(
                SettingGroup::new()
                    .item(group_header(t(MessageKey::SettingsCurrency), None))
                    .item(
                        SettingItem::new(
                            t(MessageKey::SettingsDisplayCurrency),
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
                                    let (active_key, active_icon) =
                                        currency_meta(active_curr, divine_icon.as_deref());
                                    let active_label = st.read(cx).locale.key(active_key);
                                    let pop_state = st.clone();
                                    Popover::new("settings-currency-pop")
                                        .anchor(Anchor::TopRight)
                                        .trigger(
                                            Button::new("settings-currency-btn")
                                                .outline()
                                                .small()
                                                .min_w(ui_px(128.))
                                                .dropdown_caret(true)
                                                .child(
                                                    h_flex()
                                                        .gap_2()
                                                        .items_center()
                                                        .child(
                                                            img(active_icon)
                                                                .size(ui_px(16.))
                                                                .object_fit(ObjectFit::Contain),
                                                        )
                                                        .child(active_label),
                                                ),
                                        )
                                        .content(move |_, _, cx| {
                                            let mut menu = v_flex().min_w(ui_px(140.)).gap_1();
                                            for curr in [
                                                Currency::Chaos,
                                                Currency::Exalted,
                                                Currency::Divine,
                                            ] {
                                                let (label_key, icon_url) =
                                                    currency_meta(curr, divine_icon.as_deref());
                                                let label =
                                                    pop_state.read(cx).locale.key(label_key);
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
                                                                        .size(ui_px(16.))
                                                                        .object_fit(
                                                                            ObjectFit::Contain,
                                                                        ),
                                                                )
                                                                .child(label),
                                                        )
                                                        .when(selected, |row| {
                                                            row.child(
                                                                Icon::new(IconName::Check)
                                                                    .size(ui_px(14.)),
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
                        .description(t(MessageKey::SettingsDisplayCurrencyHelp)),
                    ),
            )
            .group(appearance)
    }

    fn prices_page(&self, window: &Window, cx: &App) -> SettingPage {
        let prices_view = self.prices_view.clone();
        let height = (theme::unscaled(window.viewport_size().height) - 210.0).max(380.0);
        let locale = &self.app_state.read(cx).locale;
        SettingPage::new(locale.key(MessageKey::SettingsTabPrices))
            .icon(IconName::CircleDollarSign)
            .resettable(false)
            .description(locale.key(MessageKey::SettingsPricesDescription))
            .group(
                SettingGroup::new().variant(GroupBoxVariant::Normal).item(
                    SettingItem::render(move |_, _, _| {
                        div().w_full().h(ui_px(height)).child(prices_view.clone())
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
        let locale = &self.app_state.read(cx).locale;
        let t = |key| SharedString::from(locale.key(key));
        let export_label = t(MessageKey::ExportDiagnostics);
        let log_folder_label = t(MessageKey::OpenLogFolder);
        let legacy_label = t(MessageKey::SettingsLegacyImportScan);
        let bug_label = t(MessageKey::SettingsReportBug);
        let feature_label = t(MessageKey::SettingsRequestFeature);
        let confirm_reset_label = t(MessageKey::SettingsResetDataConfirmRestart);
        let cancel_reset_label = t(MessageKey::SettingsResetDataCancel);
        let arm_reset_label = t(MessageKey::SettingsResetDataButton);

        SettingPage::new(t(MessageKey::SettingsTabAdvanced))
            .icon(IconName::Wrench)
            .description(t(MessageKey::SettingsAdvancedDescription))
            .group(
                SettingGroup::new()
                    .item(group_header(t(MessageKey::SettingsDiagnostics), None))
                    .item(
                        SettingItem::new(
                            t(MessageKey::SettingsDebugMode),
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
                        .description(t(MessageKey::SettingsDebugModeNote)),
                    )
                    .item(
                        SettingItem::new(
                            t(MessageKey::SettingsDiagnosticsBundle),
                            SettingField::render(move |_, _, _| {
                                let st = export_state.clone();
                                Button::new("export-diag")
                                    .outline()
                                    .small()
                                    .label(export_label.clone())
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
                        .description(t(MessageKey::SettingsDiagnosticsNote)),
                    )
                    .item(
                        SettingItem::new(
                            t(MessageKey::SettingsLogFolder),
                            SettingField::render(move |_, _, _| {
                                let st = log_dir_state.clone();
                                Button::new("open-logs")
                                    .outline()
                                    .small()
                                    .label(log_folder_label.clone())
                                    .on_click(move |_, _, cx| {
                                        let core = Arc::clone(&st.read(cx).core);
                                        let _ = diagnostics::open_log_folder(&core);
                                    })
                            }),
                        )
                        .description(t(MessageKey::SettingsLogFolderHelp)),
                    ),
            )
            .group(
                SettingGroup::new()
                    .item(group_header(t(MessageKey::SettingsDataMigration), None))
                    .item(
                        SettingItem::new(
                            t(MessageKey::LegacyImportTitle),
                            SettingField::render(move |_, _, _| {
                                let st = legacy_state.clone();
                                Button::new("scan-legacy")
                                    .outline()
                                    .small()
                                    .label(legacy_label.clone())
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
                        .description(t(MessageKey::SettingsLegacyImportNote)),
                    ),
            )
            .group(
                SettingGroup::new()
                    .item(group_header(t(MessageKey::SettingsFeedback), None))
                    .item(
                        SettingItem::new(
                            t(MessageKey::SupportBugReport),
                            SettingField::render(move |_, _, _| {
                                let st = bug_state.clone();
                                Button::new("report-bug")
                                    .outline()
                                    .small()
                                    .label(bug_label.clone())
                                    .on_click(move |_, _, cx| {
                                        if let Err(error) = github::open_issue_template(
                                            &st.read(cx).core,
                                            IssueTemplate::BugReport,
                                        ) {
                                            log::warn!("cannot open the issue template: {error}");
                                        }
                                    })
                            }),
                        )
                        .description(t(MessageKey::SettingsBugReportHelp)),
                    )
                    .item(
                        SettingItem::new(
                            t(MessageKey::SupportFeatureRequest),
                            SettingField::render(move |_, _, _| {
                                let st = feature_state.clone();
                                Button::new("request-feature")
                                    .outline()
                                    .small()
                                    .label(feature_label.clone())
                                    .on_click(move |_, _, cx| {
                                        if let Err(error) = github::open_issue_template(
                                            &st.read(cx).core,
                                            IssueTemplate::FeatureRequest,
                                        ) {
                                            log::warn!("cannot open the issue template: {error}");
                                        }
                                    })
                            }),
                        )
                        .description(t(MessageKey::SettingsFeatureRequestHelp)),
                    ),
            )
            .group(
                SettingGroup::new()
                    .item(group_header(
                        t(MessageKey::SettingsDangerZone),
                        Some(t(MessageKey::SettingsDangerZoneDescription)),
                    ))
                    .item(
                        SettingItem::new(
                            t(MessageKey::SettingsResetData),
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
                                                    .label(confirm_reset_label.clone())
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
                                                    .label(cancel_reset_label.clone())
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
                                            .label(arm_reset_label.clone())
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
                        .description(t(MessageKey::SettingsResetDataDescription)),
                    ),
            )
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A field wider than a row leaves it goes under its title in a narrow
        // window, down to the minimum size (F15).
        let wide_fields = if window.viewport_size().width < ui_px(WIDE_FIELDS_MIN_WINDOW_WIDTH) {
            Axis::Vertical
        } else {
            Axis::Horizontal
        };
        let locale = &self.app_state.read(cx).locale;
        let application = locale.key(MessageKey::SettingsSectionApplication);
        let system = locale.key(MessageKey::SettingsSectionSystem);
        let settings = Settings::new("app-settings")
            .sidebar_width(ui_px(220.))
            .sidebar_size_range(ui_px(180.)..ui_px(300.))
            .with_group_variant(GroupBoxVariant::Fill)
            .section(
                SettingSection::new(application)
                    .page(self.general_page(wide_fields, cx))
                    .page(self.interface_page(wide_fields, cx))
                    .page(self.prices_page(window, cx)),
            )
            .section(SettingSection::new(system).page(self.advanced_page(cx)));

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
            assert!(!ipc::Locale::english().key(label).is_empty());
            assert!(icon.starts_with("https://web.poecdn.com/"));
        }
        assert_eq!(
            currency_meta(Currency::Divine, Some("https://web.poecdn.com/custom.png")).1,
            "https://web.poecdn.com/custom.png"
        );
    }
}
