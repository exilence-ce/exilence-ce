//! Color palettes and PoE rarity colors for the Exilence Dark and Modern Dark
//! themes, and the UI scale (F17).

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{LazyLock, PoisonError, RwLock};

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{
    App, Background, Hsla, Pixels, Window, WindowBackgroundAppearance, linear_color_stop,
    linear_gradient, px, rgb, rgba,
};
use ipc::slices::{AccentColor, AppTheme, DEFAULT_GLASS_OPACITY, Settings};

use crate::smooth_scroll;

/// Platforms whose compositor blurs behind translucent windows (Windows Acrylic / macOS Vibrancy / Wayland blur).
pub const GLASS_PLATFORM: bool = cfg!(any(
    target_os = "macos",
    target_os = "windows",
    target_os = "linux"
));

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
    scaled(n, ui_scale_pct())
}

/// `p` in the units [`ui_px`] takes: pixels at 100 % UI scale.
pub fn unscaled(p: Pixels) -> f32 {
    unscale(p, ui_scale_pct())
}

fn scaled(n: f32, pct: u32) -> Pixels {
    px(n * pct as f32 / 100.0)
}

fn unscale(p: Pixels, pct: u32) -> f32 {
    f32::from(p) * 100.0 / pct as f32
}

/// The margin between a dialog and the window's edges, at 100 % UI scale.
const DIALOG_MARGIN: f32 = 16.0;

/// The height of a dialog `height` pixels tall at 100 % UI scale, cut to fit
/// `window` with a margin above and below (F15): at the minimum window size a
/// taller dialog keeps its title and buttons, its body scrolling.
pub fn dialog_height(height: f32, window: &Window) -> Pixels {
    fitted(height, window.viewport_size().height, ui_scale_pct())
}

fn fitted(height: f32, viewport: Pixels, pct: u32) -> Pixels {
    let available = f32::from(viewport) - f32::from(scaled(2.0 * DIALOG_MARGIN, pct));
    px(f32::from(scaled(height, pct)).min(available))
}

/// Applies the UI scale `pct` (F17) to every window: the rem size changes
/// and every window redraws, so [`ui_px`] sizes follow.
pub fn apply_ui_scale(pct: u32, cx: &mut App) {
    if UI_SCALE_PCT.swap(pct, Ordering::Relaxed) != pct {
        Theme::global_mut(cx).font_size = ui_px(BASE_REM_PX);
        cx.refresh_windows();
    }
}

/// The appearance settings (F17, D33).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Appearance {
    pub theme: AppTheme,
    pub accent: AccentColor,
    /// Percent, 10..=100.
    pub glass_opacity: u32,
    pub smooth_scrolling: bool,
}

impl Appearance {
    pub fn of(settings: &Settings) -> Self {
        Self {
            theme: settings.theme,
            accent: settings.accent_color,
            glass_opacity: settings.glass_opacity,
            smooth_scrolling: settings.smooth_scrolling,
        }
    }
}

/// The swatch of `accent` in the accent colour picker.
pub fn accent_swatch(accent: AccentColor) -> Hsla {
    rgb(accent_palette(accent).light).into()
}

/// An accent colour's shades.
struct AccentPalette {
    main: u32,
    dark: u32,
    light: u32,
    lighter: u32,
    /// With alpha: the active navigation item.
    nav: u32,
}

