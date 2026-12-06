//! The Net worth view's charts (F10): the net worth history, an area per
//! series, and the per-tab chart, a line per tab with its legend; both on a
//! time axis in local time with a nearest-point tooltip and drag zoom (D24).
//! The series come whole in the `charts` slice, in chaos, and show in the
//! currency the switch (F9) shows; zoom, tooltip and legend are UI state
//! only.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use chrono::{DateTime, Local, TimeZone as _};
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Bounds, ContentMask, Context, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, PathBuilder, Pixels, Render,
    ShapedLine, SharedString, Size, StatefulInteractiveElement as _, Styled as _, TextAlign,
    TextRun, Window, canvas, div, fill, linear_color_stop, linear_gradient, point, px, rgb, rgba,
    size,
};
use ipc::currency::NumberFormat;
use ipc::slices::{Series, TimeSpan};

use crate::theme::{self, ui_px};

/// Legacy `highchartsColors` after the primary colour: Material 300 shades.
const PALETTE: [u32; 8] = [
    0xff8a65, 0xffb74d, 0xdce775, 0x4db6ac, 0xffd54f, 0x9575cd, 0xf06292, 0x64b5f6,
];
const GRID: u32 = 0x4e4e4e;
const AXIS: u32 = 0xffffff80;
const TOOLTIP_BG: u32 = 0x202020f2;
/// Highcharts' selection marker.
const SELECTION: u32 = 0x335cad40;
const LEGEND_HOVER: u32 = 0x808080;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// What resets the zoom: the time span and the Group player selection, not
/// a new Snapshot (F10).
pub type ZoomKey = (TimeSpan, Vec<String>);

/// The colour of the series at `index`: the primary colour, then the
/// legacy palette.
fn series_color(index: usize) -> Hsla {
    match index % (PALETTE.len() + 1) {
        0 => theme::primary_main(),
        n => rgb(PALETTE[n - 1]).into(),
    }
}

