//! Sparklines with their tooltips, and the chaos / divine price tooltip.

use std::sync::Arc;

use gpui_kit::component::{StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, PathBuilder, Pixels, Render, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, Window, anchored, canvas, deferred, div, img, linear_color_stop,
    linear_gradient, point, px, rgb, rgba,
};
use ipc::slices::{PriceTrend, TrendPoint};
use ipc::{Locale, Message, MessageKey};

use crate::theme::{self, ui_px};

/// One step of a sparkline path, in its box's pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Move(f64, f64),
    Line(f64, f64),
    /// A cubic Bézier: its two control points, then its end.
    Curve([(f64, f64); 3]),
}

/// Where a sparkline's days sit and the smoothed runs between them.
#[derive(Debug, PartialEq)]
struct SparklineGeometry {
    /// Each day's point; `None` for a day without data.
    points: Vec<Option<(f64, f64)>>,
    /// One smoothed path per run of two or more days with data.
    runs: Vec<Vec<Step>>,
    /// The y the areas reach to: the zero line, or the box's edge when zero
    /// lies outside the values.
    zero: f64,
}

/// d3's `curveBasis` (Victory's `basis`, legacy's sparklines) through
/// `points`: a B-spline from the first point to the last; two points run
/// straight.
fn basis(points: &[(f64, f64)]) -> Vec<Step> {
    let bezier = |a: (f64, f64), b: (f64, f64), c: (f64, f64)| {
        Step::Curve([
            ((2.0 * a.0 + b.0) / 3.0, (2.0 * a.1 + b.1) / 3.0),
            ((a.0 + 2.0 * b.0) / 3.0, (a.1 + 2.0 * b.1) / 3.0),
            ((a.0 + 4.0 * b.0 + c.0) / 6.0, (a.1 + 4.0 * b.1 + c.1) / 6.0),
        ])
    };
    match *points {
        [] => Vec::new(),
        [only] => vec![Step::Move(only.0, only.1)],
        [first, last] => vec![Step::Move(first.0, first.1), Step::Line(last.0, last.1)],
        [first, second, ..] => {
            let mut steps = Vec::with_capacity(points.len() + 3);
            steps.push(Step::Move(first.0, first.1));
            steps.push(Step::Line(
                (5.0 * first.0 + second.0) / 6.0,
                (5.0 * first.1 + second.1) / 6.0,
            ));
            steps.extend(points.windows(3).map(|w| bezier(w[0], w[1], w[2])));
            let (before, last) = (points[points.len() - 2], points[points.len() - 1]);
            steps.push(bezier(before, last, last));
            steps.push(Step::Line(last.0, last.1));
            steps
        }
    }
}

/// A sparkline in a `width` × `height` box (legacy `SparklineChart`): x by
/// day, y scaled to the values' lowest and highest with 1 px to spare, all
/// zeros along the bottom; a day without data breaks the line. `None` when
/// no two days with data follow each other.
fn sparkline_geometry(
    values: &[Option<f64>],
    width: f64,
    height: f64,
) -> Option<SparklineGeometry> {
    let known = || values.iter().flatten().copied();
    let lo = known().fold(f64::INFINITY, f64::min);
    let hi = known().fold(f64::NEG_INFINITY, f64::max);
    if values.len() < 2 || lo > hi {
        return None;
    }
    let (top, bottom) = (1.0, height - 1.0);
    let step = (width - 2.0) / (values.len() - 1) as f64;
    let y = |v: f64| {
        let share = if hi > lo {
            (v - lo) / (hi - lo)
        } else if v == 0.0 {
            // Victory's domain of only zeros: [0, ε].
            0.0
        } else {
            0.5
        };
        bottom - share * (bottom - top)
    };
    let zero = if hi < 0.0 {
        0.0
    } else if lo > 0.0 {
        height
    } else {
        y(0.0)
    };
    let points: Vec<Option<(f64, f64)>> = values
        .iter()
        .enumerate()
        .map(|(i, v)| v.map(|v| (1.0 + i as f64 * step, y(v))))
        .collect();
    let runs: Vec<Vec<Step>> = points
        .split(Option::is_none)
        .filter(|run| run.len() >= 2)
        .map(|run| basis(&run.iter().flatten().copied().collect::<Vec<_>>()))
        .collect();
    (!runs.is_empty()).then_some(SparklineGeometry { points, runs, zero })
}

