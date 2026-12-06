//! The dialog over the shell: one at a time, opened and closed in one place.
//! The legacy import offer is not one of them: it shows while the core offers
//! it (F21).

use std::sync::Arc;

use exilence_core::onboarding;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Sizable as _, StyledExt as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
};
use ipc::MessageKey;

use super::ShellView;
use crate::core_call;
use crate::theme::{self, ui_px};
use crate::views::widgets::{modal_backdrop, modal_card};

/// What's New or Credits (F19).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InfoModal {
    WhatsNew,
    Credits,
}

/// The markdown an info dialog shows, read from the client repository.
pub(super) enum InfoText {
    Loading,
    Loaded(SharedString),
    Unavailable,
}

/// A dialog the user opened.
pub(super) enum Dialog {
    /// Create or edit a Profile (F2).
    Profile,
    /// Remove Snapshots (F12).
    RemoveSnapshots,
    /// What's New or Credits (F19, D11).
    Info(InfoModal, InfoText),
}

impl Dialog {
    /// Whether a click beside the dialog closes it: not for a Profile (F2).
    const fn closes_on_outside_click(&self) -> bool {
        !matches!(self, Self::Profile)
    }
}

impl ShellView {
    pub(super) fn open_dialog(&mut self, dialog: Dialog, cx: &mut Context<Self>) {
        self.dialog = Some(dialog);
        cx.notify();
    }

    pub(super) fn close_dialog(&mut self, cx: &mut Context<Self>) {
        self.dialog = None;
        cx.notify();
    }

    /// Opens What's New or Credits and reads its markdown from the client
    /// repository (F19, D11).
    pub(super) fn open_info(&mut self, modal: InfoModal, cx: &mut Context<Self>) {
        self.open_dialog(Dialog::Info(modal, InfoText::Loading), cx);
        let core = Arc::clone(&self.app_state.read(cx).core);
        core_call::run(
            cx,
            &core,
            move |core| async move {
                match modal {
                    InfoModal::WhatsNew => onboarding::changelog(&core).await,
                    InfoModal::Credits => onboarding::credits(&core).await,
                }
            },
            move |view, text, cx| {
                if let Some(Dialog::Info(open, shown)) = &mut view.dialog
                    && *open == modal
                {
                    *shown = match text {
                        Ok(text) => InfoText::Loaded(text.into()),
                        Err(error) => {
                            log::warn!("cannot read {modal:?}: {error:?}");
                            InfoText::Unavailable
                        }
                    };
                    cx.notify();
                }
            },
        );
    }

    /// The open dialog over the window, on its backdrop. Signed out, only
    /// What's New and Credits show.
    pub(super) fn render_dialog(
        &self,
        signed_in: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.dialog.as_ref()?;
        let card = match dialog {
            Dialog::Profile if signed_in => self.profiles.clone().into_any_element(),
            Dialog::RemoveSnapshots if signed_in => self.render_remove_snapshots(window, cx),
            Dialog::Info(modal, text) => self.render_info(*modal, text, window, cx),
            Dialog::Profile | Dialog::RemoveSnapshots => return None,
        };
        Some(
            modal_backdrop("dialog-backdrop")
                .when(dialog.closes_on_outside_click(), |backdrop| {
                    backdrop.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.close_dialog(cx)),
                    )
                })
                .child(card)
                .into_any_element(),
        )
    }

    fn render_remove_snapshots(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let title = self
            .app_state
            .read(cx)
            .locale
            .key(MessageKey::SnapshotsRemove);
        modal_card()
            .w(ui_px(480.))
            .h(theme::dialog_height(540., window))
            .p_5()
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(div().text_lg().font_semibold().child(title))
                    .child(
                        Button::new("close-snapshots-modal")
                            .cursor_pointer()
                            .ghost()
                            .small()
                            .icon(IconName::X)
                            .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
                    ),
            )
            .child(div().flex_1().min_h_0().child(self.snapshots.clone()))
            .into_any_element()
    }

    /// What's New or Credits: the client repository's markdown, rendered.
    fn render_info(
        &self,
        modal: InfoModal,
        text: &InfoText,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = &self.app_state.read(cx).locale;
        let title = locale.key(match modal {
            InfoModal::WhatsNew => MessageKey::WhatsNewTitle,
            InfoModal::Credits => MessageKey::SupportCredits,
        });
        let body = match text {
            InfoText::Loaded(markdown) => TextView::markdown("info-markdown", markdown.clone())
                .text_sm()
                .into_any_element(),
            InfoText::Loading | InfoText::Unavailable => div()
                .text_sm()
                .text_color(theme::text_secondary())
                .child(locale.key(if matches!(text, InfoText::Loading) {
                    MessageKey::InfoDialogLoading
                } else {
                    MessageKey::InfoDialogUnavailable
                }))
                .into_any_element(),
        };
        let close_label = locale.key(MessageKey::InfoDialogClose);
        modal_card()
            .w(ui_px(560.))
            .max_h(theme::dialog_height(600., window))
            .p_5()
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(div().text_lg().font_semibold().child(title))
                    .child(
                        Button::new("close-info-modal")
                            .cursor_pointer()
                            .ghost()
                            .small()
                            .icon(IconName::X)
                            .tooltip(close_label)
                            .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
                    ),
            )
            .child(
                div()
                    .id("info-modal-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
            .into_any_element()
    }
}
