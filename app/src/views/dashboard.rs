//! Unified Net Worth view: 3 summary widgets, 7:5 collapsible charts, and collapsible item table.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use chrono::{Local, TimeZone as _};
use exilence_core::{csv_export, links, net_worth};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::chart::LineChart;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::table::{Column, ColumnSort, DataTable, TableDelegate, TableState};
use gpui_kit::component::{
    Disableable as _, Icon, Sizable as _, Size, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, AppContext as _, Bounds, Context, Entity, InteractiveElement as _,
    IntoElement, MouseButton, ObjectFit, ParentElement as _, PathBuilder, Pixels, Point, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription,
    Window, anchored, canvas, deferred, div, img, point, px, relative, rgb, rgba,
};
use ipc::command::SettingsPatch;
use ipc::currency::{self, NumberFormat};
use ipc::links as allowed_links;
use ipc::slices::{Currency, ItemRow, ItemTab, Prices, TimeSpan};
use ipc::{Locale, Message, MessageKey};
use regex::{Regex, RegexBuilder};

use crate::smooth_scroll::{SmoothScroll, smooth_scroll_layer};
use crate::state::AppState;
use crate::theme::{self, ui_px};
use crate::views::charts::{format_chart_value, series_points};
use crate::views::tour::{self, TourStep};

const SNAPSHOT_CAP: u32 = 1000;

const TIME_SPANS: [(TimeSpan, MessageKey); 4] = [
    (TimeSpan::Day, MessageKey::ChartTimeSpanDay),
    (TimeSpan::Week, MessageKey::ChartTimeSpanWeek),
    (TimeSpan::Month, MessageKey::ChartTimeSpanMonth),
    (TimeSpan::All, MessageKey::ChartTimeSpanAll),
];

const RARITIES: [&str; 10] = [
    "normal",
    "magic",
    "rare",
    "unique",
    "gem",
    "currency",
    "divination",
    "quest",
    "unknown",
    "legacy",
];

/// Sortable columns of the item table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortCol {
    Name,
    Tabs,
    IlvlTier,
    Corrupted,
    Links,
    Quality,
    Level,
    Quantity,
    Trend,
    Price,
    Total,
}

/// Filter matching item name (substring or regex), tab names, or rarity keyword.
pub struct ItemFilter {
    text: String,
    rarity: Option<u32>,
    name: Option<Regex>,
}

impl ItemFilter {
    /// Builds a case-insensitive filter; invalid regex falls back to substring/all.
    pub fn new(text: &str) -> Self {
        let trimmed = text.trim().to_lowercase();
        Self {
            rarity: RARITIES
                .iter()
                .position(|r| *r == trimmed)
                .map(|i| i as u32),
            name: (!trimmed.is_empty())
                .then(|| {
                    RegexBuilder::new(&trimmed)
                        .case_insensitive(true)
                        .build()
                        .ok()
                })
                .flatten(),
            text: trimmed,
        }
    }

    /// Returns whether `row` matches this filter.
    pub fn matches(&self, row: &ItemRow, tabs: &[ItemTab]) -> bool {
        if self.text.is_empty() {
            return true;
        }
        let priced = row.price > 0.0;
        let name_lower = row.name.to_lowercase();
        let tab_lower = row.tab_names(tabs).to_lowercase();
        (priced && name_lower.contains(&self.text))
            || tab_lower.contains(&self.text)
            || (priced && self.rarity == Some(row.frame_type))
            || self.name.as_ref().is_some_and(|re| re.is_match(&row.name))
    }
}

/// Filters `rows` against `filter_text`.
pub fn filter_rows(rows: &[ItemRow], tabs: &[ItemTab], filter_text: &str) -> Vec<ItemRow> {
    let filter = ItemFilter::new(filter_text);
    rows.iter()
        .filter(|row| filter.matches(row, tabs))
        .cloned()
        .collect()
}

/// Sorts `rows` in-place by `col` and `descending`.
pub fn sort_rows(rows: &mut [ItemRow], tabs: &[ItemTab], col: SortCol, descending: bool) {
    rows.sort_by(|a, b| {
        let ord = match col {
            SortCol::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            SortCol::Tabs => a
                .tab_names(tabs)
                .to_lowercase()
                .cmp(&b.tab_names(tabs).to_lowercase()),
            SortCol::IlvlTier => a.tier.max(a.ilvl).cmp(&b.tier.max(b.ilvl)),
            SortCol::Corrupted => a.corrupted.cmp(&b.corrupted),
            SortCol::Links => a.links.cmp(&b.links),
            SortCol::Quality => a.quality.cmp(&b.quality),
            SortCol::Level => a.level.cmp(&b.level),
            SortCol::Quantity => a.quantity.cmp(&b.quantity),
            SortCol::Trend => a
                .trend
                .as_ref()
                .map_or(f64::NEG_INFINITY, |t| t.change)
                .total_cmp(&b.trend.as_ref().map_or(f64::NEG_INFINITY, |t| t.change)),
            SortCol::Price => a.price.total_cmp(&b.price),
            SortCol::Total => a.total.total_cmp(&b.total),
        };
        let ord = if descending { ord.reverse() } else { ord };
        if ord == Ordering::Equal {
            a.key.cmp(&b.key)
        } else {
            ord
        }
    });
}

/// Running cumulative chaos total for each sorted row.
pub fn cumulative_totals(rows: &[ItemRow]) -> Vec<f64> {
    rows.iter()
        .scan(0.0, |sum, row| {
            *sum += row.total;
            Some(*sum)
        })
        .collect()
}

const COL_LABELS: [MessageKey; 13] = [
    MessageKey::ItemTableIcon,
    MessageKey::ItemTableName,
    MessageKey::ItemTableTabs,
    MessageKey::ItemTableIlvlTier,
    MessageKey::ItemTableCorrupted,
    MessageKey::ItemTableLinks,
    MessageKey::ItemTableQuality,
    MessageKey::ItemTableLevel,
    MessageKey::ItemTableQuantity,
    MessageKey::ItemTableTrend,
    MessageKey::ItemTablePriceUnit,
    MessageKey::ItemTableTotalUnit,
    MessageKey::ItemTableCumulativeUnit,
];

/// Item table text resolved from the locale: column headers indexed by
/// column, and the cell words.
#[derive(Clone)]
struct TableTexts {
    headers: Vec<SharedString>,
    yes: SharedString,
    not_available: SharedString,
    /// For the trend sparklines' tooltips.
    locale: Arc<Locale>,
}

impl TableTexts {
    fn new(locale: &Arc<Locale>, curr: Currency) -> Self {
        let unit = locale.key(currency::short(curr));
        Self {
            headers: COL_LABELS
                .into_iter()
                .map(|key| {
                    locale
                        .text(&Message::new(key).arg("unit", unit.as_str()))
                        .into()
                })
                .collect(),
            yes: locale.key(MessageKey::ItemTableYes).into(),
            not_available: locale.key(MessageKey::ItemTableNotAvailable).into(),
            locale: Arc::clone(locale),
        }
    }
}