fn accent_palette(accent: AccentColor) -> AccentPalette {
    let (main, dark, light, lighter, nav) = match accent {
        AccentColor::Pink => (
            PRIMARY_MAIN_HEX,
            PRIMARY_DARK_HEX,
            PRIMARY_LIGHT_HEX,
            PRIMARY_LIGHTER_HEX,
            0xe91e6338,
        ),
        AccentColor::Blue => (
            MC_PRIMARY_MAIN_HEX,
            MC_PRIMARY_DARK_HEX,
            MC_PRIMARY_LIGHT_HEX,
            MC_PRIMARY_LIGHTER_HEX,
            0x4da3f538,
        ),
        AccentColor::Purple => (0x7c4dff, 0x5c35cc, 0x9b72ff, 0xb799ff, 0x9b72ff38),
        AccentColor::Red => (0xd32f2f, 0x9a1f1f, 0xef5350, 0xf67c79, 0xef535038),
        AccentColor::Amber => (0xd97706, 0x9c5304, 0xf59e0b, 0xfbbf24, 0xf59e0b38),
        AccentColor::Emerald => (0x059669, 0x046c4e, 0x10b981, 0x34d399, 0x10b98138),
        AccentColor::Neutral => (0x52525b, 0x3f3f46, 0xa1a1aa, 0xe4e4e7, 0xa1a1aa30),
    };
    AccentPalette {
        main,
        dark,
        light,
        lighter,
        nav,
    }
}

/// The alpha of a glass surface whose alpha is `base_alpha` at the default
/// glass opacity, at the glass opacity `pct`: lower below it, rising to
/// opaque at 100 %.
fn glass_alpha(base_alpha: f32, pct: u32) -> f32 {
    if pct == DEFAULT_GLASS_OPACITY {
        return base_alpha;
    }
    let p = pct as f32;
    let def = DEFAULT_GLASS_OPACITY as f32;
    if p < def {
        base_alpha * (p / def)
    } else {
        base_alpha + (1.0 - base_alpha) * ((p - def) / (100.0 - def))
    }
}

/// `hex` with the alpha `base_alpha` (of 255) has at the default glass
/// opacity, at the glass opacity `pct`.
fn glass(hex: u32, base_alpha: u8, pct: u32) -> Hsla {
    let mut c: Hsla = rgb(hex).into();
    c.a = glass_alpha(f32::from(base_alpha) / 255.0, pct);
    c
}

/// Every colour of one appearance.
#[derive(Clone, Copy, PartialEq)]
struct Palette {
    theme: AppTheme,
    foreground: Hsla,
    title_bar: Hsla,
    shell_bg: Hsla,
    background: Hsla,
    pane_bg: Hsla,
    paper: Hsla,
    popover_bg: Hsla,
    modal_bg: Hsla,
    modal_field_bg: Hsla,
    input: Hsla,
    input_bg: Option<Hsla>,
    widget_bg: Hsla,
    primary_main: Hsla,
    primary_dark: Hsla,
    primary_light: Hsla,
    primary_lighter: Hsla,
    toolbar_divider: Hsla,
    toolbar_gradient: Background,
    text_secondary: Hsla,
    border_subtle: Hsla,
    widget_divider: Hsla,
    nav_active_bg: Hsla,
}

