//! Compact always-on-top Net Worth overlay window (`WindowKind::PopUp`) matching Exilence CE colors.

use gpui_kit::assets::IconName;
use gpui_kit::component::TitleBar;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, StyledExt as _, h_flex, v_flex, window_corner_radii};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, Decorations, Entity, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Pixels, Render, Size, Styled as _, Subscription,
    Window, WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowDecorations,
    WindowKind, WindowOptions, bounds, div, point, px, size,
};
use ipc::MessageKey;

use crate::state::AppState;
use crate::theme::{self, ui_px};

/// Compact floating Net Worth overlay view.
pub struct OverlayView {
    app_state: Entity<AppState>,
    last_backdrop: WindowBackgroundAppearance,
    last_ui_scale: u32,
    _subscription: Subscription,
}

impl OverlayView {
    /// Creates `OverlayView` subscribed to `app_state`.
    pub fn new(app_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let _subscription = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            last_backdrop: theme::window_backdrop(),
            last_ui_scale: theme::ui_scale_pct(),
            _subscription,
        }
    }
}

impl Render for OverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let backdrop = theme::window_backdrop();
        if backdrop != self.last_backdrop {
            self.last_backdrop = backdrop;
            window.set_background_appearance(backdrop);
        }
        let ui_scale = theme::ui_scale_pct();
        if ui_scale != self.last_ui_scale {
            self.last_ui_scale = ui_scale;
            window.resize(overlay_size());
        }

        let (total_text, income_text, title, total_label, income_label, hour_suffix) = {
            let state = self.app_state.read(cx);
            let nw = &state.ui.slices.net_worth;
            let locale = &state.locale;
            (
                state.format_currency(nw.total, false),
                state.format_currency(nw.income, true),
                locale.key(MessageKey::NetWorth),
                locale.key(MessageKey::OverlayTotal),
                locale.key(MessageKey::NetWorthIncome),
                locale.key(MessageKey::NetWorthHourSuffix),
            )
        };

        let radii = window_corner_radii(window, cx);
        let is_client_decorated = matches!(window.window_decorations(), Decorations::Client { .. });

        v_flex()
            .size_full()
            .overflow_hidden()
            .rounded_tl(radii.top_left)
            .rounded_tr(radii.top_right)
            .rounded_bl(radii.bottom_left)
            .rounded_br(radii.bottom_right)
            .bg(theme::shell_bg())
            .when(!is_client_decorated, |el| {
                el.border_1().border_color(theme::widget_divider())
            })
            .child(
                h_flex()
                    .px_3()
                    .py_1p5()
                    .rounded_tl(radii.top_left)
                    .rounded_tr(radii.top_right)
                    .justify_between()
                    .items_center()
                    .bg(theme::title_bar())
                    .child(
                        div()
                            .flex_1()
                            .window_control_area(WindowControlArea::Drag)
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.start_window_move();
                            })
                            .text_xs()
                            .font_semibold()
                            .text_color(theme::primary_light())
                            .child(title),
                    )
                    .child(
                        Button::new("overlay-close")
                            .ghost()
                            .xsmall()
                            .icon(IconName::X)
                            .on_click(|_, window, _| {
                                window.remove_window();
                            }),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .justify_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_secondary())
                                    .child(total_label),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(theme::currency_gold())
                                    .child(total_text),
                            ),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_secondary())
                                    .child(income_label),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(theme::currency_gold())
                                            .child(income_text),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme::text_secondary())
                                            .child(hour_suffix),
                                    ),
                            ),
                    ),
            )
    }
}

/// The overlay window's size at the current UI scale; on Linux it includes the
/// client-side shadow.
fn overlay_size() -> Size<Pixels> {
    let shadow_pad = if cfg!(target_os = "linux") {
        px(40.)
    } else {
        px(0.)
    };
    size(ui_px(340.) + shadow_pad, ui_px(104.) + shadow_pad)
}

/// Opens the floating always-on-top Net Worth overlay window.
pub fn open_overlay(
    app_state: Entity<AppState>,
    cx: &mut App,
) -> gpui_kit::Result<AnyWindowHandle> {
    let options = WindowOptions {
        kind: WindowKind::PopUp,
        window_bounds: Some(WindowBounds::Windowed(bounds(
            point(px(40.), px(40.)),
            overlay_size(),
        ))),
        window_background: theme::window_backdrop(),
        window_decorations: Some(WindowDecorations::Client),
        focus: true,
        show: true,
        ..TitleBar::window_options()
    };
    let (handle, _) = gpui_kit::open_window(options, cx, move |_, cx| {
        cx.new(|cx| OverlayView::new(app_state, cx))
    })?;
    Ok(handle)
}