/// The day under `x` with data nearest to it, and its index among the days
/// with data (the tooltip's index).
fn hovered_day(points: &[Option<(f64, f64)>], x: f64) -> Option<(usize, usize)> {
    let (day, _) = points
        .iter()
        .enumerate()
        .filter_map(|(day, p)| p.map(|(px, _)| (day, (px - x).abs())))
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    Some((day, points[..day].iter().flatten().count()))
}

pub(crate) const CHAOS_ORB_ICON: &str = "https://web.poecdn.com/gen/image/WzI1LDE0LHsiZiI6IjJESXRlbXMvQ3VycmVuY3kvQ3VycmVuY3lSZXJvbGxSYXJlIiwidyI6MSwiaCI6MSwic2NhbGUiOjF9XQ/d119a0d734/CurrencyRerollRare.png";
pub(crate) const DIVINE_ORB_ICON: &str = "https://web.poecdn.com/gen/image/WzI1LDE0LHsiZiI6IjJESXRlbXMvQ3VycmVuY3kvQ3VycmVuY3lNb2RWYWx1ZXMiLCJ3IjoxLCJoIjoxLCJzY2FsZSI6MX1d/e1a54ff97d/CurrencyModValues.png";

#[derive(Clone, Copy, Debug, PartialEq)]
struct HoveredSparkline {
    key: u64,
    ix: usize,
    anchor_x: f32,
    anchor_y: f32,
}

thread_local! {
    static HOVERED_SPARKLINE: std::cell::Cell<Option<HoveredSparkline>> = const { std::cell::Cell::new(None) };
}

#[derive(Clone)]
pub(crate) struct SparklineTooltipData {
    /// A trend's change in percent per day, or a series' values in chaos.
    pub points: Vec<f64>,
    pub is_percent_trend: bool,
    /// Each point's value in chaos.
    pub chaos: Vec<f64>,
    pub divine_rate: Option<f64>,
    pub divine_icon: Option<String>,
    pub accent: gpui_kit::Hsla,
    pub locale: Arc<Locale>,
}

pub(crate) fn trend_accent(change: f64) -> gpui_kit::Hsla {
    if change > 0.0 {
        rgb(0x6cc99b).into()
    } else if change < 0.0 {
        rgb(0xe57373).into()
    } else {
        theme::primary_light()
    }
}

/// The tooltip data of `trend`'s sparkline; `None` with fewer than two days
/// of data or no price today.
pub(crate) fn trend_sparkline_data(
    trend: &PriceTrend,
    divine_rate: Option<f64>,
    divine_icon: Option<String>,
    locale: &Arc<Locale>,
) -> Option<SparklineTooltipData> {
    let days: Vec<TrendPoint> = trend.points.iter().flatten().copied().collect();
    if days.len() < 2 || days.last().is_none_or(|today| today.chaos <= 0.0) {
        return None;
    }
    Some(SparklineTooltipData {
        points: days.iter().map(|d| d.percent).collect(),
        is_percent_trend: true,
        chaos: days.iter().map(|d| d.chaos).collect(),
        divine_rate,
        divine_icon,
        accent: trend_accent(trend.change),
        locale: Arc::clone(locale),
    })
}

pub(super) fn series_sparkline_data(
    values: &[f64],
    divine_rate: Option<f64>,
    divine_icon: Option<String>,
    locale: &Arc<Locale>,
) -> Option<SparklineTooltipData> {
    if values.len() < 2 {
        return None;
    }
    Some(SparklineTooltipData {
        points: values.to_vec(),
        is_percent_trend: false,
        chaos: values.to_vec(),
        divine_rate,
        divine_icon,
        accent: theme::primary_light(),
        locale: Arc::clone(locale),
    })
}

