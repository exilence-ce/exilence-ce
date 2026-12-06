//! Elements several views share: a modal's backdrop and card, a menu and
//! its options, and the pointer over a control a click works on.

use gpui_kit::component::{Disableable, Selectable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Div, ElementId, InteractiveElement as _, IntoElement, MouseButton, RenderOnce,
    Stateful, StyleRefinement, Styled, ViewElement, Window, div, relative, rgba,
};

use crate::theme::{self, ui_px};

/// The pointer over a control a click works on, as legacy showed it.
pub trait PointerExt: Disableable + Styled + Sized {
    /// Disables the control when `disabled`, which keeps the arrow over it;
    /// else shows the pointer over it.
    fn disabled_or_pointer(self, disabled: bool) -> Self {
        if disabled {
            self.disabled(true).cursor_default()
        } else {
            self.cursor_pointer()
        }
    }
}

impl<T: Disableable + Styled> PointerExt for T {}

/// A popover trigger drawn from whether its popup is open, for a trigger
/// that changes its look while open (a select's caret and outline).
pub struct OpenTrigger {
    open: bool,
    build: Box<dyn FnOnce(bool) -> AnyElement>,
}

impl OpenTrigger {
    pub fn new(build: impl FnOnce(bool) -> AnyElement + 'static) -> Self {
        Self {
            open: false,
            build: Box::new(build),
        }
    }
}

impl Selectable for OpenTrigger {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for OpenTrigger {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        (self.build)(self.open)
    }
}

impl IntoElement for OpenTrigger {
    type Element = ViewElement<Self>;

    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

/// The style that makes a popover's trigger fill its row.
pub fn full_width() -> StyleRefinement {
    StyleRefinement::default().w_full()
}

/// The dimmed layer over the whole window that centres a modal. It takes
/// every click, so nothing behind the modal reacts.
pub fn modal_backdrop(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme::modal_backdrop())
}

/// A modal's card. A click inside it does not reach the backdrop, which may
/// close the modal on a click.
pub fn modal_card() -> Div {
    v_flex()
        .rounded_sm()
        .bg(theme::modal_bg())
        .border_1()
        .border_color(theme::widget_divider())
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// Legacy's MUI menu: the panel a select's options open in.
pub fn menu_panel() -> Div {
    v_flex()
        .py_2()
        .bg(theme::popover_bg())
        .rounded(ui_px(4.))
        .shadow_lg()
}

/// One option of a [`menu_panel`]: a full-width MUI menu item. The chosen
/// one is tinted and barred on its left; the others light up under the
/// pointer.
pub fn menu_row(id: impl Into<ElementId>, chosen: bool) -> Stateful<Div> {
    menu_item(id, chosen).when(!chosen, |row| row.hover(|s| s.bg(rgba(0xffffff14))))
}

/// A [`menu_row`] that leaves lighting up under the pointer to its list.
pub fn menu_item(id: impl Into<ElementId>, chosen: bool) -> Stateful<Div> {
    h_flex()
        .id(id)
        .w_full()
        .px_4()
        .py_1p5()
        .gap_2()
        .items_center()
        .cursor_pointer()
        .text_base()
        .line_height(relative(1.5))
        .whitespace_nowrap()
        .border_l_2()
        .map(|row| {
            if chosen {
                row.bg(theme::nav_active_bg())
                    .border_color(theme::primary_light())
            } else {
                // The bar's room stays, unseen, so every option lines up.
                row.border_color(rgba(0x00000000))
            }
        })
}
