//! Color palettes and PoE rarity colors for Exilence Dark and Modern Dark themes.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{
    App, Background, Hsla, Pixels, Window, WindowBackgroundAppearance, linear_color_stop,
    linear_gradient, px, rgb, rgba,
};
use ipc::MessageKey;
use serde::{Deserialize, Serialize};

/// Selectable dark theme preset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppTheme {
    #[default]
    ExilenceDark,
    ModernDark,
}

/// Platforms whose compositor blurs behind translucent windows (Windows Acrylic / macOS Vibrancy / Wayland blur).
pub const GLASS_PLATFORM: bool = cfg!(any(
    target_os = "macos",
    target_os = "windows",
    target_os = "linux"
));
/// Default Modern Dark glass opacity percentage (`10..=100`).
pub const DEFAULT_GLASS_OPACITY_PCT: u8 = 40;

static ACTIVE_THEME: AtomicU8 = AtomicU8::new(0);
static MODERN_DARK_OPACITY: AtomicU8 = AtomicU8::new(DEFAULT_GLASS_OPACITY_PCT);
static MODERN_DARK_ACCENT: AtomicU8 = AtomicU8::new(0);
/// The UI scale percentage (F17); the `settings` slice sets it.
static UI_SCALE_PCT: AtomicU32 = AtomicU32::new(100);
/// The rem size at 100 % UI scale, gpui-component's default font size.
const BASE_REM_PX: f32 = 16.0;

/// The UI scale percentage (F17), `100` by default.
pub fn ui_scale_pct() -> u32 {
    UI_SCALE_PCT.load(Ordering::Relaxed)
}

/// `n` pixels at 100 % UI scale, scaled by the UI scale (F17). Sizes that
/// follow the UI scale use it in place of `px`; rem sizes (`h_8`, `text_sm`,
/// …) follow it through the rem size.
pub fn ui_px(n: f32) -> Pixels {
    px(n * ui_scale_pct() as f32 / 100.0)
}

/// `p` in the units [`ui_px`] takes: pixels at 100 % UI scale.
pub fn unscaled(p: Pixels) -> f32 {
    f32::from(p) * 100.0 / ui_scale_pct() as f32
}

/// Sets the UI scale percentage; `true` when it changed.
fn set_ui_scale(pct: u32) -> bool {
    UI_SCALE_PCT.swap(pct, Ordering::Relaxed) != pct
}

/// Applies the UI scale `pct` (F17) to every window: the rem size changes
/// and every window redraws, so [`ui_px`] sizes follow.
pub fn apply_ui_scale(pct: u32, cx: &mut App) {
    if set_ui_scale(pct) {
        Theme::global_mut(cx).font_size = ui_px(BASE_REM_PX);
        cx.refresh_windows();
    }
}

/// Selectable accent colors for `ModernDark`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccentColor {
    #[default]
    Pink,
    Blue,
    Purple,
    Red,
    Amber,
    Emerald,
    Neutral,
}

impl AccentColor {
    pub const ALL: [Self; 7] = [
        Self::Pink,
        Self::Blue,
        Self::Purple,
        Self::Red,
        Self::Amber,
        Self::Emerald,
        Self::Neutral,
    ];

    /// The color's name in the locale resources.
    pub fn message_key(self) -> MessageKey {
        match self {
            Self::Pink => MessageKey::SettingsAccentPink,
            Self::Blue => MessageKey::SettingsAccentBlue,
            Self::Purple => MessageKey::SettingsAccentPurple,
            Self::Red => MessageKey::SettingsAccentRed,
            Self::Amber => MessageKey::SettingsAccentAmber,
            Self::Emerald => MessageKey::SettingsAccentEmerald,
            Self::Neutral => MessageKey::SettingsAccentNeutral,
        }
    }

    pub fn swatch(self) -> Hsla {
        rgb(self.palette().2).into()
    }