/// One chart and its UI state.
pub struct TimeChart {
    id: &'static str,
    /// An area per series (net worth), else a line per series with a legend.
    area: bool,
    /// The plot's height at 100 % UI scale.
    height: f32,
    empty_text: SharedString,
    reset_label: SharedString,
    /// The series as the `charts` slice holds them, in chaos.
    chaos: Vec<Series>,
    /// Chaos per unit of the shown currency, and its short name.
    rate: f64,
    unit: SharedString,
    /// `chaos` in the shown currency.
    series: Rc<Vec<Series>>,
    zoom_key: Option<ZoomKey>,
    /// Legend toggles, by series name; not remembered.
    hidden: HashSet<String>,
    zoom: Option<Range>,
    /// Drag start and current x, in the plot's pixels.
    drag: Option<(f64, f64)>,
    pointer: Option<(f64, f64)>,
    /// Where the plot was last painted, for the mouse handlers.
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl TimeChart {
    /// The net worth history: an area per series, no legend.
    pub fn net_worth(empty_text: String, reset_label: String) -> Self {
        Self::new("net-worth-chart", true, 200.0, empty_text, reset_label)
    }

    /// The per-tab chart: a line per tab with a legend.
    pub fn tabs(empty_text: String, reset_label: String) -> Self {
        Self::new("tab-chart", false, 210.0, empty_text, reset_label)
    }

    fn new(
        id: &'static str,
        area: bool,
        height: f32,
        empty_text: String,
        reset_label: String,
    ) -> Self {
        Self {
            id,
            area,
            height,
            empty_text: empty_text.into(),
            reset_label: reset_label.into(),
            chaos: Vec::new(),
            rate: 1.0,
            unit: SharedString::default(),
            series: Rc::default(),
            zoom_key: None,
            hidden: HashSet::new(),
            zoom: None,
            drag: None,
            pointer: None,
            bounds: Rc::default(),
        }
    }

    /// The series in chaos, as last given.
    pub fn series(&self) -> &[Series] {
        &self.chaos
    }

    /// Shows `series` (in chaos) when given, divided by `rate`, chaos per
    /// `unit`; a new `zoom_key` resets the zoom.
    pub fn set_data(
        &mut self,
        series: Option<Vec<Series>>,
        zoom_key: ZoomKey,
        rate: f64,
        unit: SharedString,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        if self.zoom_key.as_ref() != Some(&zoom_key) {
            self.zoom_key = Some(zoom_key);
            self.zoom = None;
            changed = true;
        }
        if self.unit != unit {
            self.unit = unit;
            changed = true;
        }
        let rescale = self.rate != rate;
        if let Some(series) = series {
            self.chaos = series;
            changed = true;
        }
        if changed || rescale {
            self.rate = rate;
            self.series = Rc::new(
                self.chaos
                    .iter()
                    .map(|s| Series {
                        name: s.name.clone(),
                        points: s
                            .points
                            .iter()
                            .map(|p| ipc::slices::Point {
                                at: p.at,
                                value: p.value / rate,
                            })
                            .collect(),
                    })
                    .collect(),
            );
            cx.notify();
        }
    }

    fn shown(&self) -> Vec<bool> {
        self.series
            .iter()
            .map(|s| !self.hidden.contains(&s.name))
            .collect()
    }

    /// The plot frame and `position` in the plot's pixels.
    fn local(&self, position: gpui_kit::Point<Pixels>) -> Option<(Frame, (f64, f64))> {
        let bounds = self.bounds.get()?;
        Some((
            frame(bounds.size),
            (
                pixels(position.x - bounds.origin.x),
                pixels(position.y - bounds.origin.y),
            ),
        ))
    }

    fn start_drag(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if let Some((frame, (x, y))) = self.local(event.position)
            && frame.contains(x, y)
        {
            self.drag = Some((x, x));
            cx.notify();
        }
    }

    fn move_pointer(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let at = self.local(event.position).map(|(_, at)| at);
        if let (Some((x, _)), Some((start, _))) = (at, self.drag) {
            self.drag = Some((start, x));
        }
        self.pointer = at;
        cx.notify();
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        let Some((from, to)) = self.drag.take() else {
            return;
        };
        cx.notify();
        let Some(bounds) = self.bounds.get() else {
            return;
        };
        let shown = self.shown();
        if let Some((scale, full)) = layout(&self.series, &shown, self.zoom, frame(bounds.size))
            && let Some(range) = zoom_range(&scale, from, to, min_zoom(&self.series, &shown), full)
        {
            self.zoom = Some(range);
        }
    }

    fn leave(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        self.pointer = None;
        cx.notify();
    }

    fn render_legend(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let foreground = cx.theme().foreground;
        h_flex()
            .w_full()
            .mt_2()
            .flex_wrap()
            .justify_center()
            .gap_x_3()
            .gap_y_1()
            .children(self.series.iter().enumerate().map(|(index, series)| {
                let name = series.name.clone();
                h_flex()
                    .id(("chart-legend", index))
                    .gap_1()
                    .items_center()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(foreground)
                    .hover(|s| s.text_color(rgb(LEGEND_HOVER)))
                    .when(self.hidden.contains(&name), |entry| entry.opacity(0.4))
                    .child(
                        div()
                            .size(ui_px(10.))
                            .rounded_full()
                            .bg(series_color(index)),
                    )
                    .child(series.name.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.hidden.remove(&name) {
                            this.hidden.insert(name.clone());
                        }
                        cx.notify();
                    }))
            }))
    }
}

impl Render for TimeChart {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let height = ui_px(self.height);
        if self.series.iter().all(|s| s.points.is_empty()) {
            return div()
                .h(height)
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(theme::text_secondary())
                .child(self.empty_text.clone())
                .into_any_element();
        }
        let data = PaintData {
            series: Rc::clone(&self.series),
            shown: self.shown(),
            zoom: self.zoom,
            drag: self.drag,
            pointer: self.pointer,
            area: self.area,
            label: cx.theme().foreground,
            unit: self.unit.clone(),
        };
        let bounds = Rc::clone(&self.bounds);
        let plot = div()
            .id(self.id)
            .relative()
            .w_full()
            .h(height)
            .cursor_crosshair()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| this.start_drag(event, cx)),
            )
            .on_mouse_move(
                cx.listener(|this, event: &MouseMoveEvent, _, cx| this.move_pointer(event, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.end_drag(cx)),
            )
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered {
                    this.leave(cx);
                }
            }))
            .child(
                canvas(
                    move |plot, _, _| bounds.set(Some(plot)),
                    move |plot, (), window, cx| paint(plot, &data, window, cx),
                )
                .size_full(),
            )
            .when(self.zoom.is_some(), |plot| {
                plot.child(
                    div().absolute().top(ui_px(6.)).left(ui_px(64.)).child(
                        Button::new("reset-zoom")
                            .cursor_pointer()
                            .outline()
                            .xsmall()
                            .label(self.reset_label.clone())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zoom = None;
                                cx.notify();
                            })),
                    ),
                )
            });
        v_flex()
            .w_full()
            .child(plot)
            .when(!self.area, |chart| chart.child(self.render_legend(cx)))
            .into_any_element()
    }
}

