//! Where the shell's parts go at a window width (F15), at 100 % UI scale.

use std::time::Instant;

/// The navigation drawer's width, open and closed, and the Group drawer's.
const NAV_WIDTH_OPEN: f32 = 240.0;
const NAV_WIDTH_CLOSED: f32 = 57.0;
pub(super) const GROUP_DRAWER_WIDTH: f32 = 460.0;
/// The narrowest toolbar that fits every control with **Take snapshot**'s
/// label. Narrower, the button shows its icon only, and the Group drawer
/// covers the page instead of pushing it aside.
const TOOLBAR_FULL_WIDTH: f32 = 700.0;
/// The narrowest windows whose toolbar shows the Divine and the Mirror rate.
const DIVINE_RATE_WIDTH: f32 = 920.0;
const MIRROR_RATE_WIDTH: f32 = 1060.0;

/// Where the shell's parts go in a window of a given width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ShellLayout {
    pub(super) nav_width: f32,
    /// Whether the Group drawer pushes the page aside; else it covers the
    /// page below the toolbar, which keeps every control.
    pub(super) group_pushes: bool,
    pub(super) toolbar_width: f32,
    /// Whether **Take snapshot** shows its label.
    pub(super) snapshot_label: bool,
    pub(super) divine_rate: bool,
    pub(super) mirror_rate: bool,
}

impl ShellLayout {
    /// The layout of a window `viewport_width` wide whose Group drawer is
    /// `group_width` open.
    pub(super) fn new(viewport_width: f32, nav_open: bool, group_width: f32) -> Self {
        let nav_width = if nav_open {
            NAV_WIDTH_OPEN
        } else {
            NAV_WIDTH_CLOSED
        };
        let group_pushes = viewport_width - nav_width - GROUP_DRAWER_WIDTH >= TOOLBAR_FULL_WIDTH;
        let toolbar_width =
            viewport_width - nav_width - if group_pushes { group_width } else { 0.0 };
        Self {
            nav_width,
            group_pushes,
            toolbar_width,
            snapshot_label: toolbar_width >= TOOLBAR_FULL_WIDTH,
            divine_rate: viewport_width >= DIVINE_RATE_WIDTH,
            mirror_rate: viewport_width >= MIRROR_RATE_WIDTH,
        }
    }
}

/// The Group drawer sliding open or closed.
#[derive(Debug, Default)]
pub(super) struct DrawerMotion {
    open: bool,
    /// 0 closed, 1 open.
    progress: f32,
    last_frame: Option<Instant>,
}

impl DrawerMotion {
    pub(super) const fn is_open(&self) -> bool {
        self.open
    }

    pub(super) const fn toggle(&mut self) {
        self.open = !self.open;
    }

    /// Moves the drawer one frame, drawn at `now`, toward open or closed;
    /// returns whether it still moves.
    pub(super) fn advance(&mut self, now: Instant) -> bool {
        let target = if self.open { 1.0 } else { 0.0 };
        let diff = target - self.progress;
        if diff.abs() < 0.005 {
            self.progress = target;
            self.last_frame = None;
            return false;
        }
        let dt = self
            .last_frame
            .map_or(1.0 / 60.0, |prev| (now - prev).as_secs_f32());
        self.progress += diff * (1.0 - (-16.0 * dt.clamp(0.001, 0.05)).exp());
        self.last_frame = Some(now);
        true
    }

    /// The drawer's width now.
    pub(super) fn width(&self) -> f32 {
        GROUP_DRAWER_WIDTH * self.progress
    }

    /// Whether any of the drawer shows.
    pub(super) fn is_shown(&self) -> bool {
        self.progress > 0.005
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn f15_the_minimum_window_keeps_every_toolbar_control_and_the_group_drawer_covers_the_page() {
        let closed_nav = ShellLayout::new(840.0, false, 0.0);
        assert!(closed_nav.snapshot_label);
        assert!(!closed_nav.group_pushes);
        assert!(!closed_nav.divine_rate && !closed_nav.mirror_rate);

        let open_nav = ShellLayout::new(840.0, true, 0.0);
        assert!(!open_nav.snapshot_label, "the open navigation leaves 600");
        let covered = ShellLayout::new(840.0, false, GROUP_DRAWER_WIDTH);
        assert_eq!(covered.toolbar_width, closed_nav.toolbar_width);
    }

    #[test]
    fn f15_a_wide_window_pushes_the_page_aside_for_the_group_drawer_and_shows_the_rates() {
        let edge = 57.0 + GROUP_DRAWER_WIDTH + 700.0;
        assert!(!ShellLayout::new(edge - 1.0, false, 0.0).group_pushes);
        let pushed = ShellLayout::new(edge, false, GROUP_DRAWER_WIDTH);
        assert!(pushed.group_pushes);
        assert_eq!(pushed.toolbar_width, 700.0);
        assert!(pushed.snapshot_label);

        let half_open = ShellLayout::new(edge, false, GROUP_DRAWER_WIDTH / 2.0);
        assert_eq!(half_open.toolbar_width, 700.0 + GROUP_DRAWER_WIDTH / 2.0);

        let rates = |width| {
            let layout = ShellLayout::new(width, false, 0.0);
            (layout.divine_rate, layout.mirror_rate)
        };
        assert_eq!(rates(919.0), (false, false));
        assert_eq!(rates(920.0), (true, false));
        assert_eq!(rates(1060.0), (true, true));
    }

    #[test]
    fn the_group_drawer_slides_fully_open_and_fully_closed() {
        let mut drawer = DrawerMotion::default();
        let mut now = Instant::now();
        let mut settle = |drawer: &mut DrawerMotion| {
            for _ in 0..120 {
                now += Duration::from_millis(16);
                if !drawer.advance(now) {
                    return;
                }
            }
            panic!("the drawer never settled");
        };
        drawer.toggle();
        settle(&mut drawer);
        assert!(drawer.is_open() && drawer.is_shown());
        assert_eq!(drawer.width(), GROUP_DRAWER_WIDTH);
        drawer.toggle();
        settle(&mut drawer);
        assert!(!drawer.is_shown());
        assert_eq!(drawer.width(), 0.0);
    }
}