    fn palette(self) -> (u32, u32, u32, u32, u32) {
        match self {
            Self::Pink => (
                PRIMARY_MAIN_HEX,
                PRIMARY_DARK_HEX,
                PRIMARY_LIGHT_HEX,
                PRIMARY_LIGHTER_HEX,
                0xe91e6338,
            ),
            Self::Blue => (
                MC_PRIMARY_MAIN_HEX,
                MC_PRIMARY_DARK_HEX,
                MC_PRIMARY_LIGHT_HEX,
                MC_PRIMARY_LIGHTER_HEX,
                0x4da3f538,
            ),
            Self::Purple => (0x7c4dff, 0x5c35cc, 0x9b72ff, 0xb799ff, 0x9b72ff38),
            Self::Red => (0xd32f2f, 0x9a1f1f, 0xef5350, 0xf67c79, 0xef535038),
            Self::Amber => (0xd97706, 0x9c5304, 0xf59e0b, 0xfbbf24, 0xf59e0b38),
            Self::Emerald => (0x059669, 0x046c4e, 0x10b981, 0x34d399, 0x10b98138),
            Self::Neutral => (0x52525b, 0x3f3f46, 0xa1a1aa, 0xe4e4e7, 0xa1a1aa30),
        }
    }
}

/// Returns the active `ModernDark` accent color (default `Pink`).
pub fn accent() -> AccentColor {
    match MODERN_DARK_ACCENT.load(Ordering::Relaxed) {
        1 => AccentColor::Blue,
        2 => AccentColor::Purple,
        3 => AccentColor::Red,
        4 => AccentColor::Amber,
        5 => AccentColor::Emerald,
        6 => AccentColor::Neutral,
        _ => AccentColor::Pink,
    }
}

/// Sets the active `ModernDark` accent color.
pub fn set_accent(color: AccentColor) {
    let code = match color {
        AccentColor::Pink => 0,
        AccentColor::Blue => 1,
        AccentColor::Purple => 2,
        AccentColor::Red => 3,
        AccentColor::Amber => 4,
        AccentColor::Emerald => 5,
        AccentColor::Neutral => 6,
    };
    MODERN_DARK_ACCENT.store(code, Ordering::Relaxed);
}

/// Returns the Modern Dark glass opacity percentage (`10..=100`, default `40`).
pub fn glass_opacity_pct() -> u8 {
    MODERN_DARK_OPACITY.load(Ordering::Relaxed)
}

/// Sets the Modern Dark glass opacity percentage, clamped to `10..=100`.
pub fn set_glass_opacity_pct(pct: u8) {
    MODERN_DARK_OPACITY.store(pct.clamp(10, 100), Ordering::Relaxed);
}

fn glass_alpha(base_alpha: f32) -> f32 {
    let pct = glass_opacity_pct();
    if pct == DEFAULT_GLASS_OPACITY_PCT {
        return base_alpha;
    }
    let p = f32::from(pct);
    let def = f32::from(DEFAULT_GLASS_OPACITY_PCT);
    if p < def {
        base_alpha * (p / def)
    } else {
        base_alpha + (1.0 - base_alpha) * ((p - def) / (100.0 - def))
    }
}

fn glass(hex: u32, base_alpha: f32) -> Hsla {
    let mut c: Hsla = rgb(hex).into();
    c.a = glass_alpha(base_alpha);
    c
}

/// Returns the active UI theme preset.
pub fn current() -> AppTheme {
    match ACTIVE_THEME.load(Ordering::Relaxed) {
        1 => AppTheme::ModernDark,
        _ => AppTheme::ExilenceDark,
    }
}

/// Sets the active UI theme preset.
pub fn set_current(preset: AppTheme) {
    let code = match preset {
        AppTheme::ExilenceDark => 0,
        AppTheme::ModernDark => 1,
    };
    ACTIVE_THEME.store(code, Ordering::Relaxed);
}

/// Window backdrop matching the active theme preset.
pub fn window_backdrop() -> WindowBackgroundAppearance {
    if current() == AppTheme::ModernDark && GLASS_PLATFORM {
        WindowBackgroundAppearance::Blurred
    } else {
        WindowBackgroundAppearance::Opaque
    }
}

