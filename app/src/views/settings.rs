//! Settings view matching original vertical tabs: GENERAL, INTERFACE, PRICES, ADVANCED.

use std::sync::Arc;

use exilence_core::{diagnostics, github, legacy_import, reset, settings};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState, SliderValue};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, AsyncApp, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription,
    WeakEntity, Window, div, px,
};
use ipc::command::{IssueTemplate, SettingsPatch};
use ipc::slices::{Currency, ExitAction};

use crate::smooth_scroll;
use crate::state::AppState;
use crate::theme;
use crate::views::prices::PricesView;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SettingsTab {
    #[default]
    General,
    Interface,
    Prices,
    Advanced,
}

impl SettingsTab {
    const ALL: [(Self, &str); 4] = [
        (Self::General, "GENERAL"),
        (Self::Interface, "INTERFACE"),
        (Self::Prices, "PRICES"),
        (Self::Advanced, "ADVANCED"),
    ];
}

const CURRENCIES: [(Currency, &str); 3] = [
    (Currency::Chaos, "Chaos"),
    (Currency::Exalted, "Exalted"),
    (Currency::Divine, "Divine"),
];

/// Parses and validates numeric settings fields.
pub fn parse_numeric_patch(
    auto_min: &str,
    price_thresh: &str,
    total_thresh: &str,
) -> Result<SettingsPatch, String> {
    let auto_snapshot_minutes = auto_min
        .trim()
        .parse::<u32>()
        .map_err(|_| "Auto-snapshot interval must be a whole number (5..=1000).".to_owned())?;
    let price_threshold = price_thresh
        .trim()
        .parse::<f64>()
        .map_err(|_| "Item price threshold must be a number (0..=100).".to_owned())?;
    let total_price_threshold = total_thresh
        .trim()
        .parse::<f64>()
        .map_err(|_| "Total price threshold must be a number (0..=5000).".to_owned())?;
    let patch = SettingsPatch {
        auto_snapshot_minutes: Some(auto_snapshot_minutes),
        price_threshold: Some(price_threshold),
        total_price_threshold: Some(total_price_threshold),
        ..SettingsPatch::default()
    };
    settings::validate(&patch).map_err(|err| err.to_string())?;
    Ok(patch)
}