/// What a frame of the plot paints.
struct PaintData {
    series: Rc<Vec<Series>>,
    shown: Vec<bool>,
    zoom: Option<Range>,
    drag: Option<(f64, f64)>,
    pointer: Option<(f64, f64)>,
    area: bool,
    label: Hsla,
    unit: SharedString,
}

fn ui_scale() -> f64 {
    f64::from(theme::ui_scale_pct()) / 100.0
}

fn pixels(p: Pixels) -> f64 {
    f64::from(f32::from(p))
}

/// The plot area inside a chart of `size`: room for the value labels on the
/// left and the time labels below.
fn frame(size: Size<Pixels>) -> Frame {
    let s = ui_scale();
    Frame {
        left: 56.0 * s,
        top: 10.0 * s,
        width: (pixels(size.width) - 68.0 * s).max(1.0),
        height: (pixels(size.height) - 34.0 * s).max(1.0),
    }
}

/// The scale of the shown series in `frame`, zoomed to `zoom`, and their
/// full range. `None` without shown points.
fn layout(
    series: &[Series],
    shown: &[bool],
    zoom: Option<Range>,
    frame: Frame,
) -> Option<(Scale, Range)> {
    let full = full_range(series, shown)?;
    let range = zoom.unwrap_or(full);
    let (lo, hi) = value_extent(series, shown, range)?;
    Some((
        Scale {
            range,
            axis: value_axis(lo, hi),
            frame,
        },
        full,
    ))
}

enum Anchor {
    Left,
    Center,
    Right,
}

fn shape(text: String, color: Hsla, font_size: Pixels, window: &mut Window) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: window.text_style().font(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text.into(), font_size, &[run], None)
}

/// Paints `line` with its top at `origin.y`, anchored at `origin.x`.
fn paint_line(
    line: &ShapedLine,
    origin: gpui_kit::Point<Pixels>,
    anchor: Anchor,
    line_height: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    let x = match anchor {
        Anchor::Left => origin.x,
        Anchor::Center => origin.x - line.width() / 2.0,
        Anchor::Right => origin.x - line.width(),
    };
    let _ = line.paint(
        point(x, origin.y),
        line_height,
        TextAlign::Left,
        None,
        window,
        cx,
    );
}

/// A filled circle of radius `r` around (`x`, `y`).
fn dot(at: gpui_kit::Point<Pixels>, r: f32, color: Hsla) -> gpui_kit::PaintQuad {
    fill(
        Bounds::new(
            point(at.x - px(r), at.y - px(r)),
            size(px(2.0 * r), px(2.0 * r)),
        ),
        color,
    )
    .corner_radii(px(r))
}

