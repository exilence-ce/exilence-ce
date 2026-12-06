//! The Settings page (F17), built with `gpui_kit::component::setting`: the
//! pages lay out the core's settings catalogue (`fields`), next to the
//! Prices view, the diagnostics and feedback actions and Reset data.

mod fields;
mod reset_data;

use std::sync::Arc;

use exilence_core::settings::{GLASS_OPACITY, Setting, SettingKind};
use exilence_core::{diagnostics, github, legacy_import};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::group_box::GroupBoxVariant;
use gpui_kit::component::setting::{
    SettingField, SettingGroup, SettingItem, SettingPage, SettingSection, Settings,
};
use gpui_kit::component::slider::{SliderEvent, SliderState, SliderValue};
use gpui_kit::component::{Sizable as _, StyledExt as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Axis, Context, Entity, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Window, div,
};
use ipc::MessageKey;
use ipc::command::IssueTemplate;
use ipc::slices::AppTheme;

use self::fields::{setting_item, update};
use self::reset_data::ResetDataView;
use crate::core_call;
use crate::state::AppState;
use crate::theme::{self, ui_px};
use crate::views::prices::PricesView;

/// The narrowest window, at 100 % UI scale, whose Settings rows fit the exit
/// action and theme fields beside their titles.
const WIDE_FIELDS_MIN_WINDOW_WIDTH: f32 = 1200.0;

/// A group of a page: its header and the settings under it.
struct Group {
    header: MessageKey,
    description: Option<MessageKey>,
    settings: &'static [Setting],
}

/// The General page's groups.
const GENERAL: [Group; 4] = [
    Group {
        header: MessageKey::SettingsSectionSnapshot,
        description: Some(MessageKey::SettingsSnapshotsDescription),
        settings: &[Setting::AutoSnapshot, Setting::AutoSnapshotMinutes],
    },
    Group {
        header: MessageKey::SettingsSectionExitAction,
        description: None,
        settings: &[Setting::ExitAction],
    },
    Group {
        header: MessageKey::SettingsSectionReleaseChannel,
        description: None,
        settings: &[Setting::ReleaseChannel],
    },
    Group {
        header: MessageKey::SettingsSectionPricing,
        description: Some(MessageKey::SettingsPricingDescription),
        settings: &[
            Setting::LowConfidencePricing,
            Setting::PriceThreshold,
            Setting::ExemptLifeforceAndMarkers,
            Setting::TotalPriceThreshold,
        ],
    },
];

/// The Interface page's groups.
const INTERFACE: [Group; 2] = [
    Group {
        header: MessageKey::SettingsCurrency,
        description: None,
        settings: &[Setting::Currency],
    },
    Group {
        header: MessageKey::SettingsAppearance,
        description: None,
        settings: &[
            Setting::UiScale,
            Setting::Theme,
            Setting::AccentColor,
            Setting::GlassOpacity,
            Setting::SmoothScrolling,
        ],
    },
];

/// The settings of the Advanced page, at the top of its Diagnostics group;
/// its other rows are actions.
const ADVANCED: [Setting; 1] = [Setting::DebugMode];

/// Whether the page shows `setting` now: the release channel only when this
/// copy offers a choice (F16), accent colour and glass opacity only with
/// Modern Dark.
fn shown(setting: Setting, state: &AppState) -> bool {
    match setting {
        Setting::ReleaseChannel => state.ui.slices.update.channel_choice,
        Setting::AccentColor | Setting::GlassOpacity => {
            state.ui.slices.settings.theme == AppTheme::ModernDark
        }
        _ => true,
    }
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
    reset_data: Entity<ResetDataView>,
    opacity_slider: Entity<SliderState>,
    _subscription: Subscription,
    _opacity_sub: Subscription,
}

