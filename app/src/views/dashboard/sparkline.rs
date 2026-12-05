//! Sparklines with their tooltips, and the chaos / divine price tooltip.

use std::sync::Arc;

use gpui_kit::component::{StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, InteractiveElement as _, IntoElement,
    ObjectFit, ParentElement as _, PathBuilder, Pixels, Point, Render,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, anchored, canvas,
    deferred, div, img, point, px, rgb, rgba,
};
use ipc::slices::{PriceTrend, TrendPoint};
use ipc::{Locale, Message, MessageKey};

use crate::theme::{self, ui_px};

fn normalize_sparkline(points: &[f64], bounds: Bounds<Pixels>) -> Vec<Point<Pixels>> {
    if points.len() < 2 {
        return Vec::new();
    }
    let min = points.iter().copied().fold(f64::INFINITY, f64::min);
    let max = points.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let span = max - min;
    let pad = 2.0_f32;
    let left = f32::from(bounds.origin.x);
    let top = f32::from(bounds.origin.y) + pad;
    let width = f32::from(bounds.size.width).max(1.0);
    let height = (f32::from(bounds.size.height) - pad * 2.0).max(1.0);
    let count = (points.len() - 1) as f32;

    points
        .iter()
        .enumerate()
        .map(|(i, &val)| {
            let x = left + (i as f32 / count) * width;
            let norm = if span.abs() < f64::EPSILON {
                0.5
            } else {
                ((val - min) / span) as f32
            };
            let y = top + (1.0 - norm) * height;
            point(px(x), px(y))
        })
        .collect()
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

pub(crate) fn sparkline_with_tooltip(
    id: impl Into<gpui_kit::ElementId>,
    spark_key: u64,
    points: Vec<f64>,
    width: f32,
    height: f32,
    data: Option<SparklineTooltipData>,
) -> AnyElement {
    let accent = data
        .as_ref()
        .map_or_else(theme::primary_light, |d| d.accent);
    let tip = data.filter(|_| points.len() >= 2);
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
            points,
            width,
            height,
            accent,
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
    points: Vec<f64>,
    width: f32,
    height: f32,
    accent: gpui_kit::Hsla,
    interactive: bool,
) -> AnyElement {
    if points.len() < 2 {
        return div().w(ui_px(width)).h(ui_px(height)).into_any_element();
    }
    canvas(
        move |bounds, window, _| {
            let hitbox = window.insert_hitbox(bounds, gpui_kit::HitboxBehavior::Normal);
            (normalize_sparkline(&points, bounds), hitbox)
        },
        move |bounds, (pts, hitbox), window, _| {
            if pts.len() < 2 {
                return;
            }
            let bottom = bounds.origin.y + bounds.size.height;
            let mut fill = PathBuilder::fill();
            fill.move_to(point(pts[0].x, bottom));
            for &pt in &pts {
                fill.line_to(pt);
            }
            if let Some(last) = pts.last() {
                fill.line_to(point(last.x, bottom));
            }
            if let Ok(path) = fill.build() {
                window.paint_path(path, accent.opacity(0.18));
            }

            let mut stroke = PathBuilder::stroke(px(1.75));
            stroke.move_to(pts[0]);
            for &pt in &pts[1..] {
                stroke.line_to(pt);
            }
            if let Ok(path) = stroke.build() {
                window.paint_path(path, accent);
            }

            if interactive && hitbox.is_hovered(window) {
                let mouse = window.mouse_position();
                let w = f32::from(bounds.size.width).max(1.0);
                let t = ((f32::from(mouse.x) - f32::from(bounds.origin.x)) / w).clamp(0.0, 1.0);
                let hover_ix = ((t * (pts.len() - 1) as f32).round() as usize).min(pts.len() - 1);
                let anchor_x = f32::from(mouse.x) + 12.0;
                let anchor_y = f32::from(bottom) + 8.0;
                let next = HoveredSparkline {
                    key: spark_key,
                    ix: hover_ix,
                    anchor_x,
                    anchor_y,
                };
                let changed = HOVERED_SPARKLINE.with(|c| {
                    let prev = c.get();
                    let diff = prev.is_none_or(|p| {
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
                let pt = pts[hover_ix];

                let mut vline = PathBuilder::stroke(px(1.0));
                vline.move_to(point(pt.x, bounds.origin.y));
                vline.line_to(point(pt.x, bottom));
                if let Ok(path) = vline.build() {
                    window.paint_path(path, rgba(0xffffff66));
                }

                let r = 3.5_f32;
                let cx_p = f32::from(pt.x);
                let cy_p = f32::from(pt.y);
                let mut dot = PathBuilder::fill();
                for step in 0..16 {
                    let angle = (step as f32 / 16.0) * std::f32::consts::TAU;
                    let p = point(px(cx_p + r * angle.cos()), px(cy_p + r * angle.sin()));
                    if step == 0 {
                        dot.move_to(p);
                    } else {
                        dot.line_to(p);
                    }
                }
                if let Ok(path) = dot.build() {
                    window.paint_path(path, accent);
                }
            }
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

    #[test]
    fn sparkline_normalization_handles_flat_and_ascending_series() {
        let box_bounds =
            gpui_kit::bounds(point(px(0.0), px(0.0)), gpui_kit::size(px(100.0), px(20.0)));
        assert!(normalize_sparkline(&[10.0], box_bounds).is_empty());

        let flat = normalize_sparkline(&[5.0, 5.0, 5.0], box_bounds);
        assert_eq!(flat.len(), 3);
        assert_eq!(flat[0].y, flat[1].y);

        let asc = normalize_sparkline(&[0.0, 50.0, 100.0], box_bounds);
        assert_eq!(asc.len(), 3);
        assert!(asc[0].y > asc[1].y && asc[1].y > asc[2].y);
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
