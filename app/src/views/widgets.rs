//! Elements several views share: a modal's backdrop and card, a dropdown,
//! and the pointer over a control a click works on.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Disableable, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, App, Div, ElementId, InteractiveElement as _, MouseButton, ParentElement as _,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled, Window, div, rgba,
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

/// What picking a [`Choice`] does.
pub type OnPick = Rc<dyn Fn(&mut Window, &mut App)>;

/// One choice of a [`dropdown`].
#[derive(Clone)]
pub struct Choice {
    pub label: SharedString,
    /// Whether it is the current choice, which is highlighted.
    pub active: bool,
    /// Runs when the user picks it.
    pub on_pick: OnPick,
}

/// A button showing `selected` that opens a list of `choices` below it, at
/// most 220 px tall. Picking a choice runs its `on_pick` and closes the list.
pub fn dropdown(
    id: &'static str,
    selected: impl Into<SharedString>,
    choices: Vec<Choice>,
) -> Popover {
    Popover::new(id)
        .anchor(Anchor::TopCenter)
        .offset(ui_px(14.))
        .shadow_lg()
        .trigger(
            Button::new(SharedString::from(format!("{id}-btn")))
                .cursor_pointer()
                .ghost()
                .small()
                .w_full()
                .label(selected)
                .dropdown_caret(true),
        )
        .content(move |_, _, cx| {
            let popover = cx.entity();
            let option_id = SharedString::from(format!("{id}-opt"));
            let list =
                v_flex()
                    .min_w(ui_px(384.))
                    .gap_1()
                    .children(choices.iter().enumerate().map(|(ix, choice)| {
                        let on_pick = Rc::clone(&choice.on_pick);
                        let popover = popover.clone();
                        h_flex()
                            .id((option_id.clone(), ix))
                            .w_full()
                            .px_3()
                            .py_1p5()
                            .rounded_sm()
                            .items_center()
                            .justify_start()
                            .cursor_pointer()
                            .when(choice.active, |row| {
                                row.bg(theme::nav_active_bg())
                                    .border_l_2()
                                    .border_color(theme::primary_light())
                            })
                            .when(!choice.active, |row| row.hover(|s| s.bg(rgba(0xffffff14))))
                            .child(div().text_sm().truncate().child(choice.label.clone()))
                            .on_click(move |_, window, cx| {
                                on_pick(window, cx);
                                popover.update(cx, |p, cx| p.dismiss(window, cx));
                            })
                    }));
            div()
                .id(SharedString::from(format!("{id}-scroll")))
                .max_h(ui_px(220.))
                .pr_2()
                .child(list)
                .overflow_y_scrollbar()
        })
}