fn paint(bounds: Bounds<Pixels>, data: &PaintData, window: &mut Window, cx: &mut App) {
    let frame = frame(bounds.size);
    let Some((scale, _)) = layout(&data.series, &data.shown, data.zoom, frame) else {
        return;
    };
    let s = ui_scale();
    let font_size = px((11.0 * s) as f32);
    let line_height = font_size * 1.3;
    let at = |x: f64, y: f64| {
        point(
            bounds.origin.x + px(x as f32),
            bounds.origin.y + px(y as f32),
        )
    };
    let hline =
        |x: f64, y: f64, width: f64| Bounds::new(at(x, y.round()), size(px(width as f32), px(1.0)));

    for value in value_ticks(scale.axis) {
        let y = scale.y(value);
        window.paint_quad(fill(hline(frame.left, y, frame.width), rgb(GRID)));
        let label = shape(
            value_label(value, scale.axis),
            data.label,
            font_size,
            window,
        );
        let origin = at(frame.left - 6.0 * s, y) - point(px(0.0), line_height / 2.0);
        paint_line(&label, origin, Anchor::Right, line_height, window, cx);
    }
    window.paint_quad(fill(
        hline(frame.left, frame.bottom(), frame.width),
        rgba(AXIS),
    ));
    let (interval, ticks) = time_ticks(
        scale.range,
        (frame.width / (90.0 * s)) as usize,
        local_offset(scale.range.start),
    );
    for tick in ticks {
        let x = scale.x(tick).round();
        window.paint_quad(fill(
            Bounds::new(at(x, frame.bottom()), size(px(1.0), px((5.0 * s) as f32))),
            rgba(AXIS),
        ));
        let label = shape(time_label(tick, interval), data.label, font_size, window);
        let origin = at(x, frame.bottom() + 8.0 * s);
        paint_line(&label, origin, Anchor::Center, line_height, window, cx);
    }

    let clip = Bounds::new(
        at(frame.left, frame.top - 4.0 * s),
        size(px(frame.width as f32), px((frame.height + 4.0 * s) as f32)),
    );
    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
        let bottom = at(0.0, frame.bottom()).y;
        for (index, series) in data.series.iter().enumerate() {
            if !data.shown[index] {
                continue;
            }
            let color = series_color(index);
            let points: Vec<_> = series
                .points
                .iter()
                .map(|p| at(scale.x(p.at), scale.y(p.value)))
                .collect();
            if let [first, .., last] = points[..] {
                if data.area {
                    let mut area = PathBuilder::fill();
                    area.move_to(first);
                    for &p in &points[1..] {
                        area.line_to(p);
                    }
                    area.line_to(point(last.x, bottom));
                    area.line_to(point(first.x, bottom));
                    area.close();
                    if let Ok(path) = area.build() {
                        // Primary at 25 % down to primary-darker at 0 %
                        // (legacy `SnapshotHistoryChart`).
                        window.paint_path(
                            path,
                            linear_gradient(
                                180.0,
                                linear_color_stop(color.opacity(0.25), 0.0),
                                linear_color_stop(theme::primary_dark().opacity(0.0), 1.0),
                            ),
                        );
                    }
                }
                let mut line = PathBuilder::stroke(px(if data.area { 2.0 } else { 1.0 }));
                line.move_to(first);
                for &p in &points[1..] {
                    line.line_to(p);
                }
                if let Ok(path) = line.build() {
                    window.paint_path(path, color);
                }
            }
            // Markers only where points are far enough apart to see, so a
            // lone Snapshot still shows.
            let in_view = series
                .points
                .iter()
                .filter(|p| scale.range.contains(p.at))
                .count();
            if in_view as f64 * 4.0 <= frame.width {
                for &p in &points {
                    window.paint_quad(dot(p, 2.0, color));
                }
            }
        }
    });

    if let Some((from, to)) = data.drag {
        let a = from.min(to).clamp(frame.left, frame.right());
        let b = from.max(to).clamp(frame.left, frame.right());
        window.paint_quad(fill(
            Bounds::new(
                at(a, frame.top),
                size(px((b - a) as f32), px(frame.height as f32)),
            ),
            rgba(SELECTION),
        ));
        return;
    }
    let Some((x, y)) = data.pointer else {
        return;
    };
    let Some((si, pi)) = nearest_point(&data.series, &data.shown, &scale, x, y) else {
        return;
    };
    let series = &data.series[si];
    let hovered = series.points[pi];
    let color = series_color(si);
    let (hx, hy) = (scale.x(hovered.at), scale.y(hovered.value));
    window.paint_quad(
        dot(at(hx, hy), 4.0, color)
            .border_widths(px(1.0))
            .border_color(rgb(0xffffff)),
    );
    let when = shape(local_date_time(hovered.at), data.label, font_size, window);
    let what = shape(
        tooltip_text(&series.name, hovered.value, &data.unit),
        data.label,
        font_size,
        window,
    );
    let box_width = pixels(when.width()).max(pixels(what.width())) + 16.0 * s;
    let box_height = 38.0 * s;
    let left = if hx + 12.0 * s + box_width > frame.right() {
        hx - 12.0 * s - box_width
    } else {
        hx + 12.0 * s
    };
    let top = (hy - box_height - 8.0 * s).max(frame.top);
    window.paint_quad(
        fill(
            Bounds::new(
                at(left, top),
                size(px(box_width as f32), px(box_height as f32)),
            ),
            rgba(TOOLTIP_BG),
        )
        .corner_radii(px(3.0))
        .border_widths(px(1.0))
        .border_color(color),
    );
    paint_line(
        &when,
        at(left + 8.0 * s, top + 4.0 * s),
        Anchor::Left,
        line_height,
        window,
        cx,
    );
    paint_line(
        &what,
        at(left + 8.0 * s, top + 19.0 * s),
        Anchor::Left,
        line_height,
        window,
        cx,
    );
}