impl Palette {
    fn new(appearance: Appearance) -> Self {
        match appearance.theme {
            AppTheme::ExilenceDark => {
                let background = rgb(BACKGROUND_HEX).into();
                Self {
                    theme: AppTheme::ExilenceDark,
                    foreground: rgb(0xdedede).into(),
                    title_bar: rgb(TITLE_BAR_HEX).into(),
                    shell_bg: background,
                    background,
                    pane_bg: background,
                    paper: rgb(PAPER_HEX).into(),
                    popover_bg: rgb(POPOVER_BG_HEX).into(),
                    modal_bg: rgb(PAPER_HEX).into(),
                    modal_field_bg: background,
                    input: rgba(0xffffff38).into(),
                    input_bg: Some(background),
                    widget_bg: rgb(WIDGET_BG_HEX).into(),
                    primary_main: rgb(PRIMARY_MAIN_HEX).into(),
                    primary_dark: rgb(PRIMARY_DARK_HEX).into(),
                    primary_light: rgb(PRIMARY_LIGHT_HEX).into(),
                    primary_lighter: rgb(PRIMARY_LIGHTER_HEX).into(),
                    toolbar_divider: rgb(TOOLBAR_DIVIDER_HEX).into(),
                    toolbar_gradient: linear_gradient(
                        90.0,
                        linear_color_stop(rgb(PRIMARY_DARK_HEX), 0.0),
                        linear_color_stop(rgb(TOOLBAR_END_HEX), 1.0),
                    ),
                    text_secondary: rgb(TEXT_SECONDARY_HEX).into(),
                    border_subtle: rgba(0xffffff1f).into(),
                    widget_divider: rgba(0xffffff33).into(),
                    nav_active_bg: rgba(0xe91e634d).into(),
                }
            }
            AppTheme::ModernDark => {
                let pct = appearance.glass_opacity;
                // On a glass platform, the glass colour; else the opaque one.
                let glassy = |hex, alpha, opaque: u32| -> Hsla {
                    if GLASS_PLATFORM {
                        glass(hex, alpha, pct)
                    } else {
                        rgb(opaque).into()
                    }
                };
                let accent = accent_palette(appearance.accent);
                let background = glassy(0x0b0b0e, 0x47, MC_BACKGROUND_HEX);
                Self {
                    theme: AppTheme::ModernDark,
                    foreground: rgb(MC_FOREGROUND_HEX).into(),
                    title_bar: glassy(0x09090c, 0x5c, MC_TITLE_BAR_HEX),
                    shell_bg: glassy(0x101014, 0x66, 0x181818),
                    background,
                    pane_bg: if GLASS_PLATFORM {
                        rgba(0x00000000).into()
                    } else {
                        background
                    },
                    paper: glassy(0x18181e, 0x66, MC_PAPER_HEX),
                    popover_bg: rgb(MC_POPOVER_BG_HEX).into(),
                    modal_bg: rgb(0x1c1c21).into(),
                    modal_field_bg: rgb(0x131317).into(),
                    input: rgba(0xebebeb38).into(),
                    input_bg: None,
                    widget_bg: glassy(0x121216, 0x52, MC_WIDGET_BG_HEX),
                    primary_main: rgb(accent.main).into(),
                    primary_dark: rgb(accent.dark).into(),
                    primary_light: rgb(accent.light).into(),
                    primary_lighter: rgb(accent.lighter).into(),
                    toolbar_divider: rgb(MC_TOOLBAR_DIVIDER_HEX).into(),
                    toolbar_gradient: linear_gradient(
                        90.0,
                        linear_color_stop(glassy(0x181c24, 0x6e, MC_TOOLBAR_START_HEX), 0.0),
                        linear_color_stop(glassy(0x101218, 0x52, MC_TOOLBAR_END_HEX), 1.0),
                    ),
                    text_secondary: rgb(MC_TEXT_SECONDARY_HEX).into(),
                    border_subtle: rgba(0xebebeb1a).into(),
                    widget_divider: rgba(0xebebeb2b).into(),
                    nav_active_bg: rgba(accent.nav).into(),
                }
            }
        }
    }

    /// The window backdrop: blurred behind Modern Dark on a glass platform.
    fn backdrop(&self) -> WindowBackgroundAppearance {
        if self.theme == AppTheme::ModernDark && GLASS_PLATFORM {
            WindowBackgroundAppearance::Blurred
        } else {
            WindowBackgroundAppearance::Opaque
        }
    }
}

/// The palette [`apply`] set last; the default appearance's until then.
static PALETTE: LazyLock<RwLock<Palette>> =
    LazyLock::new(|| RwLock::new(Palette::new(Appearance::of(&Settings::default()))));

fn active<T>(color: impl FnOnce(&Palette) -> T) -> T {
    color(&PALETTE.read().unwrap_or_else(PoisonError::into_inner))
}

