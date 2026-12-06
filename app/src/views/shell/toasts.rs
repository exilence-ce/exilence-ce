//! The toasts on screen (F18): each queued toast shows for six seconds or
//! until it is dismissed.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AsyncApp, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, Subscription, WeakEntity, Window, div,
};
use ipc::Locale;
use ipc::slices::{NotificationKind, Toast};

use crate::state::AppState;
use crate::theme::{self, ui_px};

/// How long a toast shows.
const TOAST_TIME: Duration = Duration::from_secs(6);

/// The toasts on screen, stacked bottom-left, newest at the bottom. Toasts
/// leave the app state's queue as soon as they reach it.
pub(super) struct ToastsView {
    stack: ToastStack,
    _subscription: Subscription,
}

impl ToastsView {
    pub(super) fn new(app_state: &Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let _subscription = cx.observe(app_state, |this, app_state, cx| this.take(&app_state, cx));
        let mut this = Self {
            stack: ToastStack::default(),
            _subscription,
        };
        this.take(app_state, cx);
        this
    }

    /// Shows every toast queued in `app_state`.
    fn take(&mut self, app_state: &Entity<AppState>, cx: &mut Context<Self>) {
        if app_state.read(cx).ui.pending_toasts.is_empty() {
            return;
        }
        let ids = app_state.update(cx, |state, _| {
            self.stack
                .show(state.ui.pending_toasts.drain(..), &state.locale)
        });
        for id in ids {
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                cx.background_executor().timer(TOAST_TIME).await;
                let _ = this.update(cx, |view, cx| view.dismiss(id, cx));
            })
            .detach();
        }
        cx.notify();
    }

    fn dismiss(&mut self, id: usize, cx: &mut Context<Self>) {
        self.stack.dismiss(id);
        cx.notify();
    }
}

impl Render for ToastsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut stack = v_flex()
            .absolute()
            .bottom_4()
            .left_4()
            .w(ui_px(340.))
            .gap_2();
        for toast in &self.stack.shown {
            let (accent, icon) = match toast.kind {
                NotificationKind::Info => (theme::primary_light(), IconName::Info),
                NotificationKind::Success => (theme::positive(), IconName::CircleCheck),
                NotificationKind::Warning => (cx.theme().warning, IconName::TriangleAlert),
                NotificationKind::Error => (theme::negative(), IconName::CircleAlert),
            };
            let id = toast.id;
            stack = stack.child(
                h_flex()
                    .id(("toast", id))
                    .w_full()
                    .p_3()
                    .gap_3()
                    .items_start()
                    .rounded_sm()
                    .bg(theme::modal_bg())
                    .border_1()
                    .border_color(theme::border_subtle())
                    .border_l_4()
                    .border_color(accent)
                    .child(Icon::new(icon).size(ui_px(16.)).text_color(accent))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_xs().font_semibold().child(toast.title.clone()))
                            .when_some(toast.description.clone(), |col, text| {
                                col.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_secondary())
                                        .child(text),
                                )
                            }),
                    )
                    .child(
                        Button::new(("dismiss-toast", id))
                            .cursor_pointer()
                            .ghost()
                            .xsmall()
                            .icon(IconName::X)
                            .on_click(cx.listener(move |this, _, _, cx| this.dismiss(id, cx))),
                    ),
            );
        }
        stack
    }
}

/// A toast on screen until it times out or is dismissed.
struct ShownToast {
    id: usize,
    kind: NotificationKind,
    title: String,
    description: Option<String>,
}

/// The toasts on screen, oldest first.
#[derive(Default)]
struct ToastStack {
    shown: Vec<ShownToast>,
    next_id: usize,
}

impl ToastStack {
    /// Shows each of `toasts`, in order; returns their ids.
    fn show(&mut self, toasts: impl Iterator<Item = Toast>, locale: &Locale) -> Vec<usize> {
        toasts
            .map(|toast| {
                let id = self.next_id;
                self.next_id += 1;
                self.shown.push(ShownToast {
                    id,
                    kind: toast.kind,
                    title: locale.text(&toast.message),
                    description: toast.description.as_ref().map(|d| locale.text(d)),
                });
                id
            })
            .collect()
    }

    fn dismiss(&mut self, id: usize) {
        self.shown.retain(|toast| toast.id != id);
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use gpui_kit::AppContext as _;
    use ipc::MessageKey;

    use super::*;
    use crate::test_support::{app_state, test_core};

    fn toast(message: MessageKey) -> Toast {
        Toast {
            kind: NotificationKind::Error,
            message: message.into(),
            description: None,
        }
    }

    fn titles(stack: &ToastStack) -> Vec<String> {
        stack.shown.iter().map(|t| t.title.clone()).collect()
    }

    #[test]
    fn f18_toasts_queued_together_are_all_shown_until_each_is_dismissed() {
        let locale = Locale::english();
        let mut stack = ToastStack::default();

        let ids = stack.show(
            [
                toast(MessageKey::NotificationSnapshotFailed),
                toast(MessageKey::NotificationSignedOut),
            ]
            .into_iter(),
            &locale,
        );

        assert_eq!(
            titles(&stack),
            [
                locale.text(&MessageKey::NotificationSnapshotFailed.into()),
                locale.text(&MessageKey::NotificationSignedOut.into()),
            ]
        );
        stack.dismiss(ids[0]);
        assert_eq!(
            titles(&stack),
            [locale.text(&MessageKey::NotificationSignedOut.into())]
        );
    }

    #[gpui::test]
    fn f18_a_queued_toast_shows_at_once_for_six_seconds(cx: &mut TestAppContext) {
        let test = test_core();
        let state = app_state(cx, &test.core);
        let toasts = cx.new(|cx| ToastsView::new(&state, cx));

        state.update(cx, |state, cx| {
            state
                .ui
                .pending_toasts
                .push_back(toast(MessageKey::NotificationSnapshotFailed));
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(toasts.read_with(cx, |view, _| view.stack.shown.len()), 1);
        assert!(state.read_with(cx, |state, _| state.ui.pending_toasts.is_empty()));

        cx.executor()
            .advance_clock(TOAST_TIME - Duration::from_millis(1));
        assert_eq!(toasts.read_with(cx, |view, _| view.stack.shown.len()), 1);
        cx.executor().advance_clock(Duration::from_millis(1));
        assert_eq!(toasts.read_with(cx, |view, _| view.stack.shown.len()), 0);
    }
}