const DEFAULT_HIDDEN_COLS: [usize; 4] = [3, 4, 6, 7];

fn col_spec(idx: usize) -> (f32, f32) {
    match idx {
        0 => (80.0, 56.0),
        1 => (220.0, 140.0),
        2 => (140.0, 90.0),
        3 => (80.0, 64.0),
        4 => (88.0, 72.0),
        5 => (96.0, 72.0),
        6 => (70.0, 56.0),
        7 => (70.0, 56.0),
        8 => (110.0, 80.0),
        9 => (260.0, 180.0),
        10 => (135.0, 96.0),
        11 => (145.0, 104.0),
        12 => (145.0, 104.0),
        _ => (100.0, 64.0),
    }
}

fn compute_column_widths(visible_cols: &[usize], table_width: f32) -> Vec<(usize, f32)> {
    if visible_cols.is_empty() {
        return Vec::new();
    }
    let specs: Vec<(usize, f32, f32)> = visible_cols
        .iter()
        .map(|&idx| {
            let (base, min) = col_spec(idx);
            (idx, base, min)
        })
        .collect();
    let total_base: f32 = specs.iter().map(|(_, b, _)| *b).sum();
    let total_min: f32 = specs.iter().map(|(_, _, m)| *m).sum();
    let target = table_width.max(total_min);

    let mut widths: Vec<(usize, f32)> = if total_base <= 0.0 {
        specs.iter().map(|(idx, _, m)| (*idx, *m)).collect()
    } else if target >= total_base {
        let scale = target / total_base;
        specs
            .iter()
            .map(|(idx, b, m)| (*idx, (b * scale).round().max(*m)))
            .collect()
    } else {
        let shrink_room = (total_base - total_min).max(1.0);
        let ratio = ((target - total_min) / shrink_room).clamp(0.0, 1.0);
        specs
            .iter()
            .map(|(idx, b, m)| (*idx, (m + (b - m) * ratio).round().max(*m)))
            .collect()
    };

    let sum: f32 = widths.iter().map(|(_, w)| *w).sum();
    if let Some(last) = widths.last_mut() {
        let last_min = col_spec(last.0).1;
        last.1 = (last.1 + (target - sum)).max(last_min);
    }
    widths
}

/// Virtualized table delegate driving `gpui-kit`'s `DataTable`.
pub struct ItemTableDelegate {
    rows: Vec<ItemRow>,
    tabs: Vec<ItemTab>,
    cumulative: Vec<f64>,
    currency: Currency,
    texts: TableTexts,
    prices: Prices,
    sort_col: SortCol,
    sort_desc: bool,
    visible_cols: Vec<usize>,
    columns: Vec<Column>,
    table_width: f32,
}

impl ItemTableDelegate {
    fn new(texts: TableTexts) -> Self {
        let visible_cols = vec![0, 1, 2, 5, 8, 9, 10, 11, 12];
        let table_width = 1200.0;
        let columns = Self::build_columns(
            SortCol::Total,
            true,
            &visible_cols,
            &texts.headers,
            table_width,
        );
        Self {
            rows: Vec::new(),
            tabs: Vec::new(),
            cumulative: Vec::new(),
            currency: Currency::Chaos,
            texts,
            prices: Prices::default(),
            sort_col: SortCol::Total,
            sort_desc: true,
            visible_cols,
            columns,
            table_width,
        }
    }
}

impl ItemTableDelegate {
    fn build_columns(
        sort_col: SortCol,
        sort_desc: bool,
        visible_cols: &[usize],
        headers: &[SharedString],
        table_width: f32,
    ) -> Vec<Column> {
        let sort_for = |target: SortCol| {
            if sort_col == target {
                if sort_desc {
                    ColumnSort::Descending
                } else {
                    ColumnSort::Ascending
                }
            } else {
                ColumnSort::Default
            }
        };
        let label = |idx: usize| headers[idx].clone();
        compute_column_widths(visible_cols, table_width)
            .into_iter()
            .filter_map(|(idx, width)| match idx {
                0 => Some(Column::new("icon", label(0)).width(ui_px(width))),
                1 => Some(
                    Column::new("name", label(1))
                        .width(ui_px(width))
                        .sort(sort_for(SortCol::Name)),
                ),
                2 => Some(
                    Column::new("tabs", label(2))
                        .width(ui_px(width))
                        .sort(sort_for(SortCol::Tabs)),
                ),
                3 => Some(
                    Column::new("ilvl", label(3))
                        .width(ui_px(width))
                        .text_right()
                        .sort(sort_for(SortCol::IlvlTier)),
                ),
                4 => Some(
                    Column::new("corrupted", label(4))
                        .width(ui_px(width))
                        .sort(sort_for(SortCol::Corrupted)),
                ),
                5 => Some(
                    Column::new("links", label(5))
                        .width(ui_px(width))
                        .sort(sort_for(SortCol::Links)),
                ),
                6 => Some(
                    Column::new("quality", label(6))
                        .width(ui_px(width))
                        .text_right()
                        .sort(sort_for(SortCol::Quality)),
                ),
                7 => Some(
                    Column::new("level", label(7))
                        .width(ui_px(width))
                        .text_right()
                        .sort(sort_for(SortCol::Level)),
                ),
                8 => Some(
                    Column::new("qty", label(8))
                        .width(ui_px(width))
                        .text_right()
                        .sort(sort_for(SortCol::Quantity)),
                ),
                9 => Some(
                    Column::new("trend", label(9))
                        .width(ui_px(width))
                        .text_right()
                        .sort(sort_for(SortCol::Trend)),
                ),
                10 => Some(
                    Column::new("price", label(10))
                        .width(ui_px(width))
                        .text_right()
                        .sort(sort_for(SortCol::Price)),
                ),
                11 => Some(
                    Column::new("total", label(11))
                        .width(ui_px(width))
                        .text_right()
                        .sort(sort_for(SortCol::Total)),
                ),
                12 => Some(
                    Column::new("cumulative", label(12))
                        .width(ui_px(width))
                        .text_right(),
                ),
                _ => None,
            })
            .collect()
    }

    fn set_data(
        &mut self,
        rows: Vec<ItemRow>,
        tabs: Vec<ItemTab>,
        currency: Currency,
        texts: TableTexts,
        prices: Prices,
        visible_cols: Vec<usize>,
    ) {
        self.rows = rows;
        self.tabs = tabs;
        self.currency = currency;
        self.texts = texts;
        self.prices = prices;
        self.visible_cols = visible_cols;
        self.resort();
    }

    fn set_table_width(&mut self, width: f32) {
        self.table_width = width;
        self.columns = Self::build_columns(
            self.sort_col,
            self.sort_desc,
            &self.visible_cols,
            &self.texts.headers,
            self.table_width,
        );
    }

