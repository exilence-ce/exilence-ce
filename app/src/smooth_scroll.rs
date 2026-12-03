//! Frame-rate-independent smooth mouse-wheel scrolling for `UniformListScrollHandle`-backed tables.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use gpui_kit::{
    AnyElement, DispatchPhase, HitboxBehavior, IntoElement, ParentElement as _, ScrollEvent,
    Styled as _, UniformListScrollHandle, Window, canvas, div, point, px,
};

const WHEEL_PIXELS_PER_LINE: f32 = 36.0;
const DAMPING_RATE: f32 = 14.0;

static SMOOTH_SCROLL_ENABLED: AtomicBool = AtomicBool::new(true);

/// Returns whether smooth mouse-wheel scrolling is enabled.
pub fn is_enabled() -> bool {
    SMOOTH_SCROLL_ENABLED.load(Ordering::Relaxed)
}

/// Enables or disables smooth mouse-wheel scrolling for tables.
pub fn set_enabled(enabled: bool) {
    SMOOTH_SCROLL_ENABLED.store(enabled, Ordering::Relaxed);
}

#[derive(Default)]
struct SmoothScrollState {
    target_y: f32,
    last_frame: Option<Instant>,
    animating: bool,
}

/// Per-table smooth scroll state shared across renders.
#[derive(Clone, Default)]
pub struct SmoothScroll {
    state: Rc<RefCell<SmoothScrollState>>,
}

/// Advances `current` toward `target` using exponential damping over `dt_secs`.
/// Returns `(next_offset, done)`.
pub fn step_offset(current: f32, target: f32, dt_secs: f32) -> (f32, bool) {
    let diff = target - current;
    if diff.abs() < 0.5 {
        return (target, true);
    }
    let alpha = 1.0 - (-DAMPING_RATE * dt_secs.clamp(0.001, 0.05)).exp();
    (current + diff * alpha, false)
}

fn schedule_frame(smooth: SmoothScroll, handle: UniformListScrollHandle, window: &mut Window) {
    window.on_next_frame(move |window, _cx| {
        if !is_enabled() {
            let mut st = smooth.state.borrow_mut();
            st.animating = false;
            st.last_frame = None;
            return;
        }
        let now = Instant::now();
        let (next_y, done) = {
            let mut st = smooth.state.borrow_mut();
            let dt = st
                .last_frame
                .map_or(1.0 / 60.0, |prev| (now - prev).as_secs_f32());
            st.last_frame = Some(now);
            let base = &handle.0.borrow().base_handle;
            let cur_y = f32::from(base.offset().y);
            let (next_y, done) = step_offset(cur_y, st.target_y, dt);
            if done {
                st.animating = false;
                st.last_frame = None;
            }
            (next_y, done)
        };

        {
            let base = &handle.0.borrow().base_handle;
            let cur = base.offset();
            base.set_offset(point(cur.x, px(next_y)));
        }
        window.refresh();

        if !done {
            schedule_frame(smooth, handle, window);
        }
    });
}

/// Transparent overlay that intercepts mouse-wheel line deltas over `handle`'s table
/// and animates `base_handle.set_offset` smoothly across frames.
pub fn smooth_scroll_layer(smooth: SmoothScroll, handle: UniformListScrollHandle) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .child(
            canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |_bounds, hitbox, window, _| {
                    let smooth = smooth.clone();
                    let handle = handle.clone();
                    window.on_mouse_event(
                        move |ev: &ScrollEvent, phase, window, cx| {
                            if !is_enabled()
                                || phase != DispatchPhase::Capture
                                || !hitbox.is_hovered(window)
                            {
                                return;
                            }
                            let delta = ev.delta.pixel_delta(px(WHEEL_PIXELS_PER_LINE));
                            let dy = f32::from(delta.y);
                            let dx = f32::from(delta.x);
                            if dy.abs() < dx.abs() || dy == 0.0 {
                                return;
                            }
                            cx.stop_propagation();

                            let should_start = {
                                let base = &handle.0.borrow().base_handle;
                                let min_y = -f32::from(base.max_offset().y).max(0.0);
                                let cur_y = f32::from(base.offset().y);
                                let mut st = smooth.state.borrow_mut();
                                if !st.animating {
                                    st.target_y = cur_y;
                                }
                                st.target_y = (st.target_y + dy).clamp(min_y, 0.0);
                                if st.animating {
                                    false
                                } else {
                                    st.animating = true;
                                    st.last_frame = Some(Instant::now());
                                    true
                                }
                            };
                            if should_start {
                                schedule_frame(smooth.clone(), handle.clone(), window);
                            }
                        },
                    );
                },
            )
            .size_full(),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_offset_converges_and_snaps_within_half_pixel() {
        let mut cur = 0.0_f32;
        let target = -180.0_f32;
        for _ in 0..120 {
            let (next, done) = step_offset(cur, target, 1.0 / 60.0);
            cur = next;
            if done {
                assert_eq!(cur, target);
                return;
            }
        }
        panic!("expected smooth scroll step_offset to converge within 2s, got {cur}");
    }

    #[test]
    fn smooth_scroll_toggle_defaults_enabled_and_updates() {
        assert!(is_enabled());
        set_enabled(false);
        assert!(!is_enabled());
        set_enabled(true);
        assert!(is_enabled());
    }
}
