//! A Settings-page row for each setting of the core's catalogue
//! ([`Setting`]): switches, numbers and choices drawn from its spec; theme,
//! accent colour, glass opacity and currency drawn here, with their default
//! and reset from the spec.

use std::rc::Rc;

use exilence_core::settings::{Setting, SettingKind, defaults};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::setting::{NumberFieldOptions, SettingField, SettingItem};
use gpui_kit::component::slider::{Slider, SliderState, SliderValue};
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, App, Axis, Entity, InteractiveElement as _, ObjectFit, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, StyledImage as _, div, img, rgb,
    rgba,
};
use ipc::MessageKey;
use ipc::command::SettingsPatch;
use ipc::slices::{AccentColor, AppTheme, Currency};

use crate::state::AppState;
use crate::theme::{self, ui_px};
use crate::views::dashboard::sparkline::{CHAOS_ORB_ICON, DIVINE_ORB_ICON};

const EXALTED_ORB_ICON: &str =
    "https://web.poecdn.com/image/Art/2DItems/Currency/CurrencyAddModToRare.png";

/// Stores `patch` and applies it.
pub(super) fn update(state: &Entity<AppState>, cx: &App, patch: SettingsPatch) {
    state.read(cx).update_settings(patch);
}

/// The row of `setting`: its label, field and help. Exit action and theme
/// take `wide_fields`: in a narrow window they go under their title.
pub(super) fn setting_item(
    setting: Setting,
    state: &Entity<AppState>,
    opacity_slider: &Entity<SliderState>,
    wide_fields: Axis,
    cx: &App,
) -> SettingItem {
    let spec = setting.spec();
    let locale = &state.read(cx).locale;
    let t = |key| SharedString::from(locale.key(key));
    let (label, help) = (t(spec.label), t(spec.help));
    let item = match setting {
        Setting::Theme => {
            let names = [
                t(MessageKey::SettingsThemeExilenceDark),
                t(MessageKey::SettingsThemeModernDark),
            ];
            SettingItem::new(
                label,
                reset_from_spec(theme_field(state, names), setting, state),
            )
        }
        Setting::AccentColor => {
            let names = AccentColor::ALL.map(|accent| t(accent.message_key()));
            SettingItem::new(
                label,
                reset_from_spec(accent_field(state, names), setting, state),
            )
        }
        Setting::GlassOpacity => SettingItem::new(label, glass_field(state, opacity_slider)),
        Setting::Currency => SettingItem::new(
            label,
            reset_from_spec(currency_field(state), setting, state),
        ),
        _ => match spec.kind {
            SettingKind::Switch { get, set } => {
                let (read, write) = (state.clone(), state.clone());
                let field = SettingField::switch(
                    move |cx| {
                        let state = read.read(cx);
                        // A launch flag can turn debug mode on beside the setting.
                        if setting == Setting::DebugMode {
                            state.ui.slices.status.debug_mode
                        } else {
                            get(&state.ui.slices.settings)
                        }
                    },
                    move |on, cx| update(&write, cx, set(on)),
                );
                SettingItem::new(label, field.default_value(get(defaults())))
            }
            SettingKind::Number(number) => {
                let options = NumberFieldOptions {
                    min: *number.range.start(),
                    max: *number.range.end(),
                    step: number.step,
                };
                let (get, default) = (number.get, (number.get)(defaults()));
                let (read, write) = (state.clone(), state.clone());
                let field = SettingField::number_input(
                    options,
                    move |cx| get(&read.read(cx).ui.slices.settings),
                    move |value, cx| update(&write, cx, number.patch(value)),
                );
                SettingItem::new(label, field.default_value(default))
            }
            SettingKind::Choice { options, get, set } => {
                let options = options
                    .into_iter()
                    .map(|(id, key)| (SharedString::from(id), t(key)))
                    .collect();
                let (read, write) = (state.clone(), state.clone());
                let field = SettingField::dropdown(
                    options,
                    move |cx| get(&read.read(cx).ui.slices.settings).into(),
                    move |id: SharedString, cx| {
                        if let Some(patch) = set(&id) {
                            update(&write, cx, patch);
                        }
                    },
                );
                SettingItem::new(
                    label,
                    field.default_value(SharedString::from(get(defaults()))),
                )
            }
        },
    }
    .description(help);
    if matches!(setting, Setting::ExitAction | Setting::Theme) {
        item.layout(wide_fields)
    } else {
        item
    }
}