    fn resort(&mut self) {
        sort_rows(&mut self.rows, &self.tabs, self.sort_col, self.sort_desc);
        self.cumulative = cumulative_totals(&self.rows);
        self.columns = Self::build_columns(
            self.sort_col,
            self.sort_desc,
            &self.visible_cols,
            &self.texts.headers,
            self.table_width,
        );
    }

    fn row_keys(&self) -> Vec<String> {
        self.rows.iter().map(|r| r.key.clone()).collect()
    }

    fn subtotal_chaos(&self) -> f64 {
        self.rows.iter().map(|r| r.total).sum()
    }

    fn format_amount(&self, chaos: f64) -> String {
        if chaos == 0.0 {
            return String::new();
        }
        currency::format_value(chaos, self.currency, &self.prices, NumberFormat::ENGLISH)
    }
}

impl TableDelegate for ItemTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        self.columns.get(col_ix).cloned().unwrap_or_default()
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let actual = self.visible_cols.get(col_ix).copied().unwrap_or(col_ix);
        let (col, desc) = match sort {
            ColumnSort::Default => (SortCol::Total, true),
            ColumnSort::Ascending => (col_for_ix(actual).unwrap_or(SortCol::Total), false),
            ColumnSort::Descending => (col_for_ix(actual).unwrap_or(SortCol::Total), true),
        };
        self.sort_col = col;
        self.sort_desc = desc;
        self.resort();
        cx.notify();
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _cx: &App) -> Option<SharedString> {
        let row = self.rows.get(row_ix)?;
        let actual = self.visible_cols.get(col_ix).copied().unwrap_or(col_ix);
        let text = match actual {
            0 => String::new(),
            1 => row.name.clone(),
            2 => row.tab_names(&self.tabs),
            3 => {
                let v = row.tier.max(row.ilvl);
                if v > 0 { v.to_string() } else { String::new() }
            }
            4 => {
                if row.corrupted {
                    self.texts.yes.to_string()
                } else {
                    String::new()
                }
            }
            5 => {
                if row.links > 0 {
                    row.links.to_string()
                } else {
                    self.texts.not_available.to_string()
                }
            }
            6 => {
                if row.quality > 0 {
                    format!("{}%", row.quality)
                } else {
                    String::new()
                }
            }
            7 => {
                if row.level > 0 {
                    row.level.to_string()
                } else {
                    String::new()
                }
            }
            8 => row.quantity.to_string(),
            9 => row
                .trend
                .as_ref()
                .map(|t| format!("{:.2} %", t.change))
                .unwrap_or_default(),
            10 => self.format_amount(row.price),
            11 => self.format_amount(row.total),
            12 => self.format_amount(self.cumulative.get(row_ix).copied().unwrap_or_default()),
            _ => return None,
        };
        Some(text.into())
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let actual = self.visible_cols.get(col_ix).copied().unwrap_or(col_ix);
        if actual == 0 {
            let (rarity, icon_url) = self
                .rows
                .get(row_ix)
                .map(|r| (theme::rarity_color(r.frame_type), r.icon.clone()))
                .unwrap_or_else(|| (theme::rarity_color(0), String::new()));
            return h_flex()
                .size_full()
                .items_center()
                .child(div().w(ui_px(4.)).h_full().bg(rarity))
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(!icon_url.is_empty(), |cell| {
                            cell.child(
                                img(icon_url)
                                    .size(ui_px(28.))
                                    .object_fit(ObjectFit::Contain),
                            )
                        }),
                )
                .into_any_element();
        }
        let text: SharedString = self
            .cell_label(row_ix, col_ix, cx)
            .unwrap_or_else(|| "".into());
        if actual == 1 {
            let (rarity, ninja_url) = self
                .rows
                .get(row_ix)
                .map(|r| (theme::rarity_color(r.frame_type), r.ninja_url.clone()))
                .unwrap_or_else(|| (theme::rarity_color(0), None));
            return h_flex()
                .size_full()
                .items_center()
                .justify_between()
                .gap_2()
                .overflow_hidden()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(rarity)
                        .overflow_hidden()
                        .child(text),
                )
                .when_some(ninja_url, |cell, url| {
                    cell.child(
                        Button::new(("ninja-row", row_ix))
                            .ghost()
                            .xsmall()
                            .icon(IconName::TrendingUp)
                            .text_color(theme::primary_light())
                            .on_click(move |_, _, _| {
                                let _ = links::open(&url);
                            }),
                    )
                })
                .into_any_element();
        }
        if actual == 9 {
            let (pts, color, data) = self
                .rows
                .get(row_ix)
                .and_then(|r| r.trend.as_ref().map(|t| (r.price, t)))
                .map_or_else(
                    || (Vec::new(), theme::text_secondary(), None),
                    |(price, t)| {
                        let pts: Vec<f64> = t.points.iter().flatten().copied().collect();
                        let color = if t.change > 0.0 {
                            theme::positive()
                        } else if t.change < 0.0 {
                            theme::negative()
                        } else {
                            theme::text_secondary()
                        };
                        let data = trend_sparkline_data(
                            price,
                            t.change,
                            &pts,
                            self.prices.divine_rate,
                            self.prices.divine_icon.clone(),
                            &self.texts.locale,
                        );
                        (pts, color, data)
                    },
                );
            return h_flex()
                .size_full()
                .items_center()
                .justify_between()
                .gap_2()
                .overflow_hidden()
                .child(sparkline_with_tooltip(
                    ("dash-spark-tip", row_ix),
                    row_ix as u64,
                    pts,
                    96.0,
                    22.0,
                    data,
                ))
                .child(div().text_color(color).child(text))
                .into_any_element();
        }
        let right = matches!(actual, 3 | 6 | 7 | 8 | 10 | 11 | 12);
        let tip_val = match actual {
            10 => self.rows.get(row_ix).map(|r| r.price).filter(|&v| v > 0.0),
            11 => self.rows.get(row_ix).map(|r| r.total).filter(|&v| v > 0.0),
            _ => None,
        };
        let cell = div()
            .size_full()
            .flex()
            .items_center()
            .when(right, |el| el.justify_end())
            .overflow_hidden()
            .child(text);
        if let Some(chaos) = tip_val {
            cell.id(("item-val-tip", row_ix * 2 + usize::from(actual == 11)))
                .tooltip(currency_tooltip(
                    None,
                    chaos,
                    self.prices.divine_rate,
                    self.prices.divine_icon.clone(),
                ))
                .into_any_element()
        } else {
            cell.into_any_element()
        }
    }

    fn visible_rows_changed(
        &mut self,
        _visible_range: Range<usize>,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) {
    }
}

