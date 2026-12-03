//! Compact always-on-top Net Worth overlay window (`WindowKind::PopUp`) matching Exilence CE colors.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _,
    Render, Styled as _, Subscription, Window, WindowBounds, WindowKind, WindowOptions, bounds,
    div, point, px, size,
};
use ipc::slices::Currency;

use crate::state::AppState;
use crate::theme;

/// Compact floating Net Worth overlay view.
pub struct OverlayView {
    app_state: Entity<AppState>,
    _subscription: Subscription,
}

impl OverlayView {
    /// Creates `OverlayView` subscribed to `app_state`.
    pub fn new(app_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let _subscription = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            _subscription,
        }
    }
}

impl Render for OverlayView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (total_text, income_text, unit) = {
            let state = self.app_state.read(cx);
            let nw = &state.ui.slices.net_worth;
            let unit = match state.ui.slices.settings.currency {
                Currency::Chaos => "c",
                Currency::Exalted => "ex",
                Currency::Divine => "div",
            };
            (
                state.format_currency(nw.total, false),
                state.format_currency(nw.income, true),
                unit,
            )
        };

        v_flex()
            .size_full()
            .bg(theme::widget_bg())
            .border_1()
            .border_color(theme::border_subtle())
            .child(
                h_flex()
                    .px_3()
                    .py_1p5()
                    .justify_between()
                    .items_center()
                    .bg(theme::title_bar())
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(theme::primary_light())
                            .child("Net worth"),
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
                            .child(div().text_xs().text_color(theme::text_secondary()).child("Total"))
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
                            .child(div().text_xs().text_color(theme::text_secondary()).child("Income"))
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
                                            .child(format!("/ h ({unit})")),
                                    ),
                            ),
                    ),
            )
    }
}

/// Opens the floating always-on-top Net Worth overlay window.
pub fn open_overlay(app_state: Entity<AppState>, cx: &mut App) -> gpui_kit::Result<AnyWindowHandle> {
    let options = WindowOptions {
        kind: WindowKind::PopUp,
        window_bounds: Some(WindowBounds::Windowed(bounds(
            point(px(40.), px(40.)),
            size(px(340.), px(104.)),
        ))),
        focus: true,
        show: true,
        ..WindowOptions::default()
    };
    let (handle, _) =
        gpui_kit::open_window(options, cx, move |_, cx| cx.new(|cx| OverlayView::new(app_state, cx)))?;
    Ok(handle)
}