/// The tooltip's value line: the series name and the value in the shown
/// currency with exactly 2 decimals (D24).
fn tooltip_text(name: &str, value: f64, unit: &str) -> String {
    format!("{name}: {} {unit}", NumberFormat::ENGLISH.format(value, 2))
}

fn local(at: i64) -> Option<DateTime<Local>> {
    Local.timestamp_millis_opt(at).earliest()
}

/// Local time minus UTC at `at`, in ms.
fn local_offset(at: i64) -> i64 {
    local(at).map_or(0, |time| i64::from(time.offset().local_minus_utc()) * 1000)
}

/// The tooltip's local date and time.
fn local_date_time(at: i64) -> String {
    local(at).map_or_else(String::new, |time| {
        time.format("%b %-d, %Y, %H:%M").to_string()
    })
}

/// A time-axis label in local time: the time of day below a day's ticks,
/// else the day, else the month.
fn time_label(at: i64, interval: i64) -> String {
    let format = if interval < DAY {
        "%H:%M"
    } else if interval < 90 * DAY {
        "%b %-d"
    } else {
        "%b %y"
    };
    local(at).map_or_else(String::new, |time| time.format(format).to_string())
}

// ---------------------------------------------------------------- geometry

/// A range on the time axis, Unix ms, `start < end`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Range {
    start: i64,
    end: i64,
}

impl Range {
    fn contains(self, at: i64) -> bool {
        (self.start..=self.end).contains(&at)
    }

    fn len(self) -> i64 {
        self.end - self.start
    }
}

/// The plot area inside a chart, in its pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

impl Frame {
    fn right(self) -> f64 {
        self.left + self.width
    }

    fn bottom(self) -> f64 {
        self.top + self.height
    }

    fn contains(self, x: f64, y: f64) -> bool {
        (self.left..=self.right()).contains(&x) && (self.top..=self.bottom()).contains(&y)
    }
}

/// The value axis: `lo` to `hi` in steps of `step`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ValueAxis {
    lo: f64,
    hi: f64,
    step: f64,
}

/// Maps times and values into the plot.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Scale {
    range: Range,
    axis: ValueAxis,
    frame: Frame,
}

impl Scale {
    fn x(&self, at: i64) -> f64 {
        self.frame.left
            + (at - self.range.start) as f64 / self.range.len() as f64 * self.frame.width
    }

    fn y(&self, value: f64) -> f64 {
        self.frame.bottom()
            - (value - self.axis.lo) / (self.axis.hi - self.axis.lo) * self.frame.height
    }

    /// The time at plot `x`.
    fn at(&self, x: f64) -> i64 {
        self.range.start
            + ((x - self.frame.left) / self.frame.width * self.range.len() as f64).round() as i64
    }
}

/// The shown series' points, with their series index.
fn shown_points<'a>(
    series: &'a [Series],
    shown: &'a [bool],
) -> impl Iterator<Item = (usize, usize, &'a ipc::slices::Point)> {
    series
        .iter()
        .enumerate()
        .filter(|(i, _)| shown.get(*i).copied().unwrap_or(false))
        .flat_map(|(i, s)| s.points.iter().enumerate().map(move |(j, p)| (i, j, p)))
}

/// The time range of the shown series; a lone time sits in the middle of
/// two hours. `None` without points.
fn full_range(series: &[Series], shown: &[bool]) -> Option<Range> {
    let (start, end) = shown_points(series, shown).fold(None, |range, (_, _, p)| match range {
        None => Some((p.at, p.at)),
        Some((start, end)) => Some((p.at.min(start), p.at.max(end))),
    })?;
    Some(if start == end {
        Range {
            start: start - HOUR,
            end: end + HOUR,
        }
    } else {
        Range { start, end }
    })
}

