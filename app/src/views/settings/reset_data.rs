//! Reset data (F17): armed by a first click, confirmed by a second, then the
//! core deletes the app's data and the app restarts.

use std::sync::Arc;

use exilence_core::reset;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window,
    div,
};
use ipc::MessageKey;

use crate::core_call::CoreCall;
use crate::state::AppState;
use crate::theme;
use crate::views::widgets::PointerExt as _;

pub struct ResetDataView {
    app_state: Entity<AppState>,
    armed: bool,
    resetting: CoreCall,
    _subscription: Subscription,
}

impl ResetDataView {
    pub fn new(app_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let _subscription = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            armed: false,
            resetting: CoreCall::default(),
            _subscription,
        }
    }

    fn set_armed(&mut self, armed: bool, cx: &mut Context<Self>) {
        self.armed = armed;
        cx.notify();
    }

    fn reset_data(&mut self, cx: &mut Context<Self>) {
        let core = Arc::clone(&self.app_state.read(cx).core);
        self.resetting.start(
            cx,
            &core,
            |view| &mut view.resetting,
            |core| async move {
                let data_dir = core.data_dir.clone();
                reset::prepare(&core, &data_dir).await
            },
            |_, (), cx| {
                if let Err(error) =
                    crate::restart::this_app().and_then(|app| crate::restart::after_exit(&app))
                {
                    log::warn!("cannot restart after Reset data: {error}");
                }
                cx.quit();
            },
        );
    }
}

impl Render for ResetDataView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = &self.app_state.read(cx).locale;
        let error = self.resetting.error().map(|error| locale.text(error));
        let resetting = self.resetting.is_busy();
        let controls = if self.armed {
            h_flex()
                .gap_2()
                .child(
                    Button::new("confirm-reset")
                        .danger()
                        .small()
                        .label(locale.key(MessageKey::SettingsResetDataConfirmRestart))
                        .disabled_or_pointer(resetting)
                        .loading(resetting)
                        .on_click(cx.listener(|this, _, _, cx| this.reset_data(cx))),
                )
                .child(
                    Button::new("cancel-reset")
                        .cursor_pointer()
                        .ghost()
                        .small()
                        .label(locale.key(MessageKey::SettingsResetDataCancel))
                        .on_click(cx.listener(|this, _, _, cx| this.set_armed(false, cx))),
                )
                .into_any_element()
        } else {
            Button::new("arm-reset")
                .cursor_pointer()
                .danger()
                .small()
                .label(locale.key(MessageKey::SettingsResetDataButton))
                .on_click(cx.listener(|this, _, _, cx| this.set_armed(true, cx)))
                .into_any_element()
        };
        v_flex()
            .gap_2()
            .items_end()
            .child(controls)
            .when_some(error, |col, err| {
                col.child(div().text_xs().text_color(theme::negative()).child(err))
            })
    }
}
