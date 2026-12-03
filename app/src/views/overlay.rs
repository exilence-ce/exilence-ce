//! Compact always-on-top Net Worth overlay window (`WindowKind::PopUp`) matching Exilence CE colors.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _,
    Render, Styled as _, Subscription, Window, WindowBounds, WindowKind, WindowOptions, bounds,
    div, point, px, size,
};
use ipc::command::SettingsPatch;
use ipc::currency;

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
        let (total_text, change_text, change_val, income_text, currency_label) = {
            let state = self.app_state.read(cx);
            let nw = &state.ui.slices.net_worth;
            (
                state.format_currency(nw.total, false),
                state.format_currency(nw.change, true),
                nw.change,
                format!("{}/hr", state.format_currency(nw.income, false)),
                state.locale.key(currency::short(state.ui.slices.settings.currency)),
            )
        };
        let curr_state = self.app_state.clone();
        let change_color = if change_val > 0.0 {
            theme::positive()
        } else if change_val < 0.0 {
            theme::negative()
        } else {
            theme::text_secondary()
        };

        v_flex()
            .size_full()
            .justify_between()
            .p_3()
            .bg(theme::widget_bg())
            .border_1()
            .border_color(theme::border_subtle())
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_lg()
                            .font_semibold()
                            .text_color(theme::currency_gold())
                            .child(total_text),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                Button::new("overlay-curr")
                                    .ghost()
                                    .xsmall()
                                    .label(currency_label)
                                    .text_color(theme::primary_lighter())
                                    .on_click(move |_, _, cx| {
                                        let next = currency::next(
                                            curr_state.read(cx).ui.slices.settings.currency,
                                        );
                                        curr_state.read(cx).update_settings(SettingsPatch {
                                            currency: Some(next),
                                            ..SettingsPatch::default()
                                        });
                                    }),
                            )
                            .child(
                                Button::new("overlay-close")
                                    .ghost()
                                    .xsmall()
                                    .label("×")
                                    .on_click(|_, window, _| {
                                        window.remove_window();
                                    }),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(div().text_xs().text_color(change_color).child(change_text))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_secondary())
                            .child(income_text),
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
