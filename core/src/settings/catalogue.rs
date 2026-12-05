//! The settings of the Settings page (F4, F5, F9, F16, F17, F20): each one's
//! label, kind, range and default in one place. The page renders them and
//! [`super::validate`] checks their ranges. Remembered UI state (the item
//! table's layout, open sections, the nav drawer) is not on the page and not
//! here.

use std::ops::RangeInclusive;
use std::sync::LazyLock;

use ipc::command::SettingsPatch;
use ipc::slices::{AccentColor, AppTheme, Currency, ExitAction, ReleaseChannel, Settings};
use ipc::{Field, MessageKey};

use super::{
    AUTO_SNAPSHOT_MINUTES, GLASS_OPACITY, PRICE_THRESHOLD, TOTAL_PRICE_THRESHOLD, UI_SCALE,
    UI_SCALE_STEP,
};

/// A setting of the Settings page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Setting {
    AutoSnapshot,
    AutoSnapshotMinutes,
    ExitAction,
    ReleaseChannel,
    LowConfidencePricing,
    PriceThreshold,
    ExemptLifeforceAndMarkers,
    TotalPriceThreshold,
    Currency,
    UiScale,
    Theme,
    AccentColor,
    GlassOpacity,
    SmoothScrolling,
    DebugMode,
}

/// What the page shows of a setting and how a change becomes a patch.
pub struct SettingSpec {
    pub label: MessageKey,
    pub help: MessageKey,
    pub kind: SettingKind,
}

pub enum SettingKind {
    Switch {
        get: fn(&Settings) -> bool,
        set: fn(bool) -> SettingsPatch,
    },
    Number(NumberSetting),
    /// One of `options`, each an id and its label.
    Choice {
        options: Vec<(&'static str, MessageKey)>,
        get: fn(&Settings) -> &'static str,
        /// `None` for an id that is not one of `options`.
        set: fn(&str) -> Option<SettingsPatch>,
    },
}

pub struct NumberSetting {
    pub range: RangeInclusive<f64>,
    /// What one step of the number field adds.
    pub step: f64,
    /// The field a value out of range fails on.
    pub field: Field,
    pub get: fn(&Settings) -> f64,
    /// The patch for a value in range, rounded as the setting stores it.
    set: fn(f64) -> SettingsPatch,
    /// The value `patch` sets.
    pub(super) in_patch: fn(&SettingsPatch) -> Option<f64>,
}

impl NumberSetting {
    /// The patch for `value`, brought into range first.
    pub fn patch(&self, value: f64) -> SettingsPatch {
        (self.set)(value.clamp(*self.range.start(), *self.range.end()))
    }
}

static DEFAULTS: LazyLock<Settings> = LazyLock::new(Settings::default);

/// Every setting's default, built once.
pub fn defaults() -> &'static Settings {
    &DEFAULTS
}

impl Setting {
    /// Every setting, in the order of the page.
    pub const ALL: [Self; 15] = [
        Self::AutoSnapshot,
        Self::AutoSnapshotMinutes,
        Self::ExitAction,
        Self::ReleaseChannel,
        Self::LowConfidencePricing,
        Self::PriceThreshold,
        Self::ExemptLifeforceAndMarkers,
        Self::TotalPriceThreshold,
        Self::Currency,
        Self::UiScale,
        Self::Theme,
        Self::AccentColor,
        Self::GlassOpacity,
        Self::SmoothScrolling,
        Self::DebugMode,
    ];