pub(crate) fn format_price_parts(chaos: f64, divine_rate: Option<f64>) -> (Option<String>, String) {
    let chaos_str = if chaos >= 100.0 {
        format!("{chaos:.0}")
    } else {
        format!("{chaos:.2}")
    };
    let div_str = divine_rate.filter(|&rate| rate > 0.0).map(|rate| {
        let divs = chaos / rate;
        if divs >= 10.0 {
            format!("{divs:.0}")
        } else {
            format!("{divs:.2}")
        }
    });
    (div_str, chaos_str)
}

pub(crate) fn sparkline_point_info(
    data: &SparklineTooltipData,
    ix: usize,
) -> (String, String, f64, String) {
    let locale = &data.locale;
    let len = data.points.len();
    if len == 0 {
        return (String::new(), String::new(), 0.0, String::new());
    }
    let ix = ix.min(len - 1);
    if data.is_percent_trend {
        let days_ago = (len - 1) - ix;
        let time_label = if days_ago == 0 {
            locale.key(MessageKey::ChartSparklineToday)
        } else {
            locale.text(
                &Message::new(MessageKey::ChartSparklineDaysAgo)
                    .arg("days", u64::try_from(days_ago).unwrap_or(u64::MAX)),
            )
        };
        let pct = data.points[ix];
        let pct_label = format!("{pct:+.1}%");
        let chaos = data.chaos[ix];
        let min_pct = data.points.iter().copied().fold(f64::INFINITY, f64::min);
        let max_pct = data
            .points
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        let range_label = locale.text(
            &Message::new(MessageKey::ChartSparklineRange)
                .arg("low", format!("{min_pct:+.1}%"))
                .arg("high", format!("{max_pct:+.1}%")),
        );
        (time_label, pct_label, chaos, range_label)
    } else {
        let snaps_ago = (len - 1) - ix;
        let time_label = if snaps_ago == 0 {
            locale.key(MessageKey::ChartSparklineLatest)
        } else {
            locale.text(
                &Message::new(MessageKey::ChartSparklineSnapshotsAgo)
                    .arg("count", u64::try_from(snaps_ago).unwrap_or(u64::MAX)),
            )
        };
        let first = data.points[0];
        let val = data.points[ix];
        let pct = if first > 0.0 {
            ((val - first) / first) * 100.0
        } else {
            0.0
        };
        let pct_label = format!("{pct:+.1}%");
        let min_c = data.points.iter().copied().fold(f64::INFINITY, f64::min);
        let max_c = data
            .points
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        let chaos = locale.key(MessageKey::CurrencyChaos);
        let range_label = locale.text(
            &Message::new(MessageKey::ChartSparklineRange)
                .arg("low", format!("{min_c:.0} {chaos}"))
                .arg("high", format!("{max_c:.0} {chaos}")),
        );
        (time_label, pct_label, val, range_label)
    }
}

fn render_price_with_icons(
    chaos: f64,
    divine_rate: Option<f64>,
    divine_icon: Option<&str>,
) -> gpui_kit::Div {
    let (div_str, chaos_str) = format_price_parts(chaos, divine_rate);
    let div_icon = divine_icon
        .filter(|s| !s.is_empty())
        .unwrap_or(DIVINE_ORB_ICON)
        .to_owned();
    h_flex()
        .gap_1()
        .items_center()
        .text_xs()
        .font_medium()
        .text_color(rgb_white())
        .when_some(div_str, |row, d| {
            row.child(
                img(div_icon)
                    .size(ui_px(14.))
                    .object_fit(ObjectFit::Contain),
            )
            .child(d)
            .child(div().text_color(theme::text_secondary()).child("·"))
        })
        .child(
            img(CHAOS_ORB_ICON)
                .size(ui_px(14.))
                .object_fit(ObjectFit::Contain),
        )
        .child(chaos_str)
}

