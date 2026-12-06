//! The Profile dialog's controls as legacy's MUI drew them and the Tauri
//! client copied (`ui/style.css`: `.outlined-field`, `.menu`,
//! `.checkbox-field`, `.profile-dialog` buttons).

use std::rc::Rc;

use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, px, radians, relative, rgb, rgba,
};

use crate::icons::Material;
use crate::theme::{self, ui_px};
use crate::views::widgets::{OpenTrigger, full_width, menu_panel, menu_row};

/// A field's width inside the 500 px dialog, and so its menu's.
pub const FIELD_WIDTH: f32 = 452.;

/// MUI's dark error red.
const ERROR: u32 = 0xf44336;

/// What picking a [`Choice`] does.
pub type OnPick = Rc<dyn Fn(&mut Window, &mut App)>;

/// One option of a [`select`].
#[derive(Clone)]
pub struct Choice {
    pub label: SharedString,
    /// Whether it is the current choice, which is highlighted.
    pub active: bool,
    /// Runs when the user picks it.
    pub on_pick: OnPick,
}

/// How an [`outlined`] field shows: focused or open, in error, disabled.
#[derive(Clone, Copy, Debug, Default)]
pub struct Look {
    pub active: bool,
    pub error: bool,
    pub disabled: bool,
}

/// The group an [`outlined`] field names, so its border lights up under the
/// pointer.
pub const FIELD_GROUP: &str = "outlined-field";

/// An MUI outlined field: a box at least 56 px tall with its `label` in a
/// gap of its border. Its content goes in as children, in a row, inside a
/// 1 px inset where the border sits.
pub fn outlined(label: impl Into<SharedString>, look: Look) -> Div {
    let (border, label_colour): (Hsla, Hsla) = if look.disabled {
        (rgba(0xffffff4d).into(), rgba(0xffffff80).into())
    } else if look.error {
        (rgb(ERROR).into(), rgb(ERROR).into())
    } else if look.active {
        (theme::primary_main(), theme::primary_main())
    } else {
        (rgba(0xffffff3b).into(), rgba(0xffffffb3).into())
    };
    // GPUI paints an element's border over its children, so the border is a
    // child of its own, painted before the label covers its gap.
    let outline = div()
        .absolute()
        .inset_0()
        .rounded(ui_px(4.))
        // MUI thickens the border inward.
        .map(|outline| {
            if look.active {
                outline.border_2()
            } else {
                outline.border_1()
            }
        })
        .border_color(border)
        .when(!look.active && !look.error && !look.disabled, |outline| {
            outline.group_hover(FIELD_GROUP, |s| s.border_color(rgb(0xffffff)))
        });
    h_flex()
        .group(FIELD_GROUP)
        .relative()
        .w_full()
        .min_h(ui_px(56.))
        .p(ui_px(1.))
        .when(look.disabled, |field| field.text_color(rgba(0xffffff80)))
        .child(outline)
        .child(
            div()
                .absolute()
                .top(ui_px(-8.))
                .left(ui_px(10.))
                .px(ui_px(5.))
                .text_xs()
                .line_height(ui_px(16.))
                .whitespace_nowrap()
                .bg(theme::modal_bg())
                .text_color(label_colour)
                .child(label.into()),
        )
}

/// A field's note under it, red when it is an error.
pub fn helper_text(text: impl Into<SharedString>, error: bool) -> Div {
    div()
        .mx(ui_px(14.))
        .mt(ui_px(3.))
        .text_xs()
        .line_height(relative(1.66))
        .text_color(if error {
            rgb(ERROR).into()
        } else {
            Hsla::from(rgba(0xffffffb3))
        })
        .child(text.into())
}

/// The 24 px caret of a select, pointing up while its menu is open.
pub fn caret(open: bool, disabled: bool) -> Icon {
    Icon::new(Material::ArrowDropDown)
        .size(ui_px(24.))
        .flex_shrink_0()
        .when(disabled, |icon| icon.text_color(rgba(0xffffff4d)))
        .when(open, |icon| icon.rotate(radians(std::f32::consts::PI)))
}