const fn col_for_ix(col_ix: usize) -> Option<SortCol> {
    match col_ix {
        1 => Some(SortCol::Name),
        2 => Some(SortCol::Tabs),
        3 => Some(SortCol::IlvlTier),
        4 => Some(SortCol::Corrupted),
        5 => Some(SortCol::Links),
        6 => Some(SortCol::Quality),
        7 => Some(SortCol::Level),
        8 => Some(SortCol::Quantity),
        9 => Some(SortCol::Trend),
        10 => Some(SortCol::Price),
        11 => Some(SortCol::Total),
        _ => None,
    }
}

/// The Net worth page.
pub struct DashboardView {
    app_state: Entity<AppState>,
    search_input: Entity<InputState>,
    table_state: Entity<TableState<ItemTableDelegate>>,
    smooth_scroll: SmoothScroll,
    selected_tab_idx: usize,
    comparison_mode: bool,
    excluded_tabs: HashSet<u32>,
    hidden_cols: HashSet<usize>,
    last_table_width: f32,
    last_ui_scale: u32,
    _subscriptions: Vec<Subscription>,
}

struct DashboardSnapshot {
    total_text: String,
    change_text: String,
    change_val: f64,
    income_text: String,
    snapshot_count: u32,
    last_snapshot_text: String,
    sparkline: Vec<f64>,
    currency_kind: Currency,
    in_group: bool,
    nw_chart_open: bool,
    tab_chart_open: bool,
    items_open: bool,
    time_span: TimeSpan,
    nw_series: Vec<ipc::slices::Series>,
    tab_series: Vec<ipc::slices::Series>,
    prices: Prices,
    prices_fetched_at: Option<i64>,
}

impl DashboardView {
    /// Creates a Net Worth view synced to `app_state`.
    pub fn new(app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (search_placeholder, texts) = {
            let state = app_state.read(cx);
            (
                state.locale.key(MessageKey::ItemTableSearch),
                TableTexts::new(&state.locale, state.ui.slices.settings.currency),
            )
        };
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder(search_placeholder));
        let table_state = cx.new(|cx| {
            TableState::new(ItemTableDelegate::new(texts), window, cx).col_selectable(false)
        });

