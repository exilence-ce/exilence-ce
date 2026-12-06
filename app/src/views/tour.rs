//! The guided tour (F19): legacy's steps except bulk sell, each a card that
//! points at part of the main window while the rest of it is dimmed.

use std::collections::HashMap;
use std::sync::Arc;

use exilence_core::onboarding;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, BorderStyle, Bounds, Context, Entity, EventEmitter, FocusHandle,
    Global, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Pixels, Point,
    Render, Size, StatefulInteractiveElement as _, Styled as _, Subscription, Window, anchored,
    canvas, div, fill, outline, point, rgba,
};
use ipc::MessageKey;
use ipc::slices::LoginState;

use crate::core_call;
use crate::state::AppState;
use crate::theme::{self, ui_px};
use crate::views::widgets::PointerExt as _;

/// A step of the tour, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TourStep {
    Welcome,
    NetWorth,
    Settings,
    Profile,
    Snapshot,
    Overlay,
    Group,
    Notifications,
    CurrencySwitch,
    ResetIncome,
    SupportPanel,
}

impl TourStep {
    pub const ALL: [Self; 11] = [
        Self::Welcome,
        Self::NetWorth,
        Self::Settings,
        Self::Profile,
        Self::Snapshot,
        Self::Overlay,
        Self::Group,
        Self::Notifications,
        Self::CurrencySwitch,
        Self::ResetIncome,
        Self::SupportPanel,
    ];

    /// The card's title.
    pub const fn title(self) -> MessageKey {
        match self {
            Self::Welcome => MessageKey::TourInitialTitle,
            Self::NetWorth => MessageKey::TourNetWorthTitle,
            Self::Settings => MessageKey::TourSettingsTitle,
            Self::Profile => MessageKey::TourProfileTitle,
            Self::Snapshot => MessageKey::TourSnapshotTitle,
            Self::Overlay => MessageKey::TourOverlayTitle,
            Self::Group => MessageKey::TourGroupTitle,
            Self::Notifications => MessageKey::TourNotificationsTitle,
            Self::CurrencySwitch => MessageKey::TourCurrencySwitchTitle,
            Self::ResetIncome => MessageKey::TourResetIncomeTitle,
            Self::SupportPanel => MessageKey::TourSupportPanelTitle,
        }
    }

    /// The card's text, and the second paragraph some steps have.
    pub const fn body(self) -> (MessageKey, Option<MessageKey>) {
        match self {
            Self::Welcome => (MessageKey::TourInitialBody, None),
            Self::NetWorth => (MessageKey::TourNetWorthBody, None),
            Self::Settings => (MessageKey::TourSettingsBody, None),
            Self::Profile => (
                MessageKey::TourProfileBody,
                Some(MessageKey::TourProfileBody2),
            ),
            Self::Snapshot => (
                MessageKey::TourSnapshotBody,
                Some(MessageKey::TourSnapshotBody2),
            ),
            Self::Overlay => (MessageKey::TourOverlayBody, None),
            Self::Group => (MessageKey::TourGroupBody, None),
            Self::Notifications => (MessageKey::TourNotificationsBody, None),
            Self::CurrencySwitch => (MessageKey::TourCurrencySwitchBody, None),
            Self::ResetIncome => (MessageKey::TourResetIncomeBody, None),
            Self::SupportPanel => (MessageKey::TourSupportPanelBody, None),
        }
    }
}

/// Where the targets were laid out. `current` fills while a frame
/// prepaints; the tour reads `previous`, the last frame's.
#[derive(Default)]
struct TourTargets {
    running: bool,
    previous: HashMap<TourStep, Bounds<Pixels>>,
    current: HashMap<TourStep, Bounds<Pixels>>,
}

impl Global for TourTargets {}

/// Marks its parent, which must be `relative`, as `step`'s target: a layer
/// the parent's size that records where it lies. While the tour runs, a
/// target that moved draws the window again, so the tour follows it.
pub fn target(step: TourStep) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let targets = cx.default_global::<TourTargets>();
            if targets.running && targets.previous.get(&step) != Some(&bounds) {
                window.on_next_frame(|window, _| window.refresh());
            }
            targets.current.insert(step, bounds);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Starts a frame: `step`'s target as the last frame laid it out, `None`
/// when it was not shown or no tour runs.
pub fn begin_frame(step: Option<TourStep>, cx: &mut App) -> Option<Bounds<Pixels>> {
    let targets = cx.default_global::<TourTargets>();
    targets.running = step.is_some();
    targets.previous = std::mem::take(&mut targets.current);
    step.and_then(|step| targets.previous.get(&step).copied())
}