    pub fn spec(self) -> SettingSpec {
        use MessageKey as K;
        let (label, help, kind) = match self {
            Self::AutoSnapshot => (
                K::SettingsAutoSnapshot,
                K::SettingsAutoSnapshotHelp,
                SettingKind::Switch {
                    get: |s| s.auto_snapshot,
                    set: |on| SettingsPatch {
                        auto_snapshot: Some(on),
                        ..SettingsPatch::default()
                    },
                },
            ),
            Self::AutoSnapshotMinutes => (
                K::SettingsAutoSnapshotMinutes,
                K::SettingsAutoSnapshotMinutesHelp,
                SettingKind::Number(NumberSetting {
                    range: whole(&AUTO_SNAPSHOT_MINUTES),
                    step: 5.0,
                    field: Field::AutoSnapshotMinutes,
                    get: |s| f64::from(s.auto_snapshot_minutes),
                    set: |minutes| SettingsPatch {
                        auto_snapshot_minutes: Some(minutes.round() as u32),
                        ..SettingsPatch::default()
                    },
                    in_patch: |p| p.auto_snapshot_minutes.map(f64::from),
                }),
            ),
            Self::ExitAction => (
                K::SettingsExitAction,
                K::SettingsExitActionHelp,
                choice(
                    &EXIT_ACTIONS,
                    |s| id(&EXIT_ACTIONS, s.exit_action),
                    |id| {
                        pick(&EXIT_ACTIONS, id).map(|action| SettingsPatch {
                            exit_action: Some(action),
                            ..SettingsPatch::default()
                        })
                    },
                ),
            ),
            Self::ReleaseChannel => (
                K::SettingsReleaseChannel,
                K::SettingsReleaseChannelNote,
                choice(
                    &RELEASE_CHANNELS,
                    |s| id(&RELEASE_CHANNELS, s.release_channel),
                    |id| {
                        pick(&RELEASE_CHANNELS, id).map(|channel| SettingsPatch {
                            release_channel: Some(channel),
                            ..SettingsPatch::default()
                        })
                    },
                ),
            ),
            Self::LowConfidencePricing => (
                K::SettingsLowConfidencePricing,
                K::SettingsLowConfidencePricingHelp,
                SettingKind::Switch {
                    get: |s| s.low_confidence_pricing,
                    set: |on| SettingsPatch {
                        low_confidence_pricing: Some(on),
                        ..SettingsPatch::default()
                    },
                },
            ),
            Self::PriceThreshold => (
                K::SettingsPriceThreshold,
                K::SettingsPriceThresholdHelp,
                SettingKind::Number(NumberSetting {
                    range: PRICE_THRESHOLD,
                    step: 0.5,
                    field: Field::PriceThreshold,
                    get: |s| s.price_threshold,
                    set: |chaos| SettingsPatch {
                        price_threshold: Some(chaos),
                        ..SettingsPatch::default()
                    },
                    in_patch: |p| p.price_threshold,
                }),
            ),
            Self::ExemptLifeforceAndMarkers => (
                K::SettingsExemptLifeforceAndMarkers,
                K::SettingsExemptLifeforceAndMarkersHelp,
                SettingKind::Switch {
                    get: |s| s.exempt_lifeforce_and_markers,
                    set: |on| SettingsPatch {
                        exempt_lifeforce_and_markers: Some(on),
                        ..SettingsPatch::default()
                    },
                },
            ),
            Self::TotalPriceThreshold => (
                K::SettingsTotalPriceThreshold,
                K::SettingsTotalPriceThresholdHelp,
                SettingKind::Number(NumberSetting {
                    range: TOTAL_PRICE_THRESHOLD,
                    step: 5.0,
                    field: Field::TotalPriceThreshold,
                    get: |s| s.total_price_threshold,
                    set: |chaos| SettingsPatch {
                        total_price_threshold: Some(chaos),
                        ..SettingsPatch::default()
                    },
                    in_patch: |p| p.total_price_threshold,
                }),
            ),
            Self::Currency => (
                K::SettingsDisplayCurrency,
                K::SettingsDisplayCurrencyHelp,
                choice(
                    &CURRENCIES,
                    |s| id(&CURRENCIES, s.currency),
                    |id| {
                        pick(&CURRENCIES, id).map(|currency| SettingsPatch {
                            currency: Some(currency),
                            ..SettingsPatch::default()
                        })
                    },
                ),
            ),
            Self::UiScale => (
                K::SettingsUiScale,
                K::SettingsUiScaleHelp,
                SettingKind::Number(NumberSetting {
                    range: whole(&UI_SCALE),
                    step: f64::from(UI_SCALE_STEP),
                    field: Field::UiScale,
                    get: |s| f64::from(s.ui_scale),
                    set: |pct| {
                        let step = f64::from(UI_SCALE_STEP);
                        SettingsPatch {
                            ui_scale: Some(((pct / step).round() * step) as u32),
                            ..SettingsPatch::default()
                        }
                    },
                    in_patch: |p| p.ui_scale.map(f64::from),
                }),
            ),
            Self::Theme => (
                K::SettingsTheme,
                K::SettingsThemeHelp,
                choice(
                    &THEMES,
                    |s| id(&THEMES, s.theme),
                    |id| {
                        pick(&THEMES, id).map(|theme| SettingsPatch {
                            theme: Some(theme),
                            ..SettingsPatch::default()
                        })
                    },
                ),
            ),
            Self::AccentColor => (
                K::SettingsAccentColor,
                K::SettingsAccentColorHelp,
                choice(
                    &ACCENT_COLORS,
                    |s| id(&ACCENT_COLORS, s.accent_color),
                    |id| {
                        pick(&ACCENT_COLORS, id).map(|accent| SettingsPatch {
                            accent_color: Some(accent),
                            ..SettingsPatch::default()
                        })
                    },
                ),
            ),
            Self::GlassOpacity => (
                K::SettingsGlassOpacity,
                K::SettingsGlassOpacityHelp,
                SettingKind::Number(NumberSetting {
                    range: whole(&GLASS_OPACITY),
                    step: 5.0,
                    field: Field::GlassOpacity,
                    get: |s| f64::from(s.glass_opacity),
                    set: |pct| SettingsPatch {
                        glass_opacity: Some(pct.round() as u32),
                        ..SettingsPatch::default()
                    },
                    in_patch: |p| p.glass_opacity.map(f64::from),
                }),
            ),
            Self::SmoothScrolling => (
                K::SettingsSmoothScrolling,
                K::SettingsSmoothScrollingHelp,
                SettingKind::Switch {
                    get: |s| s.smooth_scrolling,
                    set: |on| SettingsPatch {
                        smooth_scrolling: Some(on),
                        ..SettingsPatch::default()
                    },
                },
            ),
            Self::DebugMode => (
                K::SettingsDebugMode,
                K::SettingsDebugModeNote,
                SettingKind::Switch {
                    get: |s| s.debug_mode,
                    set: |on| SettingsPatch {
                        debug_mode: Some(on),
                        ..SettingsPatch::default()
                    },
                },
            ),
        };
        SettingSpec { label, help, kind }
    }
}