/// Applies `appearance` (F17, D33) to every window: the palette, the
/// component theme, each window's backdrop and smooth scrolling.
pub fn apply(appearance: Appearance, cx: &mut App) {
    smooth_scroll::set_enabled(appearance.smooth_scrolling);
    let p = Palette::new(appearance);
    *PALETTE.write().unwrap_or_else(PoisonError::into_inner) = p;
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        theme.radius = px(4.0);
        theme.window_radius = px(8.0);
        theme.font_size = ui_px(BASE_REM_PX);
        let c = &mut theme.colors;
        c.window_border = p.border_subtle;
        c.background = p.pane_bg;
        c.group_box = p.paper;
        c.group_box_foreground = p.foreground;
        c.sidebar = p.shell_bg;
        c.sidebar_foreground = p.foreground;
        c.sidebar_border = p.border_subtle;
        c.sidebar_accent = p.nav_active_bg;
        c.sidebar_accent_foreground = p.foreground;
        c.popover = p.popover_bg;
        c.border = rgba(0xffffff21).into();
        c.input = p.input;
        c.foreground = p.foreground;
        c.muted_foreground = p.text_secondary;
        c.primary = p.primary_main;
        c.primary_hover = p.primary_light;
        c.primary_active = p.primary_dark;
        c.primary_foreground = p.foreground;
        c.button_primary = p.primary_main;
        c.button_primary_hover = p.primary_light;
        c.button_primary_active = p.primary_dark;
        c.button_primary_foreground = p.foreground;
        c.secondary = rgba(0xffffff14).into();
        c.secondary_hover = rgba(0xffffff1f).into();
        c.accent = p.nav_active_bg;
        c.success = positive();
        c.danger = negative();
        c.danger_foreground = p.foreground;
        c.button_danger_foreground = p.foreground;
        c.switch = rgba(0xffffff1a).into();
        c.switch_thumb = p.primary_lighter;
        c.chart_1 = p.primary_light;
        c.chart_2 = currency_gold();
        c.table = p.widget_bg;
        c.table_head = p.paper;
        c.table_head_foreground = p.foreground;
        c.table_even = rgba(0xffffff05).into();
        c.table_hover = rgba(0xffffff0d).into();
        c.table_active = p.nav_active_bg;
        c.ring = p.primary_light;
    });
    let backdrop = p.backdrop();
    for window in cx.windows() {
        // A window that closed meanwhile has no backdrop to set.
        let _ = window.update(cx, |_, window, _| {
            window.set_background_appearance(backdrop)
        });
    }
    cx.refresh_windows();
}

/// Window backdrop matching the active theme.
pub fn window_backdrop() -> WindowBackgroundAppearance {
    active(Palette::backdrop)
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
    active(|p| p.title_bar)
}

pub fn shell_bg() -> Hsla {
    active(|p| p.shell_bg)
}

pub fn background() -> Hsla {
    active(|p| p.background)
}

pub fn pane_bg() -> Hsla {
    active(|p| p.pane_bg)
}

pub fn paper() -> Hsla {
    active(|p| p.paper)
}

pub fn popover_bg() -> Hsla {
    active(|p| p.popover_bg)
}

/// Opaque surface for floating modals, drawers, and toasts.
pub fn modal_bg() -> Hsla {
    active(|p| p.modal_bg)
}

/// Opaque field-box surface inside modals so inputs and selects contrast clearly.
pub fn modal_field_bg() -> Hsla {
    active(|p| p.modal_field_bg)
}

/// Darker recessed fill for text inputs in Exilence Dark; `None` keeps Modern Dark's default.
pub fn input_bg() -> Option<Hsla> {
    active(|p| p.input_bg)
}

/// Dark scrim behind open modals.
pub fn modal_backdrop() -> Hsla {
    rgba(0x000000b8).into()
}

pub fn widget_bg() -> Hsla {
    active(|p| p.widget_bg)
}

pub fn primary_light() -> Hsla {
    active(|p| p.primary_light)
}

pub fn primary_lighter() -> Hsla {
    active(|p| p.primary_lighter)
}

pub fn toolbar_divider() -> Hsla {
    active(|p| p.toolbar_divider)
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
    active(|p| p.text_secondary)
}

pub fn border_subtle() -> Hsla {
    active(|p| p.border_subtle)
}

pub fn widget_divider() -> Hsla {
    active(|p| p.widget_divider)
}

pub fn nav_active_bg() -> Hsla {
    active(|p| p.nav_active_bg)
}