/// Dims its parent's area except `hole`, which it rings.
pub fn mask(hole: Option<Bounds<Pixels>>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |area, (), window, _| {
            let dim = theme::modal_backdrop();
            let Some(hole) = hole.map(|h| h.dilate(ui_px(4.)).intersect(&area)) else {
                window.paint_quad(fill(area, dim));
                return;
            };
            for part in [
                Bounds::from_corners(area.origin, point(area.right(), hole.top())),
                Bounds::from_corners(point(area.left(), hole.bottom()), area.bottom_right()),
                Bounds::from_corners(point(area.left(), hole.top()), hole.bottom_left()),
                Bounds::from_corners(hole.top_right(), point(area.right(), hole.bottom())),
            ] {
                window.paint_quad(fill(part, dim));
            }
            window.paint_quad(
                outline(hole, theme::primary_light(), BorderStyle::Solid)
                    .border_widths(ui_px(2.))
                    .corner_radii(ui_px(4.)),
            );
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Where the card for `target` goes in a window of `viewport`, `gap` away:
/// to the right of a target at the left edge, else below a target in the
/// upper half and above one in the lower half, aligned with the target's side
/// nearer the window's middle.
pub fn card_position(
    target: Bounds<Pixels>,
    viewport: Size<Pixels>,
    gap: Pixels,
) -> (Point<Pixels>, Anchor) {
    if target.right() < viewport.width / 4. {
        return (point(target.right() + gap, target.top()), Anchor::TopLeft);
    }
    let right = target.center().x > viewport.width / 2.;
    let x = if right { target.right() } else { target.left() };
    if target.center().y > viewport.height / 2. {
        let anchor = if right {
            Anchor::BottomRight
        } else {
            Anchor::BottomLeft
        };
        (point(x, target.top() - gap), anchor)
    } else {
        let anchor = if right {
            Anchor::TopRight
        } else {
            Anchor::TopLeft
        };
        (point(x, target.bottom() + gap), anchor)
    }
}

/// What the tour tells the window it runs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TourEvent {
    /// The first tour ended: What's New opens by itself, once (F19).
    FirstEnded,
}

/// The guided tour over the main window. It starts by itself when signed in
/// with no legacy import offer waiting (F21 comes first), unless it was
/// completed or already ran this session; it stops at sign-out. The support
/// panel retakes it ([`TourView::start`]).
pub struct TourView {
    app_state: Entity<AppState>,
    /// The step shown while the tour runs.
    step: Option<usize>,
    /// The tour ran this session, so it does not start again by itself.
    ran: bool,
    focus: FocusHandle,
    _subscription: Subscription,
}

impl EventEmitter<TourEvent> for TourView {}

impl TourView {
    pub fn new(app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _subscription = cx.observe_in(&app_state, window, |tour, _, window, cx| {
            tour.follow(window, cx);
        });
        let mut tour = Self {
            app_state,
            step: None,
            ran: false,
            focus: cx.focus_handle(),
            _subscription,
        };
        tour.follow(window, cx);
        tour
    }

    /// Starts or stops the tour after the app's state changed.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let slices = &self.app_state.read(cx).ui.slices;
        if slices.session.login != LoginState::SignedIn {
            if self.step.take().is_some() {
                cx.notify();
            }
            return;
        }
        let starts = self.step.is_none()
            && !self.ran
            && slices.legacy_import.offer.is_none()
            && !slices.settings.tour_completed;
        if starts {
            self.start(window, cx);
        }
    }

    /// Shows the first step and takes the keyboard.
    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.step = Some(0);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Shows step `ix`, if there is one.
    fn show(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < TourStep::ALL.len() {
            self.step = Some(ix);
            cx.notify();
        }
    }

    /// Ends the tour and stores that it was completed; after the first tour
    /// the window hears [`TourEvent::FirstEnded`].
    fn end(&mut self, cx: &mut Context<Self>) {
        self.step = None;
        self.ran = true;
        cx.notify();
        let core = Arc::clone(&self.app_state.read(cx).core);
        core_call::run(
            cx,
            &core,
            |core| async move { onboarding::complete_tour(&core).await },
            |_, first, cx| match first {
                Ok(true) => cx.emit(TourEvent::FirstEnded),
                Ok(false) => {}
                Err(error) => log::warn!("cannot complete the tour: {error:?}"),
            },
        );
    }

    /// Step `ix` over the window: the window dimmed except `target`, and the
    /// step's card beside it, or in the middle when the step has no target
    /// in view.
    fn render_step(
        &self,
        ix: usize,
        target: Option<Bounds<Pixels>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let step = TourStep::ALL[ix];
        let last = ix + 1 == TourStep::ALL.len();
        let locale = &self.app_state.read(cx).locale;
        let (body, body2) = step.body();
        let mut dots = h_flex().gap_1p5().items_center();
        for dot in 0..TourStep::ALL.len() {
            dots = dots.child(
                div()
                    .id(("tour-dot", dot))
                    .size(ui_px(8.))
                    .rounded_full()
                    .cursor_pointer()
                    .bg(if dot == ix {
                        theme::primary_light()
                    } else {
                        rgba(0xffffff40).into()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.show(dot, cx))),
            );
        }
        let card = v_flex()
            .w(ui_px(400.))
            .p_4()
            .gap_2()
            .rounded_sm()
            .bg(theme::modal_bg())
            .border_1()
            .border_color(theme::widget_divider())
            .shadow_lg()
            .child(
                div()
                    .text_lg()
                    .font_semibold()
                    .child(locale.key(step.title())),
            )
            .child(div().text_sm().child(locale.key(body)))
            .when_some(body2, |card, body2| {
                card.child(div().text_sm().child(locale.key(body2)))
            })
            .child(
                h_flex()
                    .pt_2()
                    .justify_between()
                    .items_center()
                    .child(
                        Button::new("tour-back")
                            .ghost()
                            .small()
                            .label(locale.key(MessageKey::TourBack))
                            .disabled_or_pointer(ix == 0)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.show(ix.saturating_sub(1), cx);
                            })),
                    )
                    .child(dots)
                    .child(
                        Button::new("tour-next")
                            .cursor_pointer()
                            .primary()
                            .font_semibold()
                            .small()
                            .label(locale.key(if last {
                                MessageKey::TourLetsBegin
                            } else {
                                MessageKey::TourNext
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if last {
                                    this.end(cx);
                                } else {
                                    this.show(ix + 1, cx);
                                }
                            })),
                    ),
            );
        let layer = div()
            .id("tour")
            .track_focus(&self.focus)
            .occlude()
            .absolute()
            .inset_0()
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => this.end(cx),
                    "right" => this.show(ix + 1, cx),
                    "left" => this.show(ix.saturating_sub(1), cx),
                    _ => {}
                }
            }))
            .child(mask(target));
        match target {
            Some(target) => {
                let (position, anchor) = card_position(target, window.viewport_size(), ui_px(12.));
                layer.child(
                    anchored()
                        .position(position)
                        .anchor(anchor)
                        .snap_to_window_with_margin(ui_px(8.))
                        .child(card),
                )
            }
            None => layer.flex().items_center().justify_center().child(card),
        }
        .into_any_element()
    }
}