/// The lowest and highest shown value within `range`, else of all shown
/// points (a zoom between two Snapshots). `None` without points.
fn value_extent(series: &[Series], shown: &[bool], range: Range) -> Option<(f64, f64)> {
    let extent = |within: bool| {
        shown_points(series, shown)
            .filter(|(_, _, p)| !within || range.contains(p.at))
            .fold(None, |extent, (_, _, p)| match extent {
                None => Some((p.value, p.value)),
                Some((lo, hi)) => Some((p.value.min(lo), p.value.max(hi))),
            })
    };
    extent(true).or_else(|| extent(false))
}

/// A value axis around `lo..=hi` with about 5 round steps of 1, 2, 2.5 or 5
/// times a power of ten.
fn value_axis(lo: f64, hi: f64) -> ValueAxis {
    let (lo, hi) = if hi > lo {
        (lo, hi)
    } else {
        let pad = (lo.abs() * 0.1).max(1.0);
        (lo - pad, hi + pad)
    };
    let raw = (hi - lo) / 5.0;
    let magnitude = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0]
        .into_iter()
        .map(|f| f * magnitude)
        .find(|&s| s >= raw)
        .unwrap_or(10.0 * magnitude);
    ValueAxis {
        lo: (lo / step).floor() * step,
        hi: (hi / step).ceil() * step,
        step,
    }
}

fn value_ticks(axis: ValueAxis) -> Vec<f64> {
    let count = ((axis.hi - axis.lo) / axis.step).round() as usize;
    (0..=count)
        .map(|i| axis.lo + i as f64 * axis.step)
        .collect()
}

/// A value-axis label: thousands as `k`, millions as `M` (Highcharts'
/// numeric symbols) once the axis reaches them, with the decimals the step
/// needs.
fn value_label(value: f64, axis: ValueAxis) -> String {
    let top = axis.lo.abs().max(axis.hi.abs());
    let (divisor, symbol) = if top >= 1e6 {
        (1e6, "M")
    } else if top >= 1e3 {
        (1e3, "k")
    } else {
        (1.0, "")
    };
    let unit = axis.step / divisor;
    let decimals = (0..3)
        .find(|&d| {
            let scaled = unit * 10f64.powi(d);
            (scaled - scaled.round()).abs() < 1e-9
        })
        .unwrap_or(3) as usize;
    let mut text = format!("{:.*}", decimals, value / divisor);
    if text.contains('.') {
        text = text.trim_end_matches('0').trim_end_matches('.').to_owned();
    }
    if text == "-0" {
        text = "0".to_owned();
    }
    format!("{text}{symbol}")
}

/// Time-axis intervals, shortest first.
const TICK_INTERVALS: [i64; 15] = [
    MINUTE,
    5 * MINUTE,
    15 * MINUTE,
    30 * MINUTE,
    HOUR,
    3 * HOUR,
    6 * HOUR,
    12 * HOUR,
    DAY,
    2 * DAY,
    7 * DAY,
    14 * DAY,
    30 * DAY,
    91 * DAY,
    365 * DAY,
];

/// The time-axis ticks over `range`: the shortest interval that gives at
/// most `max` ticks, at its multiples in local time (`offset`: local minus
/// UTC, ms). Returns the interval and the ticks.
fn time_ticks(range: Range, max: usize, offset: i64) -> (i64, Vec<i64>) {
    let max = max.max(2) as i64;
    let interval = TICK_INTERVALS
        .into_iter()
        .find(|&i| range.len() / i < max)
        .unwrap_or(TICK_INTERVALS[TICK_INTERVALS.len() - 1]);
    let first = (range.start + offset).div_euclid(interval) * interval - offset;
    let first = if first < range.start {
        first + interval
    } else {
        first
    };
    let ticks = std::iter::successors(Some(first), |t| Some(t + interval))
        .take_while(|&t| t <= range.end)
        .collect();
    (interval, ticks)
}