impl SettingsView {
    /// Creates `SettingsView` seeded from `app_state.ui.slices.settings`.
    pub fn new(app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let prices_view = cx.new(|cx| PricesView::new(app_state.clone(), window, cx));
        let reset_data = cx.new(|cx| ResetDataView::new(app_state.clone(), cx));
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
            let SettingKind::Number(glass) = Setting::GlassOpacity.spec().kind else {
                return;
            };
            let patch = glass.patch(f64::from(*val));
            if patch.glass_opacity != Some(opacity_state.read(cx).ui.slices.settings.glass_opacity)
            {
                update(&opacity_state, cx, patch);
            }
        });
        let _subscription = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            prices_view,
            reset_data,
            opacity_slider,
            _subscription,
            _opacity_sub,
        }
    }

    /// `groups` as setting groups, without the settings not shown now; a
    /// group left empty is left out.
    fn groups(&self, groups: &[Group], wide_fields: Axis, cx: &App) -> Vec<SettingGroup> {
        let state = self.app_state.read(cx);
        let t = |key| SharedString::from(state.locale.key(key));
        groups
            .iter()
            .filter_map(|group| {
                let settings: Vec<Setting> = group
                    .settings
                    .iter()
                    .copied()
                    .filter(|&setting| shown(setting, state))
                    .collect();
                if settings.is_empty() {
                    return None;
                }
                let header = group_header(t(group.header), group.description.map(t));
                Some(
                    settings
                        .into_iter()
                        .fold(SettingGroup::new().item(header), |rows, setting| {
                            rows.item(self.item(setting, wide_fields, cx))
                        }),
                )
            })
            .collect()
    }

    fn item(&self, setting: Setting, wide_fields: Axis, cx: &App) -> SettingItem {
        setting_item(
            setting,
            &self.app_state,
            &self.opacity_slider,
            wide_fields,
            cx,
        )
    }

    fn general_page(&self, wide_fields: Axis, cx: &App) -> SettingPage {
        let locale = &self.app_state.read(cx).locale;
        let page = SettingPage::new(locale.key(MessageKey::SettingsTabGeneral))
            .icon(IconName::Settings)
            .description(locale.key(MessageKey::SettingsGeneralDescription));
        self.groups(&GENERAL, wide_fields, cx)
            .into_iter()
            .fold(page, SettingPage::group)
    }

    fn interface_page(&self, wide_fields: Axis, cx: &App) -> SettingPage {
        let locale = &self.app_state.read(cx).locale;
        let page = SettingPage::new(locale.key(MessageKey::SettingsTabUi))
            .icon(IconName::Palette)
            .description(locale.key(MessageKey::SettingsInterfaceDescription));
        self.groups(&INTERFACE, wide_fields, cx)
            .into_iter()
            .fold(page, SettingPage::group)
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

    fn advanced_page(&self, wide_fields: Axis, cx: &App) -> SettingPage {
        let export_state = self.app_state.clone();
        let log_dir_state = self.app_state.clone();
        let legacy_state = self.app_state.clone();
        let bug_state = self.app_state.clone();
        let feature_state = self.app_state.clone();
        let reset_data = self.reset_data.clone();
        let locale = &self.app_state.read(cx).locale;
        let t = |key| SharedString::from(locale.key(key));
        let export_label = t(MessageKey::ExportDiagnostics);
        let log_folder_label = t(MessageKey::OpenLogFolder);
        let legacy_label = t(MessageKey::SettingsLegacyImportScan);
        let bug_label = t(MessageKey::SettingsReportBug);
        let feature_label = t(MessageKey::SettingsRequestFeature);
        let diagnostics_group = ADVANCED.into_iter().fold(
            SettingGroup::new().item(group_header(t(MessageKey::SettingsDiagnostics), None)),
            |rows, setting| rows.item(self.item(setting, wide_fields, cx)),
        );

        SettingPage::new(t(MessageKey::SettingsTabAdvanced))
            .icon(IconName::Wrench)
            .description(t(MessageKey::SettingsAdvancedDescription))
            .group(
                diagnostics_group
                    .item(
                        SettingItem::new(
                            t(MessageKey::SettingsDiagnosticsBundle),
                            SettingField::render(move |_, _, _| {
                                let st = export_state.clone();
                                Button::new("export-diag")
                                    .cursor_pointer()
                                    .outline()
                                    .small()
                                    .label(export_label.clone())
                                    .on_click(move |_, _, cx| {
                                        let core = Arc::clone(&st.read(cx).core);
                                        core_call::fire(
                                            &core,
                                            "exporting diagnostics",
                                            |core| async move { diagnostics::export(&core).await },
                                        );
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
                                    .cursor_pointer()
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
                                    .cursor_pointer()
                                    .outline()
                                    .small()
                                    .label(legacy_label.clone())
                                    .on_click(move |_, _, cx| {
                                        let core = Arc::clone(&st.read(cx).core);
                                        core_call::fire(
                                            &core,
                                            "scanning for legacy data",
                                            |core| async move {
                                                legacy_import::scan_command(&core).await
                                            },
                                        );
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
                                    .cursor_pointer()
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
                                    .cursor_pointer()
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
                            SettingField::render(move |_, _, _| reset_data.clone()),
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
            .section(SettingSection::new(system).page(self.advanced_page(wide_fields, cx)));

        div().size_full().bg(theme::pane_bg()).child(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f17_every_setting_of_the_catalogue_is_on_exactly_one_page() {
        let laid_out: Vec<Setting> = GENERAL
            .iter()
            .chain(&INTERFACE)
            .flat_map(|group| group.settings.iter().copied())
            .chain(ADVANCED)
            .collect();
        for setting in Setting::ALL {
            let times = laid_out.iter().filter(|&&s| s == setting).count();
            assert_eq!(times, 1, "{setting:?} is on {times} pages");
        }
        assert_eq!(laid_out.len(), Setting::ALL.len());
    }
}