        let sub_state = cx.observe(&app_state, |this, _, cx| {
            this.sync_table(cx);
            cx.notify();
        });
        let sub_input = cx.subscribe(&search_input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.sync_table(cx);
                cx.notify();
            }
        });

        let mut this = Self {
            app_state,
            search_input,
            table_state,
            smooth_scroll: SmoothScroll::default(),
            selected_tab_idx: 0,
            comparison_mode: false,
            excluded_tabs: HashSet::new(),
            hidden_cols: DEFAULT_HIDDEN_COLS.into_iter().collect(),
            last_table_width: 0.0,
            last_ui_scale: theme::ui_scale_pct(),
            _subscriptions: vec![sub_state, sub_input],
        };
        this.sync_table(cx);
        this
    }

    fn visible_cols(&self) -> Vec<usize> {
        (0..13)
            .filter(|c| !self.hidden_cols.contains(c))
            .filter(|c| !self.comparison_mode || (*c != 2 && *c != 12))
            .collect()
    }

    fn sync_table(&mut self, cx: &mut Context<Self>) {
        let filter_text = self.search_input.read(cx).value().to_string();
        let visible_cols = self.visible_cols();
        let (rows, tabs, currency, texts, prices) = {
            let state = self.app_state.read(cx);
            let source = if self.comparison_mode {
                &state.ui.slices.items.comparison_rows
            } else {
                &state.ui.slices.items.rows
            };
            let mut filtered = filter_rows(source, &state.ui.slices.items.tabs, &filter_text);
            if !self.comparison_mode && !self.excluded_tabs.is_empty() {
                filtered.retain(|row| {
                    row.tabs.is_empty()
                        || row
                            .tabs
                            .iter()
                            .any(|t| !self.excluded_tabs.contains(&t.tab))
                });
            }
            (
                filtered,
                state.ui.slices.items.tabs.clone(),
                state.ui.slices.settings.currency,
                TableTexts::new(&state.locale, state.ui.slices.settings.currency),
                state.ui.slices.prices.clone(),
            )
        };
        self.table_state.update(cx, |table, cx| {
            table
                .delegate_mut()
                .set_data(rows, tabs, currency, texts, prices, visible_cols);
            table.refresh(cx);
        });
    }

    fn snapshot(&self, cx: &App) -> DashboardSnapshot {
        let state = self.app_state.read(cx);
        let nw = &state.ui.slices.net_worth;
        let s = &state.ui.slices.settings;
        let last_snapshot_text = relative_time(&state.locale, nw.last_snapshot_at);
        DashboardSnapshot {
            total_text: state.format_currency(nw.total, false),
            change_text: state.format_currency(nw.change, true),
            change_val: nw.change,
            income_text: state.format_currency(nw.income, true),
            snapshot_count: nw.snapshot_count,
            last_snapshot_text,
            sparkline: nw.sparkline.clone(),
            currency_kind: s.currency,
            in_group: nw.group_combined,
            nw_chart_open: s.net_worth_chart_open,
            tab_chart_open: s.tab_chart_open,
            items_open: s.items_open,
            time_span: state.ui.slices.charts.time_span,
            nw_series: state.ui.slices.charts.net_worth.clone(),
            tab_series: state.ui.slices.charts.tabs.clone(),
            prices: state.ui.slices.prices.clone(),
            prices_fetched_at: state.ui.slices.prices.fetched_at,
        }
    }

    fn render_widgets(&self, snap: &DashboardSnapshot, cx: &App) -> gpui_kit::Div {
        let locale = &self.app_state.read(cx).locale;
        let snap_count_text = if snap.snapshot_count >= SNAPSHOT_CAP {
            format!("{SNAPSHOT_CAP}+")
        } else {
            snap.snapshot_count.to_string()
        };
        let change_color = if snap.change_val > 0.0 {
            theme::positive()
        } else if snap.change_val < 0.0 {
            theme::negative()
        } else {
            theme::text_secondary()
        };
        let currency_state = self.app_state.clone();
        let reset_state = self.app_state.clone();
        let spark_data = series_sparkline_data(
            &snap.sparkline,
            snap.prices.divine_rate,
            snap.prices.divine_icon.clone(),
            locale,
        );
        let spark = sparkline_with_tooltip(
            "nw-spark-tip",
            0x2_0000_0000_u64,
            snap.sparkline.clone(),
            88.0,
            22.0,
            spark_data,
        );

        h_flex()
            .gap_4()
            .flex_wrap()
            .child(
                widget_card(cx)
                    .child(
                        h_flex()
                            .h(ui_px(43.))
                            .pb_2()
                            .justify_between()
                            .items_center()
                            .border_b_1()
                            .border_color(theme::widget_divider())
                            .child(
                                h_flex()
                                    .gap_3()
                                    .items_center()
                                    .child(
                                        Icon::new(IconName::CircleDollarSign)
                                            .size(ui_px(18.))
                                            .text_color(theme::text_secondary()),
                                    )
                                    .child(spark),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_lg()
                                            .font_semibold()
                                            .text_color(theme::currency_gold())
                                            .child(snap.total_text.clone()),
                                    )
                                    .child(
                                        div()
                                            .relative()
                                            .child(tour::target(TourStep::CurrencySwitch))
                                            .child(
                                                Button::new("currency-switch")
                                                    .ghost()
                                                    .xsmall()
                                                    .w(ui_px(22.))
                                                    .h(ui_px(22.))
                                                    .rounded_full()
                                                    .bg(theme::primary_light())
                                                    .text_color(gpui_kit::rgb(0x151515))
                                                    .icon(IconName::RefreshCw)
                                                    .on_click(move |_, _, cx| {
                                                        let next = currency::next(
                                                            currency_state
                                                                .read(cx)
                                                                .ui
                                                                .slices
                                                                .settings
                                                                .currency,
                                                        );
                                                        currency_state.read(cx).update_settings(
                                                            SettingsPatch {
                                                                currency: Some(next),
                                                                ..SettingsPatch::default()
                                                            },
                                                        );
                                                    }),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .pt_2()
                            .justify_between()
                            .items_center()
                            .text_xs()
                            .child(
                                div()
                                    .text_color(theme::text_secondary())
                                    .child(locale.key(MessageKey::NetWorth)),
                            )
                            .child(
                                div()
                                    .font_semibold()
                                    .text_color(change_color)
                                    .child(snap.change_text.clone()),
                            ),
                    ),
            )
            .child(
                widget_card(cx)
                    .child(
                        h_flex()
                            .h(ui_px(43.))
                            .pb_2()
                            .justify_between()
                            .items_center()
                            .border_b_1()
                            .border_color(theme::widget_divider())
                            .child(
                                Icon::new(IconName::TrendingUp)
                                    .size(ui_px(18.))
                                    .text_color(theme::text_secondary()),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_lg()
                                            .font_semibold()
                                            .text_color(theme::currency_gold())
                                            .child(snap.income_text.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(theme::text_secondary())
                                            .child("/ h"),
                                    )
                                    .when(!snap.in_group, |row| {
                                        row.child(
                                            div()
                                                .relative()
                                                .child(tour::target(TourStep::ResetIncome))
                                                .child(
                                                    Button::new("reset-income")
                                                        .ghost()
                                                        .xsmall()
                                                        .w(ui_px(20.))
                                                        .h(ui_px(20.))
                                                        .rounded_full()
                                                        .bg(theme::primary_light())
                                                        .text_color(gpui_kit::rgb(0x151515))
                                                        .icon(IconName::X)
                                                        .on_click(move |_, _, cx| {
                                                            let core = Arc::clone(
                                                                &reset_state.read(cx).core,
                                                            );
                                                            core.spawn({
                                                                let core = Arc::clone(&core);
                                                                async move {
                                                                    net_worth::reset_income(&core)
                                                                        .await;
                                                                }
                                                            });
                                                        }),
                                                ),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        h_flex()
                            .pt_2()
                            .justify_between()
                            .items_center()
                            .text_xs()
                            .child(
                                div()
                                    .text_color(theme::text_secondary())
                                    .child(locale.key(MessageKey::NetWorthIncome)),
                            )
                            .child(
                                div()
                                    .text_color(rgb_white())
                                    .child(locale.key(MessageKey::NetWorthIncomeBasedOn)),
                            ),
                    ),
            )
            .child(
                widget_card(cx)
                    .child(
                        h_flex()
                            .h(ui_px(43.))
                            .pb_2()
                            .justify_between()
                            .items_center()
                            .border_b_1()
                            .border_color(theme::widget_divider())
                            .child(
                                Icon::new(IconName::RefreshCw)
                                    .size(ui_px(18.))
                                    .text_color(theme::text_secondary()),
                            )
                            .child(
                                div()
                                    .text_lg()
                                    .font_semibold()
                                    .text_color(rgb_white())
                                    .child(snap_count_text),
                            ),
                    )
                    .child(
                        h_flex()
                            .pt_2()
                            .justify_between()
                            .items_center()
                            .text_xs()
                            .child(
                                div()
                                    .text_color(theme::text_secondary())
                                    .child(locale.key(MessageKey::NetWorthSnapshotCount)),
                            )
                            .child(
                                div()
                                    .text_color(rgb_white())
                                    .child(snap.last_snapshot_text.clone()),
                            ),
                    ),
            )
    }

    fn render_charts(
        &self,
        snap: &DashboardSnapshot,
        avail_w: f32,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let toggle_nw_state = self.app_state.clone();
        let toggle_tab_state = self.app_state.clone();
        let nw_open = snap.nw_chart_open;
        let tab_open = snap.tab_chart_open;
        let (chart_unit, nw_empty, tabs_empty, nw_title, tabs_title, span_labels) = {
            let locale = &self.app_state.read(cx).locale;
            (
                SharedString::from(locale.key(currency::short(snap.currency_kind))),
                locale.key(MessageKey::ChartNetWorthEmpty),
                locale.key(MessageKey::ChartTabsEmpty),
                locale.key(MessageKey::ChartNetWorth).to_uppercase(),
                locale.key(MessageKey::ChartTabs).to_uppercase(),
                TIME_SPANS.map(|(span, key)| (span, locale.key(key))),
            )
        };

        let mut span_bar = h_flex().gap_1().items_center();
        for (span, label) in span_labels {
            let state_handle = self.app_state.clone();
            let btn = Button::new(("nw-span", span as usize))
                .xsmall()
                .label(label)
                .on_click(move |_, _, cx| {
                    state_handle.read(cx).update_settings(SettingsPatch {
                        chart_time_span: Some(span),
                        ..SettingsPatch::default()
                    });
                });
            span_bar = span_bar.child(if span == snap.time_span {
                btn.primary()
            } else {
                btn.ghost()
            });
        }

        let currency_kind = snap.currency_kind;
        let nw_unit = chart_unit.clone();
        let nw_chart_body = match snap.nw_series.first() {
            Some(series) if !series.points.is_empty() => {
                let points = series_points(series, currency_kind, &snap.prices);
                div()
                    .h(ui_px(220.))
                    .w_full()
                    .child(
                        LineChart::new(points)
                            .id("nw-line-chart")
                            .x(|p| p.label.clone())
                            .y(|p| p.value)
                            .tooltip_value(move |p, _| format_chart_value(p.value, &nw_unit))
                            .stroke(theme::primary_light())
                            .linear()
                            .dot()
                            .name(series.name.clone()),
                    )
                    .into_any_element()
            }
            _ => empty_chart(&nw_empty, cx),
        };

        let mut tab_pills = h_flex().gap_1().flex_wrap();
        for (idx, series) in snap.tab_series.iter().enumerate() {
            let active = idx == self.selected_tab_idx;
            let btn = Button::new(("nw-tab-series", idx))
                .xsmall()
                .label(series.name.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected_tab_idx = idx;
                    cx.notify();
                }));
            tab_pills = tab_pills.child(if active { btn.secondary() } else { btn.ghost() });
        }

        let tab_chart_body = match snap.tab_series.get(self.selected_tab_idx) {
            Some(series) if !series.points.is_empty() => {
                let points = series_points(series, currency_kind, &snap.prices);
                div()
                    .h(ui_px(220.))
                    .w_full()
                    .child(
                        LineChart::new(points)
                            .id("tab-line-chart")
                            .x(|p| p.label.clone())
                            .y(|p| p.value)
                            .tooltip_value(move |p, _| format_chart_value(p.value, &chart_unit))
                            .stroke(theme::currency_gold())
                            .linear()
                            .dot()
                            .name(series.name.clone()),
                    )
                    .into_any_element()
            }
            _ => empty_chart(&tabs_empty, cx),
        };

        let stacked = avail_w < 900.0;
        let nw_card = v_flex()
            .when(stacked, |el| el.w_full())
            .when(!stacked, |el| el.w(relative(7.0 / 12.0)))
            .rounded_sm()
            .bg(theme::paper())
            .border_1()
            .border_color(theme::border_subtle())
            .child(
                h_flex()
                    .id("toggle-nw-chart-hdr")
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(0xffffff0a)))
                    .px_4()
                    .py_2()
                    .justify_between()
                    .items_center()
                    .on_click(move |_, _, cx| {
                        toggle_nw_state.read(cx).update_settings(SettingsPatch {
                            net_worth_chart_open: Some(!nw_open),
                            ..SettingsPatch::default()
                        });
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Icon::new(IconName::TrendingUp)
                                    .size(ui_px(14.))
                                    .text_color(theme::text_secondary()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(theme::text_secondary())
                                    .child(nw_title),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .when(nw_open, |row| {
                                row.child(
                                    div()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .child(span_bar),
                                )
                            })
                            .child(
                                Icon::new(if nw_open {
                                    IconName::ChevronUp
                                } else {
                                    IconName::ChevronDown
                                })
                                .size(ui_px(14.))
                                .text_color(theme::text_secondary()),
                            ),
                    ),
            )
            .when(nw_open, |card| {
                card.child(div().px_3().pb_3().child(nw_chart_body))
            });

        let tab_card = v_flex()
            .when(stacked, |el| el.w_full())
            .when(!stacked, |el| el.w(relative(5.0 / 12.0)))
            .rounded_sm()
            .bg(theme::paper())
            .border_1()
            .border_color(theme::border_subtle())
            .child(
                h_flex()
                    .id("toggle-tab-chart-hdr")
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(0xffffff0a)))
                    .px_4()
                    .py_2()
                    .justify_between()
                    .items_center()
                    .on_click(move |_, _, cx| {
                        toggle_tab_state.read(cx).update_settings(SettingsPatch {
                            tab_chart_open: Some(!tab_open),
                            ..SettingsPatch::default()
                        });
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Icon::new(IconName::Layers)
                                    .size(ui_px(14.))
                                    .text_color(theme::text_secondary()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(theme::text_secondary())
                                    .child(tabs_title),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .when(tab_open, |row| {
                                row.child(
                                    div()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .child(tab_pills),
                                )
                            })
                            .child(
                                Icon::new(if tab_open {
                                    IconName::ChevronUp
                                } else {
                                    IconName::ChevronDown
                                })
                                .size(ui_px(14.))
                                .text_color(theme::text_secondary()),
                            ),
                    ),
            )
            .when(tab_open, |card| {
                card.child(div().px_3().pb_3().child(tab_chart_body))
            });

        if stacked {
            v_flex().gap_4().child(nw_card).child(tab_card)
        } else {
            h_flex()
                .gap_4()
                .items_start()
                .child(nw_card)
                .child(tab_card)
        }
    }

    fn render_items(&self, snap: &DashboardSnapshot, cx: &mut Context<Self>) -> gpui_kit::Div {
        let (row_count, subtotal_chaos, row_keys, tabs, headers) = {
            let table = self.table_state.read(cx);
            let del = table.delegate();
            (
                del.rows.len(),
                del.subtotal_chaos(),
                del.row_keys(),
                del.tabs.clone(),
                del.texts.headers.clone(),
            )
        };
        let state = self.app_state.read(cx);
        let locale = &state.locale;
        let summary_text = locale.text(
            &Message::new(MessageKey::ItemTableSummary)
                .arg("count", u64::try_from(row_count).unwrap_or(u64::MAX))
                .arg("total", state.format_currency(subtotal_chaos, false)),
        );
        let fetched_label = snap.prices_fetched_at.and_then(|ms| {
            Local.timestamp_millis_opt(ms).earliest().map(|dt| {
                locale.text(
                    &Message::new(MessageKey::NetWorthPricesFetched)
                        .arg("source", allowed_links::POE_NINJA)
                        .arg("time", dt.format("%H:%M").to_string()),
                )
            })
        });
        let edit_columns_label = locale.key(MessageKey::ItemTableEditColumns).to_uppercase();
        let create_filter_label = locale
            .key(MessageKey::ItemTableShowTabFilter)
            .to_uppercase();
        let export_label = locale.key(MessageKey::ItemTableExport).to_uppercase();
        let no_tabs_text = SharedString::from(locale.key(MessageKey::ItemTableNoTabs));
        let empty_text = locale.key(MessageKey::ItemTableEmpty);
        let header_title = locale
            .key(if self.comparison_mode {
                MessageKey::ItemTableComparisonTitle
            } else {
                MessageKey::ItemTableTitle
            })
            .to_uppercase();
        let toggle_items_state = self.app_state.clone();
        let export_state = self.app_state.clone();
        let export_disabled = row_keys.is_empty();
        let items_open = snap.items_open;
        let comparison = self.comparison_mode;
        let hidden_cols = self.hidden_cols.clone();
        let excluded_tabs = self.excluded_tabs.clone();
        let view = cx.entity();
        let view_filter = cx.entity();
        let column_labels = headers.clone();

        let columns_popover = Popover::new("edit-columns-pop")
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("edit-columns-btn")
                    .primary()
                    .small()
                    .icon(IconName::Columns3)
                    .label(edit_columns_label),
            )
            .content(move |_, _, _| {
                let mut list = v_flex().min_w(ui_px(180.)).gap_2();
                for (col_ix, label) in column_labels.iter().cloned().enumerate() {
                    let visible = !hidden_cols.contains(&col_ix);
                    let view = view.clone();
                    list = list.child(
                        Checkbox::new(("col-vis", col_ix))
                            .label(label)
                            .checked(visible)
                            .on_change(move |_, _, cx| {
                                view.update(cx, |this, cx| {
                                    if !this.hidden_cols.remove(&col_ix) {
                                        this.hidden_cols.insert(col_ix);
                                    }
                                    this.sync_table(cx);
                                    cx.notify();
                                });
                            }),
                    );
                }
                list
            });

        let filter_popover = Popover::new("create-filter-pop")
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("create-filter-btn")
                    .primary()
                    .small()
                    .icon(IconName::ListFilter)
                    .label(create_filter_label),
            )
            .content(move |_, _, _| {
                let mut list = v_flex().min_w(ui_px(200.)).gap_2();
                if tabs.is_empty() {
                    list = list.child(
                        div()
                            .text_xs()
                            .text_color(theme::text_secondary())
                            .child(no_tabs_text.clone()),
                    );
                } else {
                    for (tab_ix, tab) in tabs.iter().enumerate() {
                        let tab_idx_u32 = tab_ix as u32;
                        let included = !excluded_tabs.contains(&tab_idx_u32);
                        let view = view_filter.clone();
                        list = list.child(
                            Checkbox::new(("tab-filter", tab_ix))
                                .label(tab.name.clone())
                                .checked(included)
                                .on_change(move |_, _, cx| {
                                    view.update(cx, |this, cx| {
                                        if !this.excluded_tabs.remove(&tab_idx_u32) {
                                            this.excluded_tabs.insert(tab_idx_u32);
                                        }
                                        this.sync_table(cx);
                                        cx.notify();
                                    });
                                }),
                        );
                    }
                }
                div()
                    .id("tab-filter-scroll")
                    .max_h(ui_px(260.))
                    .overflow_y_scroll()
                    .child(list)
            });

        v_flex()
            .when(items_open, |card| card.flex_1().min_h_0())
            .overflow_hidden()
            .rounded_sm()
            .bg(theme::paper())
            .border_1()
            .border_color(theme::border_subtle())
            .child(
                h_flex()
                    .id("toggle-items-hdr")
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(0xffffff0a)))
                    .px_4()
                    .py_2()
                    .justify_between()
                    .items_center()
                    .on_click(move |_, _, cx| {
                        toggle_items_state.read(cx).update_settings(SettingsPatch {
                            items_open: Some(!items_open),
                            ..SettingsPatch::default()
                        });
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Icon::new(IconName::RefreshCw)
                                    .size(ui_px(14.))
                                    .text_color(theme::text_secondary()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(theme::text_secondary())
                                    .child(header_title),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .when_some(fetched_label, |row, label| {
                                row.child(
                                    div()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .child(
                                            Button::new("ninja-link")
                                                .ghost()
                                                .xsmall()
                                                .label(label)
                                                .text_color(theme::text_secondary())
                                                .on_click(|_, _, _| {
                                                    let _ = links::open(allowed_links::POE_NINJA);
                                                }),
                                        ),
                                )
                            })
                            .child(
                                Icon::new(if items_open {
                                    IconName::ChevronUp
                                } else {
                                    IconName::ChevronDown
                                })
                                .size(ui_px(14.))
                                .text_color(theme::text_secondary()),
                            ),
                    ),
            )
            .when(items_open, |section| {
                section.child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .child(
                            h_flex()
                                .px_4()
                                .pb_3()
                                .gap_2()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .child(
                                    h_flex()
                                        .gap_3()
                                        .items_center()
                                        .child(
                                            h_flex()
                                                .rounded_sm()
                                                .border_1()
                                                .border_color(theme::border_subtle())
                                                .child({
                                                    let btn = Button::new("view-latest")
                                                        .small()
                                                        .icon(IconName::RefreshCw)
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.comparison_mode = false;
                                                            this.sync_table(cx);
                                                            cx.notify();
                                                        }));
                                                    if !comparison {
                                                        btn.secondary()
                                                    } else {
                                                        btn.ghost()
                                                    }
                                                })
                                                .child({
                                                    let btn = Button::new("view-compare")
                                                        .small()
                                                        .icon(IconName::Columns2)
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.comparison_mode = true;
                                                            this.sync_table(cx);
                                                            cx.notify();
                                                        }));
                                                    if comparison {
                                                        btn.secondary()
                                                    } else {
                                                        btn.ghost()
                                                    }
                                                }),
                                        )
                                        .child(
                                            div().w(ui_px(280.)).child(
                                                Input::new(&self.search_input)
                                                    .cleanable(true)
                                                    .border_color(theme::widget_divider())
                                                    .when_some(theme::input_bg(), |el, bg| {
                                                        el.bg(bg)
                                                    }),
                                            ),
                                        )
                                        .when(row_count > 0, |row| {
                                            row.child(
                                                div()
                                                    .text_sm()
                                                    .text_color(theme::text_secondary())
                                                    .child(summary_text),
                                            )
                                        }),
                                )
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(columns_popover)
                                        .child(filter_popover)
                                        .child({
                                            let btn = Button::new("export-csv")
                                                .small()
                                                .icon(IconName::Download)
                                                .label(export_label)
                                                .disabled(row_keys.is_empty())
                                                .on_click(move |_, _, cx| {
                                                    let core =
                                                        Arc::clone(&export_state.read(cx).core);
                                                    let keys = row_keys.clone();
                                                    core.spawn({
                                                        let core = Arc::clone(&core);
                                                        async move {
                                                            if let Err(error) =
                                                                csv_export::export(&core, &keys)
                                                                    .await
                                                            {
                                                                log::warn!(
                                                                    "CSV export failed: {error}"
                                                                );
                                                            }
                                                        }
                                                    });
                                                });
                                            if export_disabled {
                                                btn.outline()
                                            } else {
                                                btn.primary()
                                            }
                                        }),
                                ),
                        )
                        .child(if row_count == 0 {
                            let visible_cols = self.visible_cols();
                            let mut header_row = h_flex()
                                .px_3()
                                .py_2()
                                .border_b_1()
                                .border_color(theme::border_subtle())
                                .text_xs()
                                .font_semibold()
                                .text_color(theme::text_secondary());
                            for col_ix in visible_cols {
                                let label = headers.get(col_ix).cloned().unwrap_or_default();
                                let right = matches!(col_ix, 3 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12);
                                header_row = header_row.child(
                                    div().flex_1().when(right, |d| d.text_right()).child(label),
                                );
                            }
                            v_flex()
                                .border_t_1()
                                .border_color(theme::border_subtle())
                                .child(header_row)
                                .child(
                                    div()
                                        .p_3()
                                        .text_xs()
                                        .text_color(theme::primary_lighter())
                                        .child(empty_text),
                                )
                                .into_any_element()
                        } else {
                            div()
                                .relative()
                                .flex_1()
                                .min_h(ui_px(240.))
                                .w_full()
                                .border_t_1()
                                .border_color(theme::border_subtle())
                                .child(smooth_scroll_layer(
                                    self.smooth_scroll.clone(),
                                    self.table_state.read(cx).vertical_scroll_handle.clone(),
                                ))
                                .text_sm()
                                .child(
                                    DataTable::new(&self.table_state)
                                        .with_size(Size::Size(ui_px(32.)))
                                        .stripe(true)
                                        .bordered(false),
                                )
                                .into_any_element()
                        }),
                )
            })
    }
}