/// The shortest zoom: 5 times the closest distance between two points of a
/// shown series (Highcharts' `minRange`).
fn min_zoom(series: &[Series], shown: &[bool]) -> i64 {
    series
        .iter()
        .zip(shown)
        .filter(|(_, shown)| **shown)
        .flat_map(|(s, _)| s.points.windows(2).map(|w| w[1].at - w[0].at))
        .filter(|&gap| gap > 0)
        .min()
        .map_or(0, |gap| 5 * gap)
}

/// A drag shorter than this (px) is a click, not a zoom.
const MIN_DRAG: f64 = 10.0;

/// The zoom a drag from `from` to `to` (plot x, either direction) selects:
/// the time range under it, clamped to the plot. A narrower range than
/// `min` widens to `min` around its centre, shifted to stay inside `full`.
/// `None` for a drag shorter than [`MIN_DRAG`].
fn zoom_range(scale: &Scale, from: f64, to: f64, min: i64, full: Range) -> Option<Range> {
    if (to - from).abs() < MIN_DRAG {
        return None;
    }
    let frame = scale.frame;
    let a = from.min(to).clamp(frame.left, frame.right());
    let b = from.max(to).clamp(frame.left, frame.right());
    let (mut start, mut end) = (scale.at(a), scale.at(b));
    let min = min.min(full.len());
    if end - start < min {
        start += (end - start) / 2 - min / 2;
        end = start + min;
        if start < full.start {
            (start, end) = (full.start, full.start + min);
        } else if end > full.end {
            (start, end) = (full.end - min, full.end);
        }
    }
    (end > start).then_some(Range { start, end })
}

