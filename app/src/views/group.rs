//! Group view: create/join/leave a group and toggle included members.

use std::sync::Arc;

use exilence_core::group::{self, Entry};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AppContext as _, AsyncApp, Context, Entity, IntoElement, ParentElement as _, Render,
    Styled as _, Subscription, WeakEntity, Window, div,
};
use ipc::command::GroupForm;
use ipc::{Message, MessageKey};

use crate::state::AppState;
use crate::theme::{self, ui_px};
use crate::views::profiles::random_profile_name;

/// Group collaboration view.
pub struct GroupView {
    app_state: Entity<AppState>,
    name_input: Entity<InputState>,
    password_input: Entity<InputState>,
    creating: bool,
    submitting: bool,
    error: Option<String>,
    _subscription: Subscription,
}

impl GroupView {
    /// Creates `GroupView` subscribed to `app_state`.
    pub fn new(app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (name_placeholder, password_placeholder) = {
            let locale = &app_state.read(cx).locale;
            (
                locale.key(MessageKey::GroupNamePlaceholder),
                locale.key(MessageKey::GroupPasswordPlaceholder),
            )
        };
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder(name_placeholder));
        let password_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(password_placeholder));
        let _subscription = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            name_input,
            password_input,
            creating: false,
            submitting: false,
            error: None,
            _subscription,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let form = GroupForm {
            name: self.name_input.read(cx).value().trim().to_owned(),
            password: self.password_input.read(cx).value().to_string(),
        };
        let entry = if self.creating {
            Entry::Create
        } else {
            Entry::Join
        };
        self.submitting = true;
        self.error = None;
        let core = Arc::clone(&self.app_state.read(cx).core);
        let (tx, rx) = tokio::sync::oneshot::channel();
        core.spawn({
            let core = Arc::clone(&core);
            async move {
                let res = group::enter(&core, entry, form).await;
                let _ = tx.send(res);
            }
        });
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Ok(res) = rx.await else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                view.submitting = false;
                if let Err(err) = res {
                    view.error = Some(view.app_state.read(cx).locale.text(&err.message()));
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for GroupView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (group_name, members, offline, superseded, busy) = {
            let state = self.app_state.read(cx);
            (
                state.ui.slices.group.name.clone(),
                state.ui.slices.group.members.clone(),
                state.ui.slices.session.offline,
                state.ui.slices.session.superseded,
                state.ui.slices.status.operation_running,
            )
        };
        let key = |key, cx: &Context<Self>| self.app_state.read(cx).locale.key(key);

        if let Some(name) = group_name {
            let heading = self
                .app_state
                .read(cx)
                .locale
                .text(&Message::new(MessageKey::GroupCurrent).arg("name", name.as_str()));
            let status = key(
                if superseded {
                    MessageKey::GroupStatusSuperseded
                } else {
                    MessageKey::ErrorOffline
                },
                cx,
            );
            let leave_label = key(MessageKey::GroupLeave, cx);
            let leave_body = key(MessageKey::GroupLeaveBody, cx);
            let cancel_label = key(MessageKey::Cancel, cx);
            let confirm_label = key(MessageKey::GroupLeaveConfirm, cx);
            let players_label = key(MessageKey::GroupPlayers, cx);
            let leave_state = self.app_state.clone();
            let mut list = v_flex().gap_2();
            for (idx, member) in members.iter().enumerate() {
                let member_state = self.app_state.clone();
                let account_id = member.account_id.clone();
                list = list.child(
                    Checkbox::new(("group-member", idx))
                        .label(member.account_name.clone())
                        .checked(member.selected)
                        .on_change(move |checked, _, cx| {
                            let core = Arc::clone(&member_state.read(cx).core);
                            let id = account_id.clone();
                            let selected = *checked;
                            core.spawn({
                                let core = Arc::clone(&core);
                                async move {
                                    group::set_player_selected(&core, &id, selected).await;
                                }
                            });
                        }),
                );
            }

            return v_flex()
                .size_full()
                .gap_4()
                .p_4()
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .child(
                            h_flex()
                                .gap_3()
                                .items_center()
                                .child(div().text_lg().font_semibold().child(heading))
                                .when(offline || superseded, |row| {
                                    row.child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().warning)
                                            .child(status),
                                    )
                                }),
                        )
                        .child(
                            Popover::new("leave-group-popover")
                                .anchor(Anchor::TopRight)
                                .trigger(
                                    Button::new("leave-group")
                                        .danger()
                                        .small()
                                        .label(leave_label)
                                        .disabled(busy),
                                )
                                .content(move |_, _, cx| {
                                    let popover = cx.entity();
                                    let pop_cancel = popover.clone();
                                    let state = leave_state.clone();
                                    v_flex()
                                        .w(ui_px(200.))
                                        .gap_2()
                                        .child(div().text_xs().child(leave_body.clone()))
                                        .child(
                                            h_flex()
                                                .gap_2()
                                                .justify_end()
                                                .child(
                                                    Button::new("cancel-leave-group")
                                                        .ghost()
                                                        .xsmall()
                                                        .label(cancel_label.clone())
                                                        .on_click(move |_, window, cx| {
                                                            pop_cancel.update(cx, |p, cx| {
                                                                p.dismiss(window, cx)
                                                            });
                                                        }),
                                                )
                                                .child(
                                                    Button::new("confirm-leave-group")
                                                        .danger()
                                                        .xsmall()
                                                        .label(confirm_label.clone())
                                                        .on_click(move |_, window, cx| {
                                                            let core =
                                                                Arc::clone(&state.read(cx).core);
                                                            core.spawn({
                                                                let core = Arc::clone(&core);
                                                                async move {
                                                                    if let Err(err) =
                                                                        group::leave(&core).await
                                                                    {
                                                                        log::warn!(
                                                                            "leave group failed: {err}"
                                                                        );
                                                                    }
                                                                }
                                                            });
                                                            popover.update(cx, |p, cx| {
                                                                p.dismiss(window, cx)
                                                            });
                                                        }),
                                                ),
                                        )
                                }),
                        ),
                )
                .child(
                    v_flex()
                        .gap_2()
                        .p_4()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().group_box)
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(players_label),
                        )
                        .child(list),
                )
                .into_any_element();
        }

        let join_label = key(MessageKey::GroupJoin, cx);
        let create_label = key(MessageKey::GroupCreate, cx);
        let title = key(MessageKey::GroupTitle, cx);
        let submit_label = if self.creating {
            create_label.clone()
        } else {
            join_label.clone()
        };
        let join_btn = Button::new("group-mode-join")
            .small()
            .label(join_label)
            .on_click(cx.listener(|this, _, _, cx| {
                this.creating = false;
                this.error = None;
                cx.notify();
            }));
        let create_btn = Button::new("group-mode-create")
            .small()
            .label(create_label)
            .on_click(cx.listener(|this, _, _, cx| {
                this.creating = true;
                this.error = None;
                cx.notify();
            }));

        div()
            .size_full()
            .p_4()
            .child(
                v_flex()
                    .w(ui_px(420.))
                    .gap_4()
                    .p_6()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme::border_subtle())
                    .bg(cx.theme().group_box)
                    .child(div().text_lg().font_semibold().child(title))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(if !self.creating {
                                join_btn.primary()
                            } else {
                                join_btn.outline()
                            })
                            .child(if self.creating {
                                create_btn.primary()
                            } else {
                                create_btn.outline()
                            }),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div().flex_1().child(
                                    Input::new(&self.name_input)
                                        .border_color(theme::widget_divider())
                                        .when_some(theme::input_bg(), |el, bg| el.bg(bg)),
                                ),
                            )
                            .when(self.creating, |row| {
                                row.child(
                                    Button::new("group-random-name")
                                        .ghost()
                                        .small()
                                        .icon(IconName::Dices)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            let name = random_profile_name();
                                            this.name_input.update(cx, |input, cx| {
                                                input.set_value(name, window, cx);
                                            });
                                        })),
                                )
                            }),
                    )
                    .child(
                        Input::new(&self.password_input)
                            .mask_toggle()
                            .border_color(theme::widget_divider())
                            .when_some(theme::input_bg(), |el, bg| el.bg(bg)),
                    )
                    .when_some(self.error.clone(), |col, err| {
                        col.child(div().text_xs().text_color(cx.theme().danger).child(err))
                    })
                    .child(
                        Button::new("group-submit")
                            .primary()
                            .label(submit_label)
                            .disabled(self.submitting || busy)
                            .loading(self.submitting)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.submit(cx);
                            })),
                    ),
            )
            .into_any_element()
    }
}