/// `field` with the reset of `setting`: shown while the setting is not its
/// default, and setting it back.
fn reset_from_spec(
    field: SettingField<SharedString>,
    setting: Setting,
    state: &Entity<AppState>,
) -> SettingField<SharedString> {
    let spec = Rc::new(setting.spec());
    let (read, write, reset) = (state.clone(), state.clone(), Rc::clone(&spec));
    field.on_reset(
        move |cx| !spec.is_default(&read.read(cx).ui.slices.settings),
        move |_, cx| update(&write, cx, reset.reset()),
    )
}

fn theme_field(state: &Entity<AppState>, names: [SharedString; 2]) -> SettingField<SharedString> {
    let st = state.clone();
    SettingField::render(move |_, _, cx| {
        let active = st.read(cx).ui.slices.settings.theme;
        let button = |id: &'static str, label: SharedString, theme: AppTheme| {
            let st = st.clone();
            let button = Button::new(id)
                .cursor_pointer()
                .small()
                .label(label)
                .on_click(move |_, _, cx| {
                    update(
                        &st,
                        cx,
                        SettingsPatch {
                            theme: Some(theme),
                            ..SettingsPatch::default()
                        },
                    );
                });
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
                names[0].clone(),
                AppTheme::ExilenceDark,
            ))
            .child(button(
                "theme-modern-dark",
                names[1].clone(),
                AppTheme::ModernDark,
            ))
    })
}

fn accent_field(state: &Entity<AppState>, names: [SharedString; 7]) -> SettingField<SharedString> {
    let st = state.clone();
    SettingField::render(move |_, _, cx| {
        let active_accent = st.read(cx).ui.slices.settings.accent_color;
        let mut row = h_flex().gap_2().items_center();
        for (swatch_accent, name) in AccentColor::ALL.into_iter().zip(names.clone()) {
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
                        gpui_kit::component::tooltip::Tooltip::new(name.clone()).build(window, cx)
                    })
                    .on_click(move |_, _, cx| {
                        update(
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
}

/// The glass opacity slider; its reset moves the slider back too.
fn glass_field(
    state: &Entity<AppState>,
    opacity_slider: &Entity<SliderState>,
) -> SettingField<SharedString> {
    let st = state.clone();
    let slider = opacity_slider.clone();
    let field = SettingField::render(move |_, _, cx| {
        let pct = st.read(cx).ui.slices.settings.glass_opacity;
        h_flex()
            .gap_3()
            .items_center()
            .child(div().w(ui_px(180.)).child(Slider::new(&slider)))
            .child(
                div()
                    .w(ui_px(40.))
                    .text_sm()
                    .text_color(theme::text_secondary())
                    .child(format!("{pct}%")),
            )
    });
    let spec = Rc::new(Setting::GlassOpacity.spec());
    let (read, write, reset) = (state.clone(), state.clone(), Rc::clone(&spec));
    let slider = opacity_slider.clone();
    field.on_reset(
        move |cx| !spec.is_default(&read.read(cx).ui.slices.settings),
        move |window, cx| {
            let default = defaults().glass_opacity;
            slider.update(cx, |slider, cx| {
                slider.set_value(SliderValue::Single(default as f32), window, cx);
            });
            update(&write, cx, reset.reset());
        },
    )
}

fn currency_field(state: &Entity<AppState>) -> SettingField<SharedString> {
    let st = state.clone();
    SettingField::render(move |_, _, cx| {
        let (active_curr, divine_icon) = {
            let guard = st.read(cx);
            (
                guard.ui.slices.settings.currency,
                guard.ui.slices.prices.divine_icon.clone(),
            )
        };
        let (active_key, active_icon) = currency_meta(active_curr, divine_icon.as_deref());
        let active_label = st.read(cx).locale.key(active_key);
        let pop_state = st.clone();
        Popover::new("settings-currency-pop")
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("settings-currency-btn")
                    .cursor_pointer()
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
                for curr in [Currency::Chaos, Currency::Exalted, Currency::Divine] {
                    let (label_key, icon_url) = currency_meta(curr, divine_icon.as_deref());
                    let label = pop_state.read(cx).locale.key(label_key);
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
                            .when(selected, |row| row.bg(theme::nav_active_bg()))
                            .hover(|s| s.bg(theme::nav_active_bg()))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        img(icon_url)
                                            .size(ui_px(16.))
                                            .object_fit(ObjectFit::Contain),
                                    )
                                    .child(label),
                            )
                            .when(selected, |row| {
                                row.child(Icon::new(IconName::Check).size(ui_px(14.)))
                            })
                            .on_click(move |_, window, cx| {
                                update(
                                    &click_state,
                                    cx,
                                    SettingsPatch {
                                        currency: Some(curr),
                                        ..SettingsPatch::default()
                                    },
                                );
                                pop.update(cx, |s, cx| s.dismiss(window, cx));
                            }),
                    );
                }
                menu
            })
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn currency_meta_has_a_label_and_an_icon() {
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