impl SettingSpec {
    /// Whether `settings` holds this setting's default.
    pub fn is_default(&self, settings: &Settings) -> bool {
        match &self.kind {
            SettingKind::Switch { get, .. } => get(settings) == get(&DEFAULTS),
            SettingKind::Number(number) => (number.get)(settings) == (number.get)(&DEFAULTS),
            SettingKind::Choice { get, .. } => get(settings) == get(&DEFAULTS),
        }
    }

    /// The patch that sets this setting back to its default.
    pub fn reset(&self) -> SettingsPatch {
        match &self.kind {
            SettingKind::Switch { get, set } => set(get(&DEFAULTS)),
            SettingKind::Number(number) => number.patch((number.get)(&DEFAULTS)),
            // The default's id is always one of the options.
            SettingKind::Choice { get, set, .. } => set(get(&DEFAULTS)).unwrap_or_default(),
        }
    }
}

const EXIT_ACTIONS: [(ExitAction, &str, MessageKey); 2] = [
    (
        ExitAction::MinimizeToTray,
        "tray",
        MessageKey::SettingsExitActionMinimizeToTray,
    ),
    (ExitAction::Exit, "exit", MessageKey::SettingsExitActionExit),
];

const RELEASE_CHANNELS: [(ReleaseChannel, &str, MessageKey); 2] = [
    (
        ReleaseChannel::Latest,
        "latest",
        MessageKey::SettingsReleaseChannelLatest,
    ),
    (
        ReleaseChannel::Beta,
        "beta",
        MessageKey::SettingsReleaseChannelBeta,
    ),
];

const CURRENCIES: [(Currency, &str, MessageKey); 3] = [
    (Currency::Chaos, "chaos", MessageKey::SettingsCurrencyChaos),
    (
        Currency::Exalted,
        "exalted",
        MessageKey::SettingsCurrencyExalted,
    ),
    (
        Currency::Divine,
        "divine",
        MessageKey::SettingsCurrencyDivine,
    ),
];

const THEMES: [(AppTheme, &str, MessageKey); 2] = [
    (
        AppTheme::ExilenceDark,
        "exilence_dark",
        MessageKey::SettingsThemeExilenceDark,
    ),
    (
        AppTheme::ModernDark,
        "modern_dark",
        MessageKey::SettingsThemeModernDark,
    ),
];

const ACCENT_COLORS: [(AccentColor, &str, MessageKey); 7] = [
    (AccentColor::Pink, "pink", MessageKey::SettingsAccentPink),
    (AccentColor::Blue, "blue", MessageKey::SettingsAccentBlue),
    (
        AccentColor::Purple,
        "purple",
        MessageKey::SettingsAccentPurple,
    ),
    (AccentColor::Red, "red", MessageKey::SettingsAccentRed),
    (AccentColor::Amber, "amber", MessageKey::SettingsAccentAmber),
    (
        AccentColor::Emerald,
        "emerald",
        MessageKey::SettingsAccentEmerald,
    ),
    (
        AccentColor::Neutral,
        "neutral",
        MessageKey::SettingsAccentNeutral,
    ),
];

fn choice<T>(
    table: &[(T, &'static str, MessageKey)],
    get: fn(&Settings) -> &'static str,
    set: fn(&str) -> Option<SettingsPatch>,
) -> SettingKind {
    SettingKind::Choice {
        options: table.iter().map(|&(_, id, label)| (id, label)).collect(),
        get,
        set,
    }
}

/// The id of `value` in `table`: the tables list every variant, which
/// `f4_f5_f17_each_page_setting_takes_its_bounds_or_options_and_resets_to_its_default`
/// checks through `get` after `set`.
fn id<T: PartialEq>(table: &[(T, &'static str, MessageKey)], value: T) -> &'static str {
    table
        .iter()
        .find(|(option, _, _)| *option == value)
        .map_or("", |&(_, id, _)| id)
}

fn pick<T: Copy>(table: &[(T, &'static str, MessageKey)], id: &str) -> Option<T> {
    table
        .iter()
        .find(|(_, option, _)| *option == id)
        .map(|&(value, _, _)| value)
}

fn whole(range: &RangeInclusive<u32>) -> RangeInclusive<f64> {
    f64::from(*range.start())..=f64::from(*range.end())
}