impl Render for DashboardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let nav_open = self.app_state.read(cx).ui.slices.settings.nav_drawer_open;
        let app_rail_w = if nav_open { 240.0 } else { 57.0 };
        let avail_w =
            (theme::unscaled(window.viewport_size().width) - app_rail_w - 48.0).max(560.0);
        let ui_scale = theme::ui_scale_pct();
        if (avail_w - self.last_table_width).abs() > 8.0 || ui_scale != self.last_ui_scale {
            self.last_table_width = avail_w;
            self.last_ui_scale = ui_scale;
            self.table_state.update(cx, |table, cx| {
                table.delegate_mut().set_table_width(avail_w);
                table.refresh(cx);
            });
        }

        let snap = self.snapshot(cx);
        if self.selected_tab_idx >= snap.tab_series.len() {
            self.selected_tab_idx = 0;
        }

        v_flex()
            .size_full()
            .min_h_0()
            .bg(theme::pane_bg())
            .p_4()
            .gap_4()
            .child(self.render_widgets(&snap, cx))
            .child(self.render_charts(&snap, avail_w, cx))
            .child(self.render_items(&snap, cx))
    }
}

fn widget_card(_cx: &App) -> gpui_kit::Div {
    v_flex()
        .flex_1()
        .min_w(ui_px(250.))
        .h(ui_px(100.))
        .p_4()
        .rounded_sm()
        .bg(theme::widget_bg())
        .border_1()
        .border_color(theme::border_subtle())
}