pub const TITLE_BAR_HEX: u32 = 0x000000;
pub const BACKGROUND_HEX: u32 = 0x151515;
pub const PAPER_HEX: u32 = 0x202020;
pub const POPOVER_BG_HEX: u32 = 0x2c2c2c;
pub const WIDGET_BG_HEX: u32 = 0x1e1e1e;
pub const PRIMARY_MAIN_HEX: u32 = 0xa31545;
pub const PRIMARY_DARK_HEX: u32 = 0x720e30;
pub const PRIMARY_LIGHT_HEX: u32 = 0xe91e63;
pub const PRIMARY_LIGHTER_HEX: u32 = 0xff2e75;
pub const TOOLBAR_END_HEX: u32 = 0x280310;
pub const TOOLBAR_DIVIDER_HEX: u32 = 0x4e4e4e;
pub const CURRENCY_GOLD_HEX: u32 = 0xad904b;
pub const POSITIVE_HEX: u32 = 0x43a047;
pub const NEGATIVE_HEX: u32 = 0xd32f2f;
pub const TEXT_SECONDARY_HEX: u32 = 0x8e8e8e;

// Modern Dark palette tokens.
pub const MC_TITLE_BAR_HEX: u32 = 0x0b0b0c;
pub const MC_BACKGROUND_HEX: u32 = 0x141414;
pub const MC_PAPER_HEX: u32 = 0x1b1b1d;
pub const MC_POPOVER_BG_HEX: u32 = 0x222227;
pub const MC_WIDGET_BG_HEX: u32 = 0x171719;
pub const MC_PRIMARY_MAIN_HEX: u32 = 0x2b7bd6;
pub const MC_PRIMARY_DARK_HEX: u32 = 0x1e5ba3;
pub const MC_PRIMARY_LIGHT_HEX: u32 = 0x4da3f5;
pub const MC_PRIMARY_LIGHTER_HEX: u32 = 0x74b8f8;
pub const MC_TOOLBAR_START_HEX: u32 = 0x1a1d24;
pub const MC_TOOLBAR_END_HEX: u32 = 0x141416;
pub const MC_TOOLBAR_DIVIDER_HEX: u32 = 0x2e3138;
pub const MC_FOREGROUND_HEX: u32 = 0xdadada;
pub const MC_TEXT_SECONDARY_HEX: u32 = 0x858585;

pub fn title_bar() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => rgb(TITLE_BAR_HEX).into(),
        AppTheme::ModernDark if GLASS_PLATFORM => glass(0x09090c, 0x5c as f32 / 255.0),
        AppTheme::ModernDark => rgb(MC_TITLE_BAR_HEX).into(),
    }
}

pub fn shell_bg() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => background(),
        AppTheme::ModernDark if GLASS_PLATFORM => glass(0x101014, 0x66 as f32 / 255.0),
        AppTheme::ModernDark => rgb(0x181818).into(),
    }
}

pub fn background() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => rgb(BACKGROUND_HEX).into(),
        AppTheme::ModernDark if GLASS_PLATFORM => glass(0x0b0b0e, 0x47 as f32 / 255.0),
        AppTheme::ModernDark => rgb(MC_BACKGROUND_HEX).into(),
    }
}

pub fn pane_bg() -> Hsla {
    match current() {
        AppTheme::ModernDark if GLASS_PLATFORM => rgba(0x00000000).into(),
        _ => background(),
    }
}

pub fn paper() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => rgb(PAPER_HEX).into(),
        AppTheme::ModernDark if GLASS_PLATFORM => glass(0x18181e, 0x66 as f32 / 255.0),
        AppTheme::ModernDark => rgb(MC_PAPER_HEX).into(),
    }
}

pub fn popover_bg() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => rgb(POPOVER_BG_HEX).into(),
        AppTheme::ModernDark => rgb(MC_POPOVER_BG_HEX).into(),
    }
}

/// Opaque surface for floating modals, drawers, and toasts.
pub fn modal_bg() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => rgb(PAPER_HEX).into(),
        AppTheme::ModernDark => rgb(0x1c1c21).into(),
    }
}

/// Opaque field-box surface inside modals so inputs and selects contrast clearly.
pub fn modal_field_bg() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => rgb(BACKGROUND_HEX).into(),
        AppTheme::ModernDark => rgb(0x131317).into(),
    }
}