fn render_sparkline_card(data: &SparklineTooltipData, ix: usize) -> gpui_kit::Div {
    let (time_label, pct_label, hovered_chaos, range_label) = sparkline_point_info(data, ix);
    v_flex()
        .gap_1()
        .px_2p5()
        .py_1p5()
        .rounded_md()
        .bg(theme::popover_bg())
        .border_1()
        .border_color(theme::widget_divider())
        .shadow_md()
        .text_xs()
        .child(
            h_flex()
                .justify_between()
                .gap_4()
                .items_center()
                .child(
                    h_flex()
                        .gap_1p5()
                        .items_center()
                        .child(div().size(ui_px(8.)).rounded_full().bg(data.accent))
                        .child(
                            div()
                                .font_semibold()
                                .text_color(theme::currency_gold())
                                .child(time_label),
                        ),
                )
                .child(
                    div()
                        .font_semibold()
                        .text_color(rgb_white())
                        .child(pct_label),
                ),
        )
        .child(render_price_with_icons(
            hovered_chaos,
            data.divine_rate,
            data.divine_icon.as_deref(),
        ))
        .child(div().text_color(theme::text_secondary()).child(range_label))
}

struct CurrencyTooltip {
    label: Option<String>,
    chaos: f64,
    divine_rate: Option<f64>,
    divine_icon: Option<String>,
}

impl Render for CurrencyTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_0p5()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(theme::popover_bg())
            .border_1()
            .border_color(theme::widget_divider())
            .shadow_md()
            .text_xs()
            .when_some(self.label.clone(), |col, lbl| {
                col.child(div().font_semibold().text_color(rgb_white()).child(lbl))
            })
            .child(render_price_with_icons(
                self.chaos,
                self.divine_rate,
                self.divine_icon.as_deref(),
            ))
    }
}

pub(crate) fn currency_tooltip(
    label: Option<String>,
    chaos: f64,
    divine_rate: Option<f64>,
    divine_icon: Option<String>,
) -> impl Fn(&mut Window, &mut App) -> gpui_kit::AnyView + 'static {
    move |_, cx| {
        cx.new(|_| CurrencyTooltip {
            label: label.clone(),
            chaos,
            divine_rate,
            divine_icon: divine_icon.clone(),
        })
        .into()
    }
}

/// A sparkline of `values`, one per day or Snapshot, `None` for a day
/// without data; hovering it shows `data` for the day under the pointer.
pub(crate) fn sparkline_with_tooltip(
    id: impl Into<gpui_kit::ElementId>,
    spark_key: u64,
    values: Vec<Option<f64>>,
    width: f32,
    height: f32,
    data: Option<SparklineTooltipData>,
) -> AnyElement {
    let tip = data.filter(|_| values.iter().flatten().nth(1).is_some());
    let interactive = tip.is_some();
    let active_hover = HOVERED_SPARKLINE
        .with(|c| c.get())
        .filter(|h| h.key == spark_key);
    div()
        .id(id)
        .w(ui_px(width))
        .h(ui_px(height))
        .child(sparkline_canvas(
            spark_key,
            values,
            width,
            height,
            interactive,
        ))
        .when(interactive, |el| {
            el.on_mouse_move(|_, window, _| window.refresh()).on_hover(
                move |&hovered, window, _| {
                    if !hovered {
                        let cleared = HOVERED_SPARKLINE.with(|c| {
                            if c.get().is_some_and(|h| h.key == spark_key) {
                                c.set(None);
                                true
                            } else {
                                false
                            }
                        });
                        if cleared {
                            window.refresh();
                        }
                    }
                },
            )
        })
        .when_some(tip.zip(active_hover), |el, (d, h)| {
            el.child(
                deferred(
                    anchored()
                        .position(point(px(h.anchor_x), px(h.anchor_y)))
                        .snap_to_window_with_margin(px(8.))
                        .child(render_sparkline_card(&d, h.ix)),
                )
                .with_priority(1),
            )
        })
        .into_any_element()
}