/// Toolbar gradient matching the active theme.
pub fn toolbar_gradient() -> Background {
    active(|p| p.toolbar_gradient)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn appearance(theme: AppTheme, accent: AccentColor, glass_opacity: u32) -> Appearance {
        Appearance {
            theme,
            accent,
            glass_opacity,
            smooth_scrolling: true,
        }
    }

    #[test]
    fn rarity_color_maps_known_and_fallback_frame_types() {
        assert_eq!(rarity_color(3), rgb(0xda7a36).into());
        assert_eq!(rarity_color(5), currency_gold());
        assert_eq!(rarity_color(99), rarity_color(0));
    }

    #[test]
    fn d33_modern_dark_switches_palette_backdrop_and_accent() {
        let modern = Palette::new(appearance(
            AppTheme::ModernDark,
            AccentColor::Pink,
            DEFAULT_GLASS_OPACITY,
        ));
        let expected_bg: Hsla = if GLASS_PLATFORM {
            rgba(0x0b0b0e47).into()
        } else {
            rgb(MC_BACKGROUND_HEX).into()
        };
        assert_eq!(modern.background, expected_bg);
        assert_eq!(
            modern.pane_bg,
            if GLASS_PLATFORM {
                rgba(0x00000000).into()
            } else {
                expected_bg
            }
        );
        assert_eq!(modern.modal_bg.a, 1.0);
        assert_eq!(modern.modal_field_bg.a, 1.0);
        assert_eq!(modern.input_bg, None);
        assert_eq!(modern.primary_light, rgb(PRIMARY_LIGHT_HEX).into());
        assert_eq!(
            modern.backdrop(),
            if GLASS_PLATFORM {
                WindowBackgroundAppearance::Blurred
            } else {
                WindowBackgroundAppearance::Opaque
            }
        );

        let blue = Palette::new(appearance(
            AppTheme::ModernDark,
            AccentColor::Blue,
            DEFAULT_GLASS_OPACITY,
        ));
        assert_eq!(blue.primary_light, rgb(MC_PRIMARY_LIGHT_HEX).into());

        let dark = Palette::new(appearance(
            AppTheme::ExilenceDark,
            AccentColor::Blue,
            DEFAULT_GLASS_OPACITY,
        ));
        assert_eq!(dark.input_bg, Some(rgb(BACKGROUND_HEX).into()));
        assert_eq!(
            dark.primary_light,
            rgb(PRIMARY_LIGHT_HEX).into(),
            "no accent"
        );
        assert_eq!(dark.backdrop(), WindowBackgroundAppearance::Opaque);
    }

    #[test]
    fn d33_glass_opacity_scales_default_low_and_opaque() {
        assert_eq!(glass_alpha(0.4, DEFAULT_GLASS_OPACITY), 0.4);
        assert_eq!(glass_alpha(0.4, 100), 1.0);
        assert!((glass_alpha(0.4, 20) - 0.2).abs() < 1e-6);
        if GLASS_PLATFORM {
            let opaque = Palette::new(appearance(AppTheme::ModernDark, AccentColor::Pink, 100));
            assert_eq!(opaque.background.a, 1.0);
        }
    }

    #[test]
    fn f17_ui_scale_maps_to_rem_and_ui_px_sizes() {
        assert_eq!(scaled(10., 120), px(12.));
        assert_eq!(scaled(BASE_REM_PX, 120), px(19.2));
        assert_eq!(unscale(px(1200.), 120), 1000.);
        assert_eq!(scaled(BASE_REM_PX, 50), px(8.));
    }

    #[test]
    fn f15_dialogs_fit_a_window_at_its_minimum_height() {
        // The Profile dialog, 680 px tall, in a 560 px window: 16 px margins.
        assert_eq!(fitted(680., px(560.), 100), px(528.));
        assert_eq!(fitted(680., px(1000.), 100), px(680.));
        // The UI scale grows the dialog and its margins.
        assert_eq!(fitted(400., px(560.), 150), px(512.));
        assert_eq!(fitted(300., px(560.), 150), px(450.));
    }
}
