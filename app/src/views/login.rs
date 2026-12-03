//! Login view: platform selector, OAuth browser launch, and link copy.

use std::sync::Arc;

use exilence_core::auth;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::{
    App, Entity, IntoElement, ParentElement as _, Styled as _, Window, div, px,
};
use ipc::MessageKey;
use ipc::slices::{LoginState, Platform};

use crate::state::AppState;

const PLATFORMS: [(Platform, MessageKey); 3] = [
    (Platform::Pc, MessageKey::PlatformPc),
    (Platform::Xbox, MessageKey::PlatformXbox),
    (Platform::Playstation, MessageKey::PlatformPlaystation),
];

/// Renders the sign-in screen.
pub fn render(app_state: &Entity<AppState>, _window: &mut Window, cx: &mut App) -> impl IntoElement {
    let (title, platform_label, authorize_label, copy_hint, copy_label, signing_in, selected) = {
        let state = app_state.read(cx);
        let signing_in = state.ui.slices.session.login == LoginState::SigningIn;
        (
            state.locale.key(MessageKey::AppTitle),
            state.locale.key(MessageKey::LoginPlatform),
            state.locale.key(if signing_in {
                MessageKey::LoginSigningIn
            } else {
                MessageKey::LoginAuthorize
            }),
            state.locale.key(MessageKey::LoginCopyLinkHint),
            state.locale.key(MessageKey::LoginCopyLink),
            signing_in,
            state.selected_platform,
        )
    };

    let mut platform_buttons = h_flex().gap_2();
    for (platform, key) in PLATFORMS {
        let label = app_state.read(cx).locale.key(key);
        let active = selected == platform;
        let state_handle = app_state.clone();
        let id = match platform {
            Platform::Pc => "platform-pc",
            Platform::Xbox => "platform-xbox",
            Platform::Playstation => "platform-playstation",
        };
        let button = Button::new(id)
            .label(label)
            .disabled(signing_in)
            .on_click(move |_, _, cx| {
                state_handle.update(cx, |state, cx| {
                    state.selected_platform = platform;
                    cx.notify();
                });
            });
        platform_buttons = platform_buttons.child(if active {
            button.primary()
        } else {
            button.outline()
        });
    }

    let auth_state = app_state.clone();
    let copy_state = app_state.clone();

    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(cx.theme().background)
        .child(
            v_flex()
                .w(px(420.))
                .gap_4()
                .p_6()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().group_box)
                .child(div().text_xl().font_semibold().child(title))
                .child(
                    v_flex()
                        .gap_2()
                        .child(
                            Label::new(platform_label)
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(platform_buttons),
                )
                .child(
                    Button::new("login-authorize")
                        .primary()
                        .label(authorize_label)
                        .disabled(signing_in)
                        .loading(signing_in)
                        .on_click(move |_, _, cx| {
                            let (core, platform) = {
                                let state = auth_state.read(cx);
                                (Arc::clone(&state.core), state.selected_platform)
                            };
                            core.spawn({
                                let core = Arc::clone(&core);
                                async move {
                                    if let Err(error) = auth::start_login(&core, platform).await {
                                        log::warn!("start_login failed: {error}");
                                    }
                                }
                            });
                        }),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(copy_hint),
                        )
                        .child(
                            Button::new("login-copy-link")
                                .ghost()
                                .label(copy_label)
                                .disabled(signing_in)
                                .on_click(move |_, _, cx| {
                                    let core = Arc::clone(&copy_state.read(cx).core);
                                    auth::copy_login_link(&core);
                                }),
                        ),
                ),
        )
}