/// Darker recessed fill for text inputs in Exilence Dark; `None` keeps Modern Dark's default.
pub fn input_bg() -> Option<Hsla> {
    match current() {
        AppTheme::ExilenceDark => Some(rgb(BACKGROUND_HEX).into()),
        AppTheme::ModernDark => None,
    }
}

/// Dark scrim behind open modals.
pub fn modal_backdrop() -> Hsla {
    rgba(0x000000b8).into()
}

pub fn widget_bg() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => rgb(WIDGET_BG_HEX).into(),
        AppTheme::ModernDark if GLASS_PLATFORM => glass(0x121216, 0x52 as f32 / 255.0),
        AppTheme::ModernDark => rgb(MC_WIDGET_BG_HEX).into(),
    }
}

pub fn primary_main() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => rgb(PRIMARY_MAIN_HEX).into(),
        AppTheme::ModernDark => rgb(accent().palette().0).into(),
    }
}

pub fn primary_light() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => rgb(PRIMARY_LIGHT_HEX).into(),
        AppTheme::ModernDark => rgb(accent().palette().2).into(),
    }
}

pub fn primary_lighter() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => rgb(PRIMARY_LIGHTER_HEX).into(),
        AppTheme::ModernDark => rgb(accent().palette().3).into(),
    }
}

pub fn toolbar_divider() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => rgb(TOOLBAR_DIVIDER_HEX).into(),
        AppTheme::ModernDark => rgb(MC_TOOLBAR_DIVIDER_HEX).into(),
    }
}

pub fn currency_gold() -> Hsla {
    rgb(CURRENCY_GOLD_HEX).into()
}

pub fn positive() -> Hsla {
    rgb(POSITIVE_HEX).into()
}

pub fn negative() -> Hsla {
    rgb(NEGATIVE_HEX).into()
}

pub fn text_secondary() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => rgb(TEXT_SECONDARY_HEX).into(),
        AppTheme::ModernDark => rgb(MC_TEXT_SECONDARY_HEX).into(),
    }
}

pub fn border_subtle() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => rgba(0xffffff1f).into(),
        AppTheme::ModernDark => rgba(0xebebeb1a).into(),
    }
}

pub fn widget_divider() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => rgba(0xffffff33).into(),
        AppTheme::ModernDark => rgba(0xebebeb2b).into(),
    }
}

pub fn nav_active_bg() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => rgba(0xe91e634d).into(),
        AppTheme::ModernDark => rgba(accent().palette().4).into(),
    }
}

/// Toolbar gradient matching the active theme preset.
pub fn toolbar_gradient() -> Background {
    match current() {
        AppTheme::ExilenceDark => linear_gradient(
            90.0,
            linear_color_stop(rgb(PRIMARY_DARK_HEX), 0.0),
            linear_color_stop(rgb(TOOLBAR_END_HEX), 1.0),
        ),
        AppTheme::ModernDark if GLASS_PLATFORM => linear_gradient(
            90.0,
            linear_color_stop(glass(0x181c24, 0x6e as f32 / 255.0), 0.0),
            linear_color_stop(glass(0x101218, 0x52 as f32 / 255.0), 1.0),
        ),
        AppTheme::ModernDark => linear_gradient(
            90.0,
            linear_color_stop(rgb(MC_TOOLBAR_START_HEX), 0.0),
            linear_color_stop(rgb(MC_TOOLBAR_END_HEX), 1.0),
        ),
    }
}

/// PoE item rarity color from `frame_type`.
pub fn rarity_color(frame_type: u32) -> Hsla {
    let hex = match frame_type {
        0 => 0xc0c0c0,
        1 => 0x8888ff,
        2 => 0xebeb57,
        3 => 0xda7a36,
        4 => 0x1ba29b,
        5 => 0xad904b,
        6 => 0xc0c0c0,
        7 => 0x6eb930,
        8 => 0xffffff,
        9 => 0x82ad6a,
        _ => 0xc0c0c0,
    };
    rgb(hex).into()
}