fn sparkline_canvas(
    spark_key: u64,
    values: Vec<Option<f64>>,
    width: f32,
    height: f32,
    interactive: bool,
) -> AnyElement {
    canvas(
        move |bounds, window, _| {
            let hitbox = window.insert_hitbox(bounds, gpui_kit::HitboxBehavior::Normal);
            let geometry = sparkline_geometry(
                &values,
                f64::from(f32::from(bounds.size.width)),
                f64::from(f32::from(bounds.size.height)),
            );
            (geometry, hitbox)
        },
        move |bounds, (geometry, hitbox), window, _| {
            let Some(geometry) = geometry else {
                return;
            };
            // Legacy `primaryLighter`, whatever the trend.
            let color = theme::primary_lighter();
            let at = |(x, y): (f64, f64)| {
                point(
                    bounds.origin.x + px(x as f32),
                    bounds.origin.y + px(y as f32),
                )
            };
            let trace = |path: &mut PathBuilder, steps: &[Step]| {
                for &step in steps {
                    match step {
                        Step::Move(x, y) => path.move_to(at((x, y))),
                        Step::Line(x, y) => path.line_to(at((x, y))),
                        Step::Curve([a, b, to]) => path.cubic_bezier_to(at(to), at(a), at(b)),
                    }
                }
            };
            for run in &geometry.runs {
                // Each run's area reaches to the zero line, so it fills under
                // a rise and over a fall.
                let (Some(Step::Move(first, _)), Some(Step::Line(last, _))) =
                    (run.first(), run.last())
                else {
                    continue;
                };
                let mut area = PathBuilder::fill();
                trace(&mut area, run);
                area.line_to(at((*last, geometry.zero)));
                area.line_to(at((*first, geometry.zero)));
                area.close();
                if let Ok(path) = area.build() {
                    window.paint_path(
                        path,
                        linear_gradient(
                            180.0,
                            linear_color_stop(color.opacity(0.36), 0.0),
                            linear_color_stop(color.opacity(0.0), 1.0),
                        ),
                    );
                }
                let mut line = PathBuilder::stroke(ui_px(2.0));
                trace(&mut line, run);
                if let Ok(path) = line.build() {
                    window.paint_path(path, color);
                }
            }

            if !interactive || !hitbox.is_hovered(window) {
                return;
            }
            let mouse = window.mouse_position();
            let x = f64::from(f32::from(mouse.x - bounds.origin.x));
            let Some((day, ix)) = hovered_day(&geometry.points, x) else {
                return;
            };
            let bottom = bounds.origin.y + bounds.size.height;
            let next = HoveredSparkline {
                key: spark_key,
                ix,
                anchor_x: f32::from(mouse.x) + 12.0,
                anchor_y: f32::from(bottom) + 8.0,
            };
            let changed = HOVERED_SPARKLINE.with(|c| {
                let diff = c.get().is_none_or(|p| {
                    p.key != next.key
                        || p.ix != next.ix
                        || (p.anchor_x - next.anchor_x).abs() > 1.0
                        || (p.anchor_y - next.anchor_y).abs() > 1.0
                });
                c.set(Some(next));
                diff
            });
            if changed {
                window.refresh();
            }
            let Some(hovered) = geometry.points[day].map(at) else {
                return;
            };
            window.paint_quad(gpui_kit::fill(
                gpui_kit::Bounds::new(
                    point(hovered.x, bounds.origin.y),
                    gpui_kit::size(px(1.0), bounds.size.height),
                ),
                rgba(0xffffff66),
            ));
            let r: Pixels = ui_px(3.5);
            window.paint_quad(
                gpui_kit::fill(
                    gpui_kit::Bounds::new(
                        point(hovered.x - r, hovered.y - r),
                        gpui_kit::size(r * 2.0, r * 2.0),
                    ),
                    color,
                )
                .corner_radii(r),
            );
        },
    )
    .w(ui_px(width))
    .h(ui_px(height))
    .into_any_element()
}

