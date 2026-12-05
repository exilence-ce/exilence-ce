//! Login view: platform selector, OAuth browser launch, and link copy.

use std::sync::{Arc, OnceLock};

use exilence_core::auth;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Entity, Image, ImageFormat, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window,
    div, img, px, rgba,
};
use ipc::MessageKey;
use ipc::slices::{LoginState, Platform};

use crate::state::AppState;
use crate::theme::{self, ui_px};

const APP_ICON_PNG: &[u8] = include_bytes!("../../icons/128x128.png");

const PLATFORMS: [(Platform, MessageKey, IconName); 3] = [
    (Platform::Pc, MessageKey::PlatformPc, IconName::Monitor),
    (Platform::Xbox, MessageKey::PlatformXbox, IconName::Gamepad2),
    (
        Platform::Playstation,
        MessageKey::PlatformPlaystation,
        IconName::Gamepad2,
    ),
];

fn app_logo() -> Arc<Image> {
    static LOGO: OnceLock<Arc<Image>> = OnceLock::new();
    Arc::clone(
        LOGO.get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Png, APP_ICON_PNG.to_vec()))),
    )
}

/// Renders the sign-in screen.
pub fn render(
    app_state: &Entity<AppState>,
    _window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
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
    let (tagline, browser_not_opened, oauth_footer) = {
        let locale = &app_state.read(cx).locale;
        (
            locale.key(MessageKey::LoginTagline),
            locale.key(MessageKey::LoginBrowserNotOpened),
            locale.key(MessageKey::LoginOauthFooter),
        )
    };

    let mut platform_buttons = h_flex()
        .w_full()
        .gap_1()
        .p_1()
        .rounded(px(6.))
        .bg(theme::background())
        .border_1()
        .border_color(theme::border_subtle());
    for (platform, key, icon) in PLATFORMS {
        let label = app_state.read(cx).locale.key(key);
        let active = selected == platform;
        let state_handle = app_state.clone();
        let id = match platform {
            Platform::Pc => "platform-pc",
            Platform::Xbox => "platform-xbox",
            Platform::Playstation => "platform-playstation",
        };
        platform_buttons = platform_buttons.child(
            h_flex()
                .id(id)
                .flex_1()
                .h(ui_px(30.))
                .gap_1p5()
                .px_2()
                .rounded(px(4.))
                .items_center()
                .justify_center()
                .text_xs()
                .font_medium()
                .border_1()
                .border_color(if active {
                    theme::primary_light()
                } else {
                    rgba(0x00000000).into()
                })
                .when(active, |el| el.bg(theme::nav_active_bg()))
                .text_color(if active {
                    cx.theme().foreground
                } else {
                    theme::text_secondary()
                })
                .when(signing_in, |el| el.opacity(0.5))
                .when(!signing_in, |el| {
                    el.cursor_pointer()
                        .when(!active, |el| el.hover(|s| s.bg(rgba(0xffffff0a))))
                        .on_click(move |_, _, cx| {
                            state_handle.update(cx, |state, cx| {
                                state.selected_platform = platform;
                                cx.notify();
                            });
                        })
                })
                .child(Icon::new(icon).size(ui_px(14.)))
                .child(label),
        );
    }

    let auth_state = app_state.clone();
    let copy_state = app_state.clone();

    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme::pane_bg())
        .child(
            v_flex()
                .w(ui_px(400.))
                .gap_5()
                .p_6()
                .rounded_lg()
                .border_1()
                .border_color(theme::border_subtle())
                .bg(theme::paper())
                .shadow_lg()
                .child(
                    h_flex()
                        .gap_3()
                        .items_center()
                        .child(
                            img(app_logo())
                                .size(ui_px(36.))
                                .rounded(px(6.))
                                .object_fit(ObjectFit::Contain),
                        )
                        .child(
                            v_flex()
                                .gap_0p5()
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_baseline()
                                        .child(
                                            div()
                                                .text_lg()
                                                .font_semibold()
                                                .text_color(cx.theme().foreground)
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme::text_secondary())
                                                .child(format!("v{}", env!("CARGO_PKG_VERSION"))),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_secondary())
                                        .child(tagline),
                                ),
                        ),
                )
                .child(
                    v_flex()
                        .gap_2()
                        .child(
                            Label::new(platform_label)
                                .text_xs()
                                .font_medium()
                                .text_color(theme::text_secondary()),
                        )
                        .child(platform_buttons),
                )
                .child(
                    Button::new("login-authorize")
                        .primary()
                        .w_full()
                        .icon(IconName::ExternalLink)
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
                .child(div().h(px(1.)).w_full().bg(theme::border_subtle()))
                .child(
                    v_flex()
                        .gap_3()
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_secondary())
                                        .child(browser_not_opened),
                                )
                                .child(
                                    Button::new("login-copy-link")
                                        .outline()
                                        .xsmall()
                                        .icon(IconName::Copy)
                                        .label(copy_label)
                                        .tooltip(copy_hint)
                                        .disabled(signing_in)
                                        .on_click(move |_, _, cx| {
                                            let core = Arc::clone(&copy_state.read(cx).core);
                                            auth::copy_login_link(&core);
                                        }),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_1p5()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .text_color(theme::text_secondary())
                                .child(Icon::new(IconName::ShieldCheck).size(ui_px(13.)))
                                .child(oauth_footer),
                        ),
                ),
        )
}
