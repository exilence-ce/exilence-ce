//! Color palettes and PoE rarity colors for Exilence Dark and Modern Dark themes.

use std::sync::atomic::{AtomicU8, Ordering};

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{
    App, Background, Hsla, Window, WindowBackgroundAppearance, linear_color_stop,
    linear_gradient, px, rgb, rgba,
};

/// Selectable dark theme preset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AppTheme {
    #[default]
    ExilenceDark,
    ModernDark,
}

/// Platforms whose compositor blurs behind translucent windows (Windows Acrylic / macOS Vibrancy / Wayland blur).
pub const GLASS_PLATFORM: bool =
    cfg!(any(target_os = "macos", target_os = "windows", target_os = "linux"));
/// Default Modern Dark glass opacity percentage (`10..=100`).
pub const DEFAULT_GLASS_OPACITY_PCT: u8 = 40;

static ACTIVE_THEME: AtomicU8 = AtomicU8::new(0);
static MODERN_DARK_OPACITY: AtomicU8 = AtomicU8::new(DEFAULT_GLASS_OPACITY_PCT);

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
pub const TEXT_SECONDARY_HEX: u32 = 0xc2c2c2;

// Modern Dark (MonoCode GPUI) palette tokens (hardbeat920/monocode).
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
pub const MC_FOREGROUND_HEX: u32 = 0xebebeb;
pub const MC_TEXT_SECONDARY_HEX: u32 = 0x969696;

pub fn title_bar() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => rgb(TITLE_BAR_HEX).into(),
        // shortcut: KWin 6.8 shifts ext_background_effect blur by 20px CSD inset; drop Linux guard when upstream aligns blur_region.
        AppTheme::ModernDark if GLASS_PLATFORM && !cfg!(target_os = "linux") => {
            glass(0x09090c, 0x5c as f32 / 255.0)
        }
        AppTheme::ModernDark => rgb(MC_TITLE_BAR_HEX).into(),
    }
}

pub fn shell_bg() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => background(),
        AppTheme::ModernDark if GLASS_PLATFORM && !cfg!(target_os = "linux") => {
            glass(0x101014, 0x66 as f32 / 255.0)
        }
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

/// Opaque surface for floating modals, drawers, and toasts (matching MonoCode `floating_fill`).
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
        AppTheme::ModernDark => rgb(MC_PRIMARY_MAIN_HEX).into(),
    }
}

pub fn primary_light() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => rgb(PRIMARY_LIGHT_HEX).into(),
        AppTheme::ModernDark => rgb(MC_PRIMARY_LIGHT_HEX).into(),
    }
}

pub fn primary_lighter() -> Hsla {
    match current() {
        AppTheme::ExilenceDark => rgb(PRIMARY_LIGHTER_HEX).into(),
        AppTheme::ModernDark => rgb(MC_PRIMARY_LIGHTER_HEX).into(),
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
        AppTheme::ModernDark => rgba(0x4da3f538).into(),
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

/// PoE item rarity color from `frame_type` matching `ui/style.css`.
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
        AppTheme::ExilenceDark => (PRIMARY_DARK_HEX, 0xffffff),
        AppTheme::ModernDark => (MC_PRIMARY_DARK_HEX, MC_FOREGROUND_HEX),
    };
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        theme.window_radius = px(8.0);
        let c = &mut theme.colors;
        c.window_border = border_subtle();
        c.background = pane_bg();
        c.group_box = paper();
        c.popover = popover_bg();
        c.border = rgba(0xffffff38).into();
        c.input = match preset {
            AppTheme::ExilenceDark => rgba(0xffffff73).into(),
            AppTheme::ModernDark => rgba(0xebebeb73).into(),
        };
        c.foreground = rgb(fg_hex).into();
        c.muted_foreground = text_secondary();
        c.primary = primary_main();
        c.primary_hover = primary_light();
        c.primary_active = rgb(primary_dark).into();
        c.primary_foreground = rgb(0xffffff).into();
        c.button_primary = primary_main();
        c.button_primary_hover = primary_light();
        c.button_primary_active = rgb(primary_dark).into();
        c.button_primary_foreground = rgb(0xffffff).into();
        c.secondary = rgba(0xffffff14).into();
        c.secondary_hover = rgba(0xffffff1f).into();
        c.accent = nav_active_bg();
        c.success = positive();
        c.danger = negative();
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

/// Applies the Exilence CE dark theme palette globally.
pub fn apply_exilence_dark(cx: &mut App) {
    apply(AppTheme::ExilenceDark, None, cx);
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
        assert_eq!(primary_light(), rgb(MC_PRIMARY_LIGHT_HEX).into());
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
}
