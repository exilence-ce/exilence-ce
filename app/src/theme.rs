//! Exilence CE dark color palette and PoE rarity colors matching `ui/style.css`.

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Background, Hsla, linear_color_stop, linear_gradient, rgb, rgba};

pub const TITLE_BAR_HEX: u32 = 0x000000;
pub const BACKGROUND_HEX: u32 = 0x151515;
pub const PAPER_HEX: u32 = 0x202020;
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

pub fn title_bar() -> Hsla {
    rgb(TITLE_BAR_HEX).into()
}

pub fn background() -> Hsla {
    rgb(BACKGROUND_HEX).into()
}

pub fn paper() -> Hsla {
    rgb(PAPER_HEX).into()
}

pub fn widget_bg() -> Hsla {
    rgb(WIDGET_BG_HEX).into()
}

pub fn primary_main() -> Hsla {
    rgb(PRIMARY_MAIN_HEX).into()
}

pub fn primary_light() -> Hsla {
    rgb(PRIMARY_LIGHT_HEX).into()
}

pub fn primary_lighter() -> Hsla {
    rgb(PRIMARY_LIGHTER_HEX).into()
}

pub fn toolbar_divider() -> Hsla {
    rgb(TOOLBAR_DIVIDER_HEX).into()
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
    rgb(TEXT_SECONDARY_HEX).into()
}

pub fn border_subtle() -> Hsla {
    rgba(0xffffff1f).into()
}

pub fn widget_divider() -> Hsla {
    rgba(0xffffff33).into()
}

pub fn nav_active_bg() -> Hsla {
    rgba(0xa3154529).into()
}

/// Toolbar gradient matching `linear-gradient(90deg, #720e30 0%, #a31545 35%, #280310 100%)`.
pub fn toolbar_gradient() -> Background {
    linear_gradient(
        90.0,
        linear_color_stop(rgb(PRIMARY_DARK_HEX), 0.0),
        linear_color_stop(rgb(TOOLBAR_END_HEX), 1.0),
    )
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

/// Applies the Exilence CE dark theme palette globally.
pub fn apply_exilence_dark(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        let c = &mut theme.colors;
        c.background = background();
        c.group_box = paper();
        c.popover = paper();
        c.border = border_subtle();
        c.foreground = rgb(0xffffff).into();
        c.muted_foreground = text_secondary();
        c.primary = primary_main();
        c.primary_hover = primary_light();
        c.primary_active = rgb(PRIMARY_DARK_HEX).into();
        c.primary_foreground = rgb(0xffffff).into();
        c.button_primary = primary_main();
        c.button_primary_hover = primary_light();
        c.button_primary_active = rgb(PRIMARY_DARK_HEX).into();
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
        c.table_head_foreground = rgb(0xffffff).into();
        c.table_even = rgba(0xffffff05).into();
        c.table_hover = rgba(0xffffff0d).into();
        c.table_active = nav_active_bg();
        c.ring = primary_light();
    });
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
}