impl Render for TourView {
    /// Every frame of the main window starts here, tour or not: the target
    /// markers record into it ([`begin_frame`]).
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let target = begin_frame(self.step.map(|ix| TourStep::ALL[ix]), cx);
        match self.step {
            Some(ix) => self.render_step(ix, target, window, cx),
            None => div().absolute().into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{px, size};

    #[test]
    fn f19_tour_has_the_legacy_steps_except_bulk_sell() {
        assert_eq!(TourStep::ALL.len(), 11);
        assert_eq!(TourStep::ALL[0], TourStep::Welcome);
        assert_eq!(TourStep::ALL[10], TourStep::SupportPanel);
        let second_paragraphs: Vec<_> = TourStep::ALL
            .into_iter()
            .filter(|step| step.body().1.is_some())
            .collect();
        assert_eq!(second_paragraphs, [TourStep::Profile, TourStep::Snapshot]);
    }

    #[test]
    fn tour_card_sits_beside_its_target_toward_the_middle() {
        let viewport = size(px(1200.), px(800.));
        let gap = px(12.);
        let at = |x: f32, y: f32| Bounds::new(point(px(x), px(y)), size(px(40.), px(30.)));
        // A navigation item at the left edge: to its right.
        assert_eq!(
            card_position(at(10., 100.), viewport, gap),
            (point(px(62.), px(100.)), Anchor::TopLeft)
        );
        // The support panel at the top right: below, right-aligned.
        assert_eq!(
            card_position(at(1100., 5.), viewport, gap),
            (point(px(1140.), px(47.)), Anchor::TopRight)
        );
        // A widget in the lower left: above, left-aligned.
        assert_eq!(
            card_position(at(400., 600.), viewport, gap),
            (point(px(400.), px(588.)), Anchor::BottomLeft)
        );
    }

    mod view {
        use std::time::Duration;

        use gpui::{TestAppContext, VisualTestContext};
        use ipc::slices::{LegacyImportOffer, LoginState};

        use super::super::*;
        use crate::test_support::{TestCore, app_state, test_core};

        /// A tour over a window whose state starts signed out.
        fn tour(
            cx: &mut TestAppContext,
        ) -> (
            TestCore,
            Entity<AppState>,
            Entity<TourView>,
            &mut VisualTestContext,
        ) {
            cx.executor().allow_parking();
            cx.update(gpui_kit::init);
            let test = test_core();
            let state = app_state(cx, &test.core);
            let shown = state.clone();
            let (tour, cx) = cx.add_window_view(|window, cx| TourView::new(shown, window, cx));
            (test, state, tour, cx)
        }

        fn set(
            cx: &mut VisualTestContext,
            state: &Entity<AppState>,
            change: impl FnOnce(&mut ipc::Slices),
        ) {
            state.update(cx, |state, cx| {
                change(&mut state.ui.slices);
                cx.notify();
            });
            cx.run_until_parked();
        }

        fn sign_in(slices: &mut ipc::Slices) {
            slices.session.login = LoginState::SignedIn;
        }

        fn step(cx: &mut VisualTestContext, tour: &Entity<TourView>) -> Option<usize> {
            tour.read_with(cx, |tour, _| tour.step)
        }

        #[gpui::test]
        fn f19_the_tour_starts_once_a_session_after_sign_in_and_stops_at_sign_out(
            cx: &mut TestAppContext,
        ) {
            let (_test, state, tour, cx) = tour(cx);
            assert_eq!(step(cx, &tour), None, "signed out");

            set(cx, &state, sign_in);
            assert_eq!(step(cx, &tour), Some(0));
            set(cx, &state, |s| s.session.login = LoginState::SignedOut);
            assert_eq!(step(cx, &tour), None, "signing out stops it");

            set(cx, &state, sign_in);
            assert_eq!(
                step(cx, &tour),
                Some(0),
                "it never ended, so it starts again"
            );
            tour.update(cx, |tour, cx| tour.end(cx));
            set(cx, &state, |s| s.session.login = LoginState::SignedOut);
            set(cx, &state, sign_in);
            assert_eq!(step(cx, &tour), None, "it ran this session");
        }

        #[gpui::test]
        fn f19_f21_the_tour_waits_for_the_legacy_offer_and_skips_a_completed_tour(
            cx: &mut TestAppContext,
        ) {
            let (_test, state, tour, cx) = tour(cx);
            set(cx, &state, |s| {
                sign_in(s);
                s.legacy_import.offer = Some(LegacyImportOffer {
                    accounts: Vec::new(),
                });
            });
            assert_eq!(step(cx, &tour), None, "the offer comes first");
            set(cx, &state, |s| s.legacy_import.offer = None);
            assert_eq!(step(cx, &tour), Some(0));

            let (_test, state, tour, cx) = self::tour(cx);
            set(cx, &state, |s| {
                sign_in(s);
                s.settings.tour_completed = true;
            });
            assert_eq!(step(cx, &tour), None, "completed before");
        }

        #[gpui::test]
        fn f19_arrows_step_and_escape_ends_and_only_the_first_end_opens_whats_new(
            cx: &mut TestAppContext,
        ) {
            let (_test, state, tour, cx) = tour(cx);
            let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let heard = events.clone();
            let _listen = cx.update(|_, cx| {
                cx.subscribe(&tour, move |_, event: &TourEvent, _| {
                    heard.borrow_mut().push(*event)
                })
            });
            set(cx, &state, sign_in);
            cx.simulate_keystrokes("right right left");
            assert_eq!(step(cx, &tour), Some(1));
            cx.simulate_keystrokes("left left");
            assert_eq!(step(cx, &tour), Some(0), "nothing before the first step");

            cx.simulate_keystrokes("escape");
            assert_eq!(step(cx, &tour), None);
            let until_heard = |cx: &mut VisualTestContext| {
                for _ in 0..500 {
                    cx.run_until_parked();
                    if !events.borrow().is_empty() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            };
            until_heard(cx);
            assert_eq!(*events.borrow(), [TourEvent::FirstEnded]);

            // The retaken tour ends without What's New.
            tour.update_in(cx, |tour, window, cx| tour.start(window, cx));
            cx.simulate_keystrokes("escape");
            for _ in 0..50 {
                cx.run_until_parked();
                std::thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(*events.borrow(), [TourEvent::FirstEnded]);
        }
    }
}
