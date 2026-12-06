//! Compact always-on-top Net Worth overlay window (`WindowKind::PopUp`) matching Exilence CE colors.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::TitleBar;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, StyledExt as _, h_flex, v_flex, window_corner_radii};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, Decorations, Entity, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Pixels, Render, Size, Styled as _, Subscription,
    TitlebarOptions, Window, WindowBackgroundAppearance, WindowControlArea, WindowDecorations,
    WindowKind, WindowOptions, div, px, size,
};
use ipc::MessageKey;

use crate::state::AppState;
use crate::theme::{self, ui_px};
use crate::window_state::{SavedWindow, WindowState};

/// The overlay's window title. The README's tiling window manager rules match
/// on it, so it is not translated.
pub const OVERLAY_TITLE: &str = "Exilence CE NG Overlay";

/// Compact floating Net Worth overlay view.
pub struct OverlayView {
    app_state: Entity<AppState>,
    last_backdrop: WindowBackgroundAppearance,
    last_ui_scale: u32,
    data_dir: PathBuf,
    /// The bounds to save, once the window moved or resized.
    moved: Option<WindowState>,
    _subscriptions: [Subscription; 3],
}

impl OverlayView {
    /// Creates `OverlayView` subscribed to `app_state`; it saves the window's
    /// bounds when it closes and when the app quits.
    pub fn new(app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let data_dir = app_state.read(cx).core.data_dir.clone();
        cx.on_release(|this, _| this.save_bounds()).detach();
        let _subscriptions = [
            cx.observe(&app_state, |_, _, cx| cx.notify()),
            cx.observe_window_bounds(window, |this, window, _| {
                this.moved = Some(saved_overlay().capture(window));
            }),
            cx.on_app_quit(|this, _| {
                this.save_bounds();
                async {}
            }),
        ];
        Self {
            app_state,
            last_backdrop: theme::window_backdrop(),
            last_ui_scale: theme::ui_scale_pct(),
            data_dir,
            moved: None,
            _subscriptions,
        }
    }

    fn save_bounds(&mut self) {
        if let Some(state) = self.moved.take()
            && let Err(error) = saved_overlay().save(&self.data_dir, &state)
        {
            log::warn!("cannot save overlay bounds: {error}");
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
                            .cursor_pointer()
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

/// The client-side shadow around the overlay on Linux.
fn shadow_pad() -> f32 {
    if cfg!(target_os = "linux") { 40. } else { 0. }
}

/// The overlay window's size at the current UI scale; on Linux it includes the
/// client-side shadow.
fn overlay_size() -> Size<Pixels> {
    let pad = px(shadow_pad());
    size(ui_px(340.) + pad, ui_px(104.) + pad)
}

/// The overlay's saved geometry: it opens at 40,40 the first time and cannot
/// shrink below 200×92 at the current UI scale.
fn saved_overlay() -> SavedWindow {
    let default = overlay_size();
    let pad = shadow_pad();
    SavedWindow {
        file_name: "overlay-state.json",
        default_origin: (40., 40.),
        default_size: (f32::from(default.width), f32::from(default.height)),
        min_size: (f32::from(ui_px(200.)) + pad, f32::from(ui_px(92.)) + pad),
    }
}

/// The overlay's window options, reopening it with `state`.
fn overlay_options(saved: &SavedWindow, state: &WindowState) -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(OVERLAY_TITLE.into()),
            ..TitleBar::title_bar_options()
        }),
        kind: WindowKind::PopUp,
        window_bounds: Some(saved.window_bounds(state)),
        window_min_size: Some(size(px(saved.min_size.0), px(saved.min_size.1))),
        window_background: theme::window_backdrop(),
        window_decorations: Some(WindowDecorations::Client),
        focus: true,
        show: true,
        ..TitleBar::window_options()
    }
}

/// Opens the floating always-on-top Net Worth overlay window where it was last.
pub fn open_overlay(
    app_state: Entity<AppState>,
    cx: &mut App,
) -> gpui_kit::Result<AnyWindowHandle> {
    let saved = saved_overlay();
    let state = saved.load(&app_state.read(cx).core.data_dir);
    let (handle, _) =
        gpui_kit::open_window(overlay_options(&saved, &state), cx, move |window, cx| {
            cx.new(|cx| OverlayView::new(app_state, window, cx))
        })?;
    Ok(handle)
}

#[cfg(test)]
mod tests {
    use gpui_kit::WindowBounds;

    use super::*;

    #[test]
    fn f14_readme_window_rules_match_the_overlay_title() {
        let dir = tempfile::tempdir().unwrap();
        let saved = saved_overlay();
        let options = overlay_options(&saved, &saved.load(dir.path()));
        let title = options.titlebar.and_then(|titlebar| titlebar.title);
        assert_eq!(title.as_deref(), Some(OVERLAY_TITLE));

        let readme = include_str!("../../../README.md");
        let hyprland = format!("windowrule = match:title ^({OVERLAY_TITLE})$, float on, pin on");
        let sway =
            format!("for_window [title=\"^{OVERLAY_TITLE}$\"] floating enable, sticky enable");
        assert!(readme.contains(&hyprland), "README lacks `{hyprland}`");
        assert!(readme.contains(&sway), "README lacks `{sway}`");
    }

    #[test]
    fn f14_overlay_reopens_where_it_was_and_not_below_200_by_92() {
        let dir = tempfile::tempdir().unwrap();
        let saved = saved_overlay();
        let (min_width, min_height) = saved.min_size;
        let options = overlay_options(&saved, &saved.load(dir.path()));
        assert_eq!(
            options.window_min_size,
            Some(size(px(min_width), px(min_height)))
        );

        let moved = WindowState {
            x: Some(900.),
            y: Some(500.),
            width: min_width + 60.,
            height: min_height + 30.,
            maximized: false,
        };
        saved.save(dir.path(), &moved).unwrap();
        let reopened = overlay_options(&saved, &saved.load(dir.path())).window_bounds;
        let Some(WindowBounds::Windowed(bounds)) = reopened else {
            panic!("overlay does not reopen windowed: {reopened:?}");
        };
        assert_eq!((bounds.origin.x, bounds.origin.y), (px(900.), px(500.)));
        assert_eq!(
            (bounds.size.width, bounds.size.height),
            (px(min_width + 60.), px(min_height + 30.))
        );

        let shrunk = WindowState {
            width: 50.,
            height: 20.,
            ..moved
        };
        saved.save(dir.path(), &shrunk).unwrap();
        let loaded = saved.load(dir.path());
        assert_eq!((loaded.width, loaded.height), (min_width, min_height));
    }
}