fn relative_time(locale: &Locale, last_snapshot_at: Option<i64>) -> String {
    let Some(ms) = last_snapshot_at else {
        return locale.key(MessageKey::NetWorthNoSnapshots);
    };
    let secs = (chrono::Utc::now().timestamp_millis() - ms)
        .max(0)
        .unsigned_abs()
        / 1000;
    let (key, count) = if secs < 60 {
        return locale.key(MessageKey::TimeJustNow);
    } else if secs < 3600 {
        (MessageKey::TimeMinutesAgo, secs / 60)
    } else if secs < 86_400 {
        (MessageKey::TimeHoursAgo, secs / 3600)
    } else {
        (MessageKey::TimeDaysAgo, secs / 86_400)
    };
    locale.text(&Message::new(key).arg("count", count))
}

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
    pub points: Vec<f64>,
    pub is_percent_trend: bool,
    pub current_chaos: f64,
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

pub(crate) fn trend_sparkline_data(
    current_chaos: f64,
    change: f64,
    points: &[f64],
    divine_rate: Option<f64>,
    divine_icon: Option<String>,
    locale: &Arc<Locale>,
) -> Option<SparklineTooltipData> {
    if !current_chaos.is_finite() || current_chaos <= 0.0 || points.len() < 2 {
        return None;
    }
    Some(SparklineTooltipData {
        points: points.to_vec(),
        is_percent_trend: true,
        current_chaos,
        divine_rate,
        divine_icon,
        accent: trend_accent(change),
        locale: Arc::clone(locale),
    })
}