/// An MUI outlined select showing `selected`; its `choices` open in a menu
/// right under it, as wide. Picking one runs its `on_pick` and closes it.
pub fn select(
    id: &'static str,
    label: SharedString,
    selected: SharedString,
    choices: Vec<Choice>,
    error: bool,
    disabled: bool,
) -> AnyElement {
    let body = move |open: bool| {
        h_flex()
            .flex_1()
            .min_w_0()
            .pl(ui_px(14.))
            .pr(ui_px(7.))
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_base()
                    .child(selected.clone()),
            )
            .child(caret(open, disabled))
    };
    if disabled {
        let look = Look {
            disabled,
            ..Look::default()
        };
        return outlined(label, look).child(body(false)).into_any_element();
    }
    Popover::new(id)
        .anchor(gpui_kit::Anchor::TopLeft)
        .offset(px(0.))
        .appearance(false)
        .trigger_style(full_width())
        .trigger(OpenTrigger::new(move |open| {
            let look = Look {
                active: open,
                error,
                disabled,
            };
            outlined(label, look)
                .cursor_pointer()
                .child(body(open))
                .into_any_element()
        }))
        .content(move |_, _, cx| {
            let popover = cx.entity();
            menu_panel().w(ui_px(FIELD_WIDTH)).child(
                div()
                    .id(SharedString::from(format!("{id}-scroll")))
                    .max_h(ui_px(320.))
                    .children(choices.iter().enumerate().map(|(ix, choice)| {
                        let on_pick = Rc::clone(&choice.on_pick);
                        let popover = popover.clone();
                        menu_row((SharedString::from(format!("{id}-opt")), ix), choice.active)
                            .child(div().truncate().child(choice.label.clone()))
                            .on_click(move |_, window, cx| {
                                on_pick(window, cx);
                                popover.update(cx, |p, cx| p.dismiss(window, cx));
                            })
                    }))
                    .overflow_y_scrollbar(),
            )
        })
        .into_any_element()
}

/// An MUI checkbox with its `label`; a click runs `on_toggle` with the new
/// state.
pub fn checkbox(
    id: &'static str,
    label: impl Into<SharedString>,
    checked: bool,
    disabled: bool,
    on_toggle: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let box_colour: Hsla = if disabled {
        rgba(0xffffff4d).into()
    } else if checked {
        theme::primary_main()
    } else {
        rgba(0xffffffb3).into()
    };
    let icon = if checked {
        Material::CheckBox
    } else {
        Material::CheckBoxOutlineBlank
    };
    h_flex()
        .id(id)
        .group(id)
        .ml(ui_px(-11.))
        .text_base()
        .text_color(if disabled {
            Hsla::from(rgba(0xffffff80))
        } else {
            rgb(0xc2c2c2).into()
        })
        .when(!disabled, |row| {
            row.cursor_pointer()
                .on_click(move |_, window, cx| on_toggle(&!checked, window, cx))
        })
        .child(
            div()
                .p(ui_px(9.))
                .rounded_full()
                .when(!disabled, |b| {
                    b.group_hover(id, |s| s.bg(theme::primary_main().opacity(0.08)))
                })
                .child(Icon::new(icon).size(ui_px(24.)).text_color(box_colour)),
        )
        .child(label.into())
}

/// MUI's text button: the dialog's Cancel.
pub fn text_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    action_button(id)
        .px(ui_px(8.))
        .text_color(theme::primary_main())
        .cursor_pointer()
        .hover(|s| s.bg(theme::primary_main().opacity(0.08)))
        .child(label.into())
}

/// MUI's contained button with an `icon` after its `label`: the dialog's
/// submit.
pub fn contained_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: Material,
    disabled: bool,
) -> Stateful<Div> {
    action_button(id)
        .gap_2()
        .px_4()
        .map(|button| {
            if disabled {
                button.bg(rgba(0xffffff1f)).text_color(rgba(0xffffff4d))
            } else {
                button
                    .bg(theme::primary_main())
                    .text_color(rgb(0xffffff))
                    .shadow_sm()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::primary_dark()))
            }
        })
        .child(label.into())
        .child(Icon::new(icon).size(ui_px(20.)))
}

fn action_button(id: impl Into<ElementId>) -> Stateful<Div> {
    h_flex()
        .id(id)
        .py(ui_px(6.))
        .rounded(ui_px(4.))
        .text_sm()
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .line_height(relative(1.75))
}