/// The point the tooltip shows for the pointer at plot (`x`, `y`): among
/// the shown series' points inside the zoom, the horizontally nearest, then
/// the nearest overall (Highcharts' `findNearestPointBy: 'x'`). Returns the
/// series and point index.
fn nearest_point(
    series: &[Series],
    shown: &[bool],
    scale: &Scale,
    x: f64,
    y: f64,
) -> Option<(usize, usize)> {
    if !scale.frame.contains(x, y) {
        return None;
    }
    shown_points(series, shown)
        .filter(|(_, _, p)| scale.range.contains(p.at))
        .map(|(i, j, p)| {
            let dx = (scale.x(p.at) - x).abs();
            let dy = scale.y(p.value) - y;
            ((dx, dx * dx + dy * dy), (i, j))
        })
        .min_by(|(a, _), (b, _)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(_, found)| found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ipc::slices::Point;

    const T: i64 = 1_800_000_000_000;

    fn series(name: &str, points: &[(i64, f64)]) -> Series {
        Series {
            name: name.to_owned(),
            points: points
                .iter()
                .map(|&(at, value)| Point { at, value })
                .collect(),
        }
    }

    /// A 100 px wide plot from x 0 over `T..T + 100 h`, values 0..=100.
    fn scale() -> Scale {
        Scale {
            range: Range {
                start: T,
                end: T + 100 * HOUR,
            },
            axis: ValueAxis {
                lo: 0.0,
                hi: 100.0,
                step: 20.0,
            },
            frame: Frame {
                left: 0.0,
                top: 0.0,
                width: 100.0,
                height: 100.0,
            },
        }
    }

    #[test]
    fn f10_zoom_range_is_the_dragged_time_range_inside_the_plot() {
        let scale = scale();
        let full = scale.range;
        let range = |start, end| Some(Range { start, end });
        assert_eq!(
            zoom_range(&scale, 20.0, 60.0, 0, full),
            range(T + 20 * HOUR, T + 60 * HOUR)
        );
        assert_eq!(
            zoom_range(&scale, 60.0, 20.0, 0, full),
            range(T + 20 * HOUR, T + 60 * HOUR),
            "either direction"
        );
        assert_eq!(
            zoom_range(&scale, 80.0, 140.0, 0, full),
            range(T + 80 * HOUR, T + 100 * HOUR),
            "clamped to the plot"
        );
        assert_eq!(zoom_range(&scale, 20.0, 29.0, 0, full), None, "a click");
    }

    #[test]
    fn f10_zoom_range_is_at_least_five_point_distances_and_stays_inside() {
        let scale = scale();
        let full = scale.range;
        let points = series("a", &[(T, 1.0), (T + 4 * HOUR, 2.0), (T + 10 * HOUR, 3.0)]);
        let min = min_zoom(std::slice::from_ref(&points), &[true]);
        assert_eq!(min, 20 * HOUR, "5 × the 4 h gap");
        assert_eq!(
            zoom_range(&scale, 40.0, 50.0, min, full),
            Some(Range {
                start: T + 35 * HOUR,
                end: T + 55 * HOUR
            }),
            "widened around the centre"
        );
        assert_eq!(
            zoom_range(&scale, 0.0, 10.0, min, full),
            Some(Range {
                start: T,
                end: T + 20 * HOUR
            }),
            "shifted inside the full range"
        );
        assert_eq!(
            zoom_range(&scale, 90.0, 100.0, min, full),
            Some(Range {
                start: T + 80 * HOUR,
                end: T + 100 * HOUR
            })
        );
        assert_eq!(
            zoom_range(&scale, 0.0, 50.0, 1000 * HOUR, full),
            Some(full),
            "never wider than the full range"
        );
    }

    #[test]
    fn f10_nearest_point_is_the_horizontally_nearest_then_the_closest() {
        let scale = scale();
        let all = [
            series("low", &[(T + 10 * HOUR, 10.0), (T + 50 * HOUR, 20.0)]),
            series("high", &[(T + 10 * HOUR, 90.0), (T + 52 * HOUR, 80.0)]),
            series("hidden", &[(T + 30 * HOUR, 50.0)]),
        ];
        let shown = [true, true, false];
        let nearest = |x, y| nearest_point(&all, &shown, &scale, x, y);
        // y 100 is value 0, y 0 is value 100.
        assert_eq!(
            nearest(48.0, 10.0),
            Some((0, 1)),
            "nearest in x wins over y"
        );
        assert_eq!(
            nearest(10.0, 85.0),
            Some((0, 0)),
            "same x: the closer value"
        );
        assert_eq!(nearest(10.0, 15.0), Some((1, 0)));
        assert_eq!(nearest(25.0, 70.0), Some((0, 0)), "hidden series skipped");
        assert_eq!(nearest(150.0, 50.0), None, "outside the plot");

        let zoomed = Scale {
            range: Range {
                start: T + 40 * HOUR,
                end: T + 100 * HOUR,
            },
            ..scale
        };
        assert_eq!(
            nearest_point(&all, &shown, &zoomed, 0.0, 85.0),
            Some((0, 1)),
            "only points inside the zoom"
        );
    }

    #[test]
    fn f10_ranges_axes_and_ticks() {
        let a = series("a", &[(T, 5.0)]);
        assert_eq!(
            full_range(std::slice::from_ref(&a), &[true]),
            Some(Range {
                start: T - HOUR,
                end: T + HOUR
            }),
            "a lone Snapshot in the middle"
        );
        assert_eq!(full_range(std::slice::from_ref(&a), &[false]), None);
        assert_eq!(
            value_axis(1012.0, 1480.0),
            ValueAxis {
                lo: 1000.0,
                hi: 1500.0,
                step: 100.0
            }
        );
        let axis = value_axis(0.0, 2400.0);
        assert_eq!(axis.step, 500.0);
        assert_eq!(
            value_ticks(axis),
            [0.0, 500.0, 1000.0, 1500.0, 2000.0, 2500.0]
        );
        assert_eq!(value_label(2500.0, axis), "2.5k");
        assert_eq!(value_label(2000.0, axis), "2k");
        assert_eq!(value_label(0.75, value_axis(0.0, 1.2)), "0.75");
        let (interval, ticks) = time_ticks(
            Range {
                start: T + 5 * MINUTE,
                end: T + 5 * DAY,
            },
            6,
            2 * HOUR,
        );
        assert_eq!(interval, DAY);
        assert_eq!(ticks.len(), 5);
        assert_eq!((ticks[0] + 2 * HOUR) % DAY, 0, "local midnight");
    }

    #[test]
    fn d24_chart_tooltips_show_exactly_2_decimals_and_the_currency() {
        assert_eq!(tooltip_text("Main", 12.5, "c"), "Main: 12.50 c");
        assert_eq!(tooltip_text("Main", 0.125, "div"), "Main: 0.13 div");
        assert_eq!(tooltip_text("Main", -0.0001, "c"), "Main: 0.00 c");
        assert_eq!(tooltip_text("$", 1234.567, "ex"), "$: 1,234.57 ex");
    }
}