fn series_sparkline_data(
    values: &[f64],
    divine_rate: Option<f64>,
    divine_icon: Option<String>,
    locale: &Arc<Locale>,
) -> Option<SparklineTooltipData> {
    if values.len() < 2 {
        return None;
    }
    let current_chaos = *values.last()?;
    Some(SparklineTooltipData {
        points: values.to_vec(),
        is_percent_trend: false,
        current_chaos,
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
        let last = *data.points.last().unwrap_or(&0.0);
        let denom = 1.0 + last / 100.0;
        let base = if denom > 0.01 {
            data.current_chaos / denom
        } else {
            data.current_chaos
        };
        let chaos = (base * (1.0 + pct / 100.0)).max(0.0);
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

fn rgb_white() -> gpui_kit::Hsla {
    gpui_kit::rgb(0xffffff).into()
}

fn empty_chart(msg: &str, _cx: &App) -> gpui_kit::AnyElement {
    div()
        .h(ui_px(220.))
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .text_sm()
        .text_color(theme::text_secondary())
        .child(msg.to_owned())
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use ipc::slices::ItemRowTab;

    use super::*;

    fn row(key: &str, name: &str, qty: i64, price: f64, tab: u32) -> ItemRow {
        ItemRow {
            key: key.to_owned(),
            name: name.to_owned(),
            icon: String::new(),
            frame_type: 5,
            ilvl: 0,
            tier: 0,
            corrupted: false,
            links: 0,
            quality: 0,
            level: 0,
            quantity: qty,
            price,
            total: qty as f64 * price,
            tabs: vec![ItemRowTab { tab, quantity: qty }],
            trend: None,
            ninja_url: None,
        }
    }

    #[test]
    fn filter_sort_and_cumulative_work() {
        let tabs = vec![
            ItemTab {
                id: "t1".to_owned(),
                name: "Currency".to_owned(),
            },
            ItemTab {
                id: "t2".to_owned(),
                name: "Dump".to_owned(),
            },
        ];
        let rows = vec![
            row("k1", "Chaos Orb", 50, 1.0, 0),
            row("k2", "Divine Orb", 2, 150.0, 0),
            row("k3", "Scroll of Wisdom", 10, 0.1, 1),
        ];

        let mut filtered = filter_rows(&rows, &tabs, "^(Chaos|Divine)");
        assert_eq!(filtered.len(), 2);

        sort_rows(&mut filtered, &tabs, SortCol::Total, true);
        assert_eq!(filtered[0].name, "Divine Orb");
        assert_eq!(filtered[1].name, "Chaos Orb");
        assert_eq!(cumulative_totals(&filtered), vec![300.0, 350.0]);
    }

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
        let data =
            trend_sparkline_data(150.0, 50.0, &[0.0, 25.0, 50.0], Some(150.0), None, &locale)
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
        assert!(trend_sparkline_data(0.0, 0.0, &[0.0, 10.0], None, None, &locale).is_none());
    }

    #[test]
    fn compute_column_widths_scales_wide_and_respects_minimums() {
        let cols = [0, 1, 2, 5, 8, 9, 10, 11, 12];
        let wide = compute_column_widths(&cols, 1600.0);
        let wide_sum: f32 = wide.iter().map(|(_, w)| *w).sum();
        assert!((wide_sum - 1600.0).abs() < 0.01);

        let narrow = compute_column_widths(&cols, 600.0);
        for (idx, w) in narrow {
            assert!(w >= col_spec(idx).1);
        }
    }
}