/// Applies the selected dark theme preset globally.
pub fn apply(preset: AppTheme, window: Option<&mut Window>, cx: &mut App) {
    set_current(preset);
    if let Some(win) = window {
        win.set_background_appearance(window_backdrop());
    }
    let (primary_dark, fg_hex) = match preset {
        AppTheme::ExilenceDark => (PRIMARY_DARK_HEX, 0xdedede),
        AppTheme::ModernDark => (accent().palette().1, MC_FOREGROUND_HEX),
    };
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        theme.radius = px(4.0);
        theme.window_radius = px(8.0);
        theme.font_size = ui_px(BASE_REM_PX);
        let c = &mut theme.colors;
        c.window_border = border_subtle();
        c.background = pane_bg();
        c.group_box = paper();
        c.group_box_foreground = rgb(fg_hex).into();
        c.sidebar = shell_bg();
        c.sidebar_foreground = rgb(fg_hex).into();
        c.sidebar_border = border_subtle();
        c.sidebar_accent = nav_active_bg();
        c.sidebar_accent_foreground = rgb(fg_hex).into();
        c.popover = popover_bg();
        c.border = rgba(0xffffff21).into();
        c.input = match preset {
            AppTheme::ExilenceDark => rgba(0xffffff38).into(),
            AppTheme::ModernDark => rgba(0xebebeb38).into(),
        };
        c.foreground = rgb(fg_hex).into();
        c.muted_foreground = text_secondary();
        c.primary = primary_main();
        c.primary_hover = primary_light();
        c.primary_active = rgb(primary_dark).into();
        c.primary_foreground = rgb(fg_hex).into();
        c.button_primary = primary_main();
        c.button_primary_hover = primary_light();
        c.button_primary_active = rgb(primary_dark).into();
        c.button_primary_foreground = rgb(fg_hex).into();
        c.secondary = rgba(0xffffff14).into();
        c.secondary_hover = rgba(0xffffff1f).into();
        c.accent = nav_active_bg();
        c.success = positive();
        c.danger = negative();
        c.danger_foreground = rgb(fg_hex).into();
        c.button_danger_foreground = rgb(fg_hex).into();
        c.switch = rgba(0xffffff1a).into();
        c.switch_thumb = primary_lighter();
        c.chart_1 = primary_light();
        c.chart_2 = currency_gold();
        c.table = widget_bg();
        c.table_head = paper();
        c.table_head_foreground = rgb(fg_hex).into();
        c.table_even = rgba(0xffffff05).into();
        c.table_hover = rgba(0xffffff0d).into();
        c.table_active = nav_active_bg();
        c.ring = primary_light();
    });
}

const PREFS_FILE: &str = "ui-prefs.json";

/// Persisted GPUI appearance preferences stored alongside `window-state.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPrefs {
    pub theme: AppTheme,
    pub accent: AccentColor,
    pub glass_opacity_pct: u8,
    pub smooth_scrolling: bool,
}

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            theme: AppTheme::ExilenceDark,
            accent: AccentColor::Pink,
            glass_opacity_pct: DEFAULT_GLASS_OPACITY_PCT,
            smooth_scrolling: true,
        }
    }
}

/// Loads `ui-prefs.json` from `data_dir`, falling back to defaults if missing or invalid.
pub fn load_prefs(data_dir: &Path) -> UiPrefs {
    let Ok(bytes) = fs::read(data_dir.join(PREFS_FILE)) else {
        return UiPrefs::default();
    };
    let mut prefs = serde_json::from_slice::<UiPrefs>(&bytes).unwrap_or_default();
    prefs.glass_opacity_pct = prefs.glass_opacity_pct.clamp(10, 100);
    prefs
}

/// Saves `prefs` to `data_dir/ui-prefs.json`.
pub fn save_prefs(data_dir: &Path, prefs: &UiPrefs) -> io::Result<()> {
    fs::create_dir_all(data_dir)?;
    let mut sanitized = prefs.clone();
    sanitized.glass_opacity_pct = sanitized.glass_opacity_pct.clamp(10, 100);
    let json = serde_json::to_vec_pretty(&sanitized).map_err(io::Error::other)?;
    fs::write(data_dir.join(PREFS_FILE), json)
}

