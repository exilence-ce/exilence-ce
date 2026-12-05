//! The guided tour (F19): legacy's steps except bulk sell, each a card that
//! points at part of the main window while the rest of it is dimmed.

use std::collections::HashMap;

use gpui_kit::{
    Anchor, App, BorderStyle, Bounds, Global, IntoElement, Pixels, Point, Size, Styled as _,
    canvas, fill, outline, point,
};
use ipc::MessageKey;

use crate::theme::{self, ui_px};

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
}