/// Application settings view with vertical tab rail.
pub struct SettingsView {
    app_state: Entity<AppState>,
    prices_view: Entity<PricesView>,
    tab: SettingsTab,
    auto_min_input: Entity<InputState>,
    price_thresh_input: Entity<InputState>,
    total_thresh_input: Entity<InputState>,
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
        let initial = app_state.read(cx).ui.slices.settings.clone();
        let prices_view = cx.new(|cx| PricesView::new(app_state.clone(), window, cx));
        let auto_min_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(initial.auto_snapshot_minutes.to_string(), window, cx);
            input
        });
        let price_thresh_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(initial.price_threshold.to_string(), window, cx);
            input
        });
        let total_thresh_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(initial.total_price_threshold.to_string(), window, cx);
            input
        });
        let opacity_slider = cx.new(|_| {
            SliderState::new()
                .min(10.0)
                .max(100.0)
                .step(5.0)
                .default_value(f32::from(theme::glass_opacity_pct()))
        });
        let _opacity_sub = cx.subscribe(&opacity_slider, |_, _, ev: &SliderEvent, cx| {
            let SliderEvent::Change(SliderValue::Single(val)) = ev else {
                return;
            };
            let pct = val.round().clamp(10.0, 100.0) as u8;
            if pct != theme::glass_opacity_pct() {
                theme::set_glass_opacity_pct(pct);
                if theme::current() == theme::AppTheme::ModernDark {
                    theme::apply(theme::AppTheme::ModernDark, None, cx);
                }
                cx.notify();
            }
        });
        let _subscription = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            prices_view,
            tab: SettingsTab::General,
            auto_min_input,
            price_thresh_input,
            total_thresh_input,
            opacity_slider,
            reset_armed: false,
            resetting: false,
            error: None,
            _subscription,
            _opacity_sub,
        }
    }

    fn apply_numeric(&mut self, cx: &mut Context<Self>) {
        let auto_min = self.auto_min_input.read(cx).value().to_string();
        let price_thresh = self.price_thresh_input.read(cx).value().to_string();
        let total_thresh = self.total_thresh_input.read(cx).value().to_string();
        match parse_numeric_patch(&auto_min, &price_thresh, &total_thresh) {
            Ok(patch) => {
                self.error = None;
                self.app_state.read(cx).update_settings(patch);
            }
            Err(err) => {
                self.error = Some(err);
            }
        }
        cx.notify();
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
                    Ok(()) => cx.quit(),
                    Err(err) => {
                        view.error = Some(view.app_state.read(cx).locale.text(&err.message()));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (s, debug_mode) = {
            let state = self.app_state.read(cx);
            (
                state.ui.slices.settings.clone(),
                state.ui.slices.status.debug_mode,
            )
        };
        let active_theme = theme::current();

        let mut tab_rail = v_flex()
            .w(px(160.))
            .h_full()
            .bg(theme::shell_bg())
            .border_r_1()
            .border_color(theme::border_subtle());
        for (tab, label) in SettingsTab::ALL {
            let active = self.tab == tab;
            tab_rail = tab_rail.child(
                div()
                    .when(active, |el| el.border_r_2().border_color(theme::primary_light()))
                    .child(
                        Button::new(("settings-tab", tab as usize))
                            .ghost()
                            .label(label)
                            .w_full()
                            .h(px(48.))
                            .text_color(if active {
                                theme::primary_light()
                            } else {
                                theme::text_secondary()
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tab = tab;
                                cx.notify();
                            })),
                    ),
            );
        }

        let auto_state = self.app_state.clone();
        let low_conf_state = self.app_state.clone();
        let exempt_state = self.app_state.clone();
        let debug_state = self.app_state.clone();
        let export_state = self.app_state.clone();
        let log_dir_state = self.app_state.clone();
        let legacy_state = self.app_state.clone();
        let bug_state = self.app_state.clone();
        let feature_state = self.app_state.clone();
        let min_tray_state = self.app_state.clone();
        let exit_app_state = self.app_state.clone();

        let panel: gpui_kit::AnyElement = match self.tab {
            SettingsTab::General => div()
                .id("settings-general-scroll")
                .size_full()
                .overflow_y_scroll()
                .p_4()
                .child(
                    v_flex()
                        .gap_6()
                        .child(
                            section("Snapshots", cx)
                                .child(
                                    Switch::new("auto-snapshot")
                                        .label("Auto Snapshot")
                                        .checked(s.auto_snapshot)
                                        .on_change(move |checked, _, cx| {
                                            auto_state.read(cx).update_settings(SettingsPatch {
                                                auto_snapshot: Some(*checked),
                                                ..SettingsPatch::default()
                                            });
                                        }),
                                )
                                .child(
                                    h_flex()
                                        .gap_3()
                                        .items_center()
                                        .child(
                                            div()
                                                .w(px(210.))
                                                .text_sm()
                                                .text_color(theme::text_secondary())
                                                .child("Interval (minutes, 5-1000)"),
                                        )
                                        .child(
                                            div().w(px(140.)).child(
                                                Input::new(&self.auto_min_input)
                                                    .border_color(theme::widget_divider())
                                                    .when_some(theme::input_bg(), |el, bg| {
                                                        el.bg(bg)
                                                    }),
                                            ),
                                        ),
                                ),
                        )
                        .child(
                            section("Window", cx).child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        div()
                                            .w(px(120.))
                                            .text_sm()
                                            .text_color(theme::text_secondary())
                                            .child("Close button"),
                                    )
                                    .child({
                                        let btn = Button::new("exit-tray")
                                            .small()
                                            .label("Minimize to tray")
                                            .on_click(move |_, _, cx| {
                                                min_tray_state.read(cx).update_settings(
                                                    SettingsPatch {
                                                        exit_action: Some(
                                                            ExitAction::MinimizeToTray,
                                                        ),
                                                        ..SettingsPatch::default()
                                                    },
                                                );
                                            });
                                        if s.exit_action == ExitAction::MinimizeToTray {
                                            btn.primary()
                                        } else {
                                            btn.outline()
                                        }
                                    })
                                    .child({
                                        let btn = Button::new("exit-quit")
                                            .small()
                                            .label("Exit app")
                                            .on_click(move |_, _, cx| {
                                                exit_app_state.read(cx).update_settings(
                                                    SettingsPatch {
                                                        exit_action: Some(ExitAction::Exit),
                                                        ..SettingsPatch::default()
                                                    },
                                                );
                                            });
                                        if s.exit_action == ExitAction::Exit {
                                            btn.primary()
                                        } else {
                                            btn.outline()
                                        }
                                    }),
                            ),
                        )
                        .child(
                            section("Pricing", cx)
                                .child(
                                    Switch::new("low-conf")
                                        .label("Include Low-Confidence Pricing")
                                        .checked(s.low_confidence_pricing)
                                        .on_change(move |checked, _, cx| {
                                            low_conf_state.read(cx).update_settings(
                                                SettingsPatch {
                                                    low_confidence_pricing: Some(*checked),
                                                    ..SettingsPatch::default()
                                                },
                                            );
                                        }),
                                )
                                .child(
                                    h_flex()
                                        .gap_3()
                                        .items_center()
                                        .child(
                                            div()
                                                .w(px(210.))
                                                .text_sm()
                                                .text_color(theme::text_secondary())
                                                .child("Item Threshold (0-100 c)"),
                                        )
                                        .child(
                                            div().w(px(140.)).child(
                                                Input::new(&self.price_thresh_input)
                                                    .border_color(theme::widget_divider())
                                                    .when_some(theme::input_bg(), |el, bg| {
                                                        el.bg(bg)
                                                    }),
                                            ),
                                        ),
                                )
                                .child(
                                    Switch::new("exempt-lifeforce-and-markers")
                                        .label("Exempt Harvest Lifeforce & Rogue's Markers")
                                        .checked(s.exempt_lifeforce_and_markers)
                                        .on_change(move |checked, _, cx| {
                                            exempt_state.read(cx).update_settings(SettingsPatch {
                                                exempt_lifeforce_and_markers: Some(*checked),
                                                ..SettingsPatch::default()
                                            });
                                        }),
                                )
                                .child(
                                    h_flex()
                                        .gap_3()
                                        .items_center()
                                        .child(
                                            div()
                                                .w(px(210.))
                                                .text_sm()
                                                .text_color(theme::text_secondary())
                                                .child("Total Threshold (0-5000 c)"),
                                        )
                                        .child(
                                            div().w(px(140.)).child(
                                                Input::new(&self.total_thresh_input)
                                                    .border_color(theme::widget_divider())
                                                    .when_some(theme::input_bg(), |el, bg| {
                                                        el.bg(bg)
                                                    }),
                                            ),
                                        ),
                                )
                                .when_some(self.error.clone(), |sec, err| {
                                    sec.child(
                                        div()
                                            .text_xs()
                                            .text_color(theme::negative())
                                            .child(err),
                                    )
                                })
                                .child(
                                    Button::new("apply-numeric")
                                        .primary()
                                        .small()
                                        .label("Apply")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.apply_numeric(cx);
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
            SettingsTab::Interface => {
                let mut currency_row = h_flex().gap_2();
                for (curr, label) in CURRENCIES {
                    let state_handle = self.app_state.clone();
                    let btn = Button::new(("settings-curr", curr as usize))
                        .small()
                        .label(label)
                        .on_click(move |_, _, cx| {
                            state_handle.read(cx).update_settings(SettingsPatch {
                                currency: Some(curr),
                                ..SettingsPatch::default()
                            });
                        });
                    currency_row = currency_row.child(if s.currency == curr {
                        btn.primary()
                    } else {
                        btn.outline()
                    });
                }
                div()
                    .id("settings-ui-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .p_4()
                    .child(
                        v_flex()
                            .gap_6()
                            .child(section("Currency", cx).child(currency_row))
                            .child(
                                section("Appearance", cx)
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .items_center()
                                            .child({
                                                let btn = Button::new("theme-dark")
                                                    .small()
                                                    .label("Exilence Dark")
                                                    .on_click(cx.listener(|_, _, window, cx| {
                                                        theme::apply(
                                                            theme::AppTheme::ExilenceDark,
                                                            Some(window),
                                                            cx,
                                                        );
                                                        cx.notify();
                                                    }));
                                                if active_theme == theme::AppTheme::ExilenceDark {
                                                    btn.primary()
                                                } else {
                                                    btn.outline()
                                                }
                                            })
                                            .child({
                                                let btn = Button::new("theme-modern-dark")
                                                    .small()
                                                    .label("Modern Dark")
                                                    .on_click(cx.listener(|_, _, window, cx| {
                                                        theme::apply(
                                                            theme::AppTheme::ModernDark,
                                                            Some(window),
                                                            cx,
                                                        );
                                                        cx.notify();
                                                    }));
                                                if active_theme == theme::AppTheme::ModernDark {
                                                    btn.primary()
                                                } else {
                                                    btn.outline()
                                                }
                                            }),
                                    )
                                    .when(
                                        active_theme == theme::AppTheme::ModernDark
                                            && theme::GLASS_PLATFORM,
                                        |sec| {
                                            sec.child(
                                                h_flex()
                                                    .gap_3()
                                                    .items_center()
                                                    .child(
                                                        div()
                                                            .w(px(120.))
                                                            .text_sm()
                                                            .text_color(theme::text_secondary())
                                                            .child("Opacity"),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(px(200.))
                                                            .child(Slider::new(&self.opacity_slider)),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(px(44.))
                                                            .text_sm()
                                                            .text_color(theme::text_secondary())
                                                            .child(format!(
                                                                "{}%",
                                                                theme::glass_opacity_pct()
                                                            )),
                                                    ),
                                            )
                                        },
                                    )
                                    .child(
                                        Switch::new("smooth-scrolling")
                                            .label("Smooth Scrolling")
                                            .checked(smooth_scroll::is_enabled())
                                            .on_change(cx.listener(|_, checked: &bool, _, cx| {
                                                smooth_scroll::set_enabled(*checked);
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .into_any_element()
            }
            SettingsTab::Prices => div().size_full().child(self.prices_view.clone()).into_any_element(),
            SettingsTab::Advanced => div()
                .id("settings-adv-scroll")
                .size_full()
                .overflow_y_scroll()
                .p_4()
                .child(
                    v_flex()
                        .gap_6()
                        .child(
                            section("Diagnostics & Data", cx)
                                .child(
                                    Switch::new("debug-mode")
                                        .label("Debug Mode")
                                        .checked(debug_mode)
                                        .on_change(move |checked, _, cx| {
                                            debug_state.read(cx).update_settings(SettingsPatch {
                                                debug_mode: Some(*checked),
                                                ..SettingsPatch::default()
                                            });
                                        }),
                                )
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .flex_wrap()
                                        .child(
                                            Button::new("export-diag")
                                                .outline()
                                                .small()
                                                .label("Export Diagnostics")
                                                .on_click(move |_, _, cx| {
                                                    let core =
                                                        Arc::clone(&export_state.read(cx).core);
                                                    core.spawn({
                                                        let core = Arc::clone(&core);
                                                        async move {
                                                            let _ = diagnostics::export(&core).await;
                                                        }
                                                    });
                                                }),
                                        )
                                        .child(
                                            Button::new("open-logs")
                                                .outline()
                                                .small()
                                                .label("Open Log Folder")
                                                .on_click(move |_, _, cx| {
                                                    let core =
                                                        Arc::clone(&log_dir_state.read(cx).core);
                                                    let _ = diagnostics::open_log_folder(&core);
                                                }),
                                        )
                                        .child(
                                            Button::new("scan-legacy")
                                                .outline()
                                                .small()
                                                .label("Import from Exilence CE")
                                                .on_click(move |_, _, cx| {
                                                    let core =
                                                        Arc::clone(&legacy_state.read(cx).core);
                                                    core.spawn({
                                                        let core = Arc::clone(&core);
                                                        async move {
                                                            let _ =
                                                                legacy_import::scan_command(&core)
                                                                    .await;
                                                        }
                                                    });
                                                }),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .child(
                                            Button::new("report-bug")
                                                .ghost()
                                                .small()
                                                .label("Report Bug")
                                                .on_click(move |_, _, cx| {
                                                    let url = github::issue_template_url(
                                                        github::REPOSITORY,
                                                        IssueTemplate::BugReport,
                                                    );
                                                    let _ =
                                                        bug_state.read(cx).core.desktop.open_url(&url);
                                                }),
                                        )
                                        .child(
                                            Button::new("request-feature")
                                                .ghost()
                                                .small()
                                                .label("Request Feature")
                                                .on_click(move |_, _, cx| {
                                                    let url = github::issue_template_url(
                                                        github::REPOSITORY,
                                                        IssueTemplate::FeatureRequest,
                                                    );
                                                    let _ = feature_state
                                                        .read(cx)
                                                        .core
                                                        .desktop
                                                        .open_url(&url);
                                                }),
                                        ),
                                )
                                .child(if self.reset_armed {
                                    h_flex()
                                        .gap_2()
                                        .child(
                                            Button::new("confirm-reset")
                                                .danger()
                                                .small()
                                                .label("Confirm Reset Data & Quit")
                                                .disabled(self.resetting)
                                                .loading(self.resetting)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.reset_data(cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("cancel-reset")
                                                .ghost()
                                                .small()
                                                .label("Cancel")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.reset_armed = false;
                                                    cx.notify();
                                                })),
                                        )
                                        .into_any_element()
                                } else {
                                    Button::new("arm-reset")
                                        .danger()
                                        .small()
                                        .label("Reset Data...")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reset_armed = true;
                                            cx.notify();
                                        }))
                                        .into_any_element()
                                }),
                        ),
                )
                .into_any_element(),
        };

        h_flex()
            .size_full()
            .bg(theme::pane_bg())
            .child(tab_rail)
            .child(div().flex_1().h_full().min_w_0().child(panel))
    }
}

fn section(title: &str, _cx: &gpui_kit::App) -> gpui_kit::Div {
    v_flex()
        .gap_3()
        .p_4()
        .rounded_sm()
        .border_1()
        .border_color(theme::border_subtle())
        .bg(theme::paper())
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(theme::text_secondary())
                .child(title.to_uppercase()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_numeric_patch_validates_bounds() {
        let ok = parse_numeric_patch("15", "2.5", "10").unwrap();
        assert_eq!(ok.auto_snapshot_minutes, Some(15));
        assert_eq!(ok.price_threshold, Some(2.5));
        assert_eq!(ok.total_price_threshold, Some(10.0));

        assert!(parse_numeric_patch("1", "2.5", "10").is_err());
        assert!(parse_numeric_patch("15", "200", "10").is_err());
        assert!(parse_numeric_patch("15", "2.5", "6000").is_err());
    }
}