/// Saves the current in-memory appearance settings to `data_dir/ui-prefs.json`.
pub fn save_current_prefs(data_dir: &Path) {
    let prefs = UiPrefs {
        theme: current(),
        accent: accent(),
        glass_opacity_pct: glass_opacity_pct(),
        smooth_scrolling: crate::smooth_scroll::is_enabled(),
    };
    if let Err(err) = save_prefs(data_dir, &prefs) {
        log::warn!("cannot save UI preferences: {err}");
    }
}

/// Loads saved appearance preferences and applies them at startup.
pub fn init_from_prefs(data_dir: &Path, cx: &mut App) {
    let prefs = load_prefs(data_dir);
    set_accent(prefs.accent);
    set_glass_opacity_pct(prefs.glass_opacity_pct);
    crate::smooth_scroll::set_enabled(prefs.smooth_scrolling);
    apply(prefs.theme, None, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rarity_color_maps_known_and_fallback_frame_types() {
        assert_eq!(rarity_color(3), rgb(0xda7a36).into());
        assert_eq!(rarity_color(5), currency_gold());
        assert_eq!(rarity_color(99), rarity_color(0));
    }

    #[test]
    fn modern_dark_preset_switches_palette_and_backdrop() {
        set_current(AppTheme::ModernDark);
        let expected_bg: Hsla = if GLASS_PLATFORM {
            rgba(0x0b0b0e47).into()
        } else {
            rgb(MC_BACKGROUND_HEX).into()
        };
        let expected_pane: Hsla = if GLASS_PLATFORM {
            rgba(0x00000000).into()
        } else {
            expected_bg
        };
        assert_eq!(background(), expected_bg);
        assert_eq!(pane_bg(), expected_pane);
        assert_eq!(modal_bg().a, 1.0);
        assert_eq!(modal_field_bg().a, 1.0);
        assert_eq!(input_bg(), None);
        assert_eq!(accent(), AccentColor::Pink);
        assert_eq!(primary_light(), rgb(PRIMARY_LIGHT_HEX).into());
        set_accent(AccentColor::Blue);
        assert_eq!(primary_light(), rgb(MC_PRIMARY_LIGHT_HEX).into());
        set_accent(AccentColor::Pink);
        assert_eq!(
            window_backdrop(),
            if GLASS_PLATFORM {
                WindowBackgroundAppearance::Blurred
            } else {
                WindowBackgroundAppearance::Opaque
            }
        );
        set_current(AppTheme::ExilenceDark);
        assert_eq!(input_bg(), Some(rgb(BACKGROUND_HEX).into()));
    }

    #[test]
    fn glass_opacity_scales_default_low_and_opaque() {
        assert_eq!(glass_opacity_pct(), DEFAULT_GLASS_OPACITY_PCT);
        assert_eq!(glass_alpha(0.4), 0.4);
        set_glass_opacity_pct(100);
        assert_eq!(glass_alpha(0.4), 1.0);
        set_glass_opacity_pct(20);
        assert!((glass_alpha(0.4) - 0.2).abs() < 1e-6);
        set_glass_opacity_pct(0);
        assert_eq!(glass_opacity_pct(), 10);
        set_glass_opacity_pct(DEFAULT_GLASS_OPACITY_PCT);
    }

    #[test]
    fn f17_ui_scale_maps_to_rem_and_ui_px_sizes() {
        assert!(!set_ui_scale(100));
        assert!(set_ui_scale(120));
        assert_eq!(ui_px(10.), px(12.));
        assert_eq!(ui_px(BASE_REM_PX), px(19.2));
        assert_eq!(unscaled(px(1200.)), 1000.);
        assert!(set_ui_scale(50));
        assert_eq!(ui_px(BASE_REM_PX), px(8.));
        set_ui_scale(100);
    }

    #[test]
    fn ui_prefs_round_trip_and_fallback_work() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_prefs(dir.path()), UiPrefs::default());

        let prefs = UiPrefs {
            theme: AppTheme::ModernDark,
            accent: AccentColor::Purple,
            glass_opacity_pct: 65,
            smooth_scrolling: false,
        };
        save_prefs(dir.path(), &prefs).unwrap();
        assert_eq!(load_prefs(dir.path()), prefs);

        fs::write(dir.path().join(PREFS_FILE), b"{bad json").unwrap();
        assert_eq!(load_prefs(dir.path()), UiPrefs::default());
    }
}