pub(super) fn rgb_white() -> gpui_kit::Hsla {
    gpui_kit::rgb(0xffffff).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The path a run's steps trace, as SVG, to compare with legacy's.
    fn svg(steps: &[Step]) -> String {
        steps
            .iter()
            .map(|step| match *step {
                Step::Move(x, y) => format!("M{x:.1},{y:.1}"),
                Step::Line(x, y) => format!("L{x:.1},{y:.1}"),
                Step::Curve([a, b, c]) => format!(
                    "C{:.1},{:.1} {:.1},{:.1} {:.1},{:.1}",
                    a.0, a.1, b.0, b.1, c.0, c.1
                ),
            })
            .collect()
    }

    #[test]
    fn d24_sparklines_are_smoothed_with_their_area_to_the_zero_line() {
        let lines = |values: &[Option<f64>]| {
            sparkline_geometry(values, 90.0, 25.0).map(|g| {
                (
                    g.runs.iter().map(|run| svg(run)).collect::<String>(),
                    g.zero,
                )
            })
        };
        assert_eq!(lines(&[Some(1.0)]), None);
        assert_eq!(lines(&[Some(1.0), None, Some(2.0)]), None);
        assert_eq!(
            lines(&[Some(0.0), Some(10.0), Some(0.0)]),
            Some((
                "M1.0,24.0L8.3,20.2C15.7,16.3 30.3,8.7 45.0,8.7C59.7,8.7 74.3,16.3 81.7,20.2L89.0,24.0"
                    .to_owned(),
                24.0
            ))
        );
        // A fall fills over the line, up to its start at 0.
        assert_eq!(
            lines(&[Some(0.0), Some(-10.0)]),
            Some(("M1.0,1.0L89.0,24.0".to_owned(), 1.0))
        );
        // Values above 0 fill down to the box's bottom.
        assert_eq!(
            lines(&[Some(5.0), Some(10.0)]).map(|(_, zero)| zero),
            Some(25.0)
        );
        // A day without data breaks the line; days keep their place.
        assert_eq!(
            lines(&[Some(0.0), None, Some(5.0), Some(10.0)]),
            Some(("M59.7,12.5L89.0,1.0".to_owned(), 24.0))
        );
        // Only zeros run along the bottom.
        assert_eq!(
            lines(&[Some(0.0), Some(0.0)]).map(|(line, _)| line),
            Some("M1.0,24.0L89.0,24.0".to_owned())
        );
    }

    #[test]
    fn d24_sparkline_tooltips_follow_the_nearest_day_with_data() {
        let points = [Some((1.0, 5.0)), None, Some((45.0, 5.0)), Some((89.0, 5.0))];
        assert_eq!(hovered_day(&points, 0.0), Some((0, 0)));
        assert_eq!(hovered_day(&points, 20.0), Some((0, 0)), "past the gap");
        assert_eq!(hovered_day(&points, 30.0), Some((2, 1)));
        assert_eq!(hovered_day(&points, 90.0), Some((3, 2)));
        assert_eq!(hovered_day(&[None, None], 10.0), None);
    }

    #[test]
    fn trend_sparkline_point_info_and_formatting_work() {
        let locale = Arc::new(Locale::english());
        let trend = |points: &[(f64, f64)]| PriceTrend {
            points: points
                .iter()
                .map(|&(percent, chaos)| Some(TrendPoint { percent, chaos }))
                .collect(),
            change: 50.0,
        };
        let data = trend_sparkline_data(
            &trend(&[(0.0, 100.0), (25.0, 125.0), (50.0, 150.0)]),
            Some(150.0),
            None,
            &locale,
        )
        .unwrap();
        let (time, pct, chaos, range) = sparkline_point_info(&data, 1);
        assert_eq!(time, "1d ago");
        assert_eq!(pct, "+25.0%");
        assert!((chaos - 125.0).abs() < 1e-6);
        assert_eq!(range, "Low +0.0% · High +50.0%");

        assert_eq!(
            format_price_parts(174_067.0, Some(175.3)),
            (Some("993".to_owned()), "174067".to_owned())
        );
        assert_eq!(format_price_parts(150.0, None), (None, "150".to_owned()));
        let unpriced = trend(&[(0.0, 0.0), (10.0, 0.0)]);
        assert!(trend_sparkline_data(&unpriced, None, None, &locale).is_none());
    }
}
