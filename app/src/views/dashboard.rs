//! Unified Net Worth view: 3 summary widgets, 7:5 collapsible charts, and collapsible item table.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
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
use gpui_kit::component::table::{
    Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState,
};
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
use ipc::slices::{
    ColumnPreset, Currency, ITEM_TABLE_PAGE_SIZES, ItemColumn, ItemRow, ItemTab, ItemTableSort,
    Prices, Settings, TimeSpan,
};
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

/// Sorts `rows` in-place by `sort`; equal rows keep their key order. Icon and
/// Cumulative, which cannot be sorted by, sort as Total value.
pub fn sort_rows(rows: &mut [ItemRow], tabs: &[ItemTab], sort: ItemTableSort) {
    rows.sort_by(|a, b| {
        let ord = match sort.column {
            ItemColumn::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            ItemColumn::Tabs => a
                .tab_names(tabs)
                .to_lowercase()
                .cmp(&b.tab_names(tabs).to_lowercase()),
            ItemColumn::IlvlTier => a.tier.max(a.ilvl).cmp(&b.tier.max(b.ilvl)),
            ItemColumn::Corrupted => a.corrupted.cmp(&b.corrupted),
            ItemColumn::Links => a.links.cmp(&b.links),
            ItemColumn::Quality => a.quality.cmp(&b.quality),
            ItemColumn::Level => a.level.cmp(&b.level),
            ItemColumn::Quantity => a.quantity.cmp(&b.quantity),
            ItemColumn::Trend => a
                .trend
                .as_ref()
                .map_or(f64::NEG_INFINITY, |t| t.change)
                .total_cmp(&b.trend.as_ref().map_or(f64::NEG_INFINITY, |t| t.change)),
            ItemColumn::Price => a.price.total_cmp(&b.price),
            ItemColumn::Icon | ItemColumn::Total | ItemColumn::Cumulative => {
                a.total.total_cmp(&b.total)
            }
        };
        let ord = if sort.descending { ord.reverse() } else { ord };
        if ord == Ordering::Equal {
            a.key.cmp(&b.key)
        } else {
            ord
        }
    });
}

/// The sort after clicking `column`'s header: the sorted column flips
/// direction, another column starts ascending. There is no unsorted state.
pub fn next_sort(current: ItemTableSort, column: ItemColumn) -> ItemTableSort {
    ItemTableSort {
        column,
        descending: current.column == column && !current.descending,
    }
}

/// The columns the active preset hides; none when no preset has its name.
fn hidden_columns(settings: &Settings) -> &[ItemColumn] {
    settings
        .item_table_presets
        .iter()
        .find(|p| p.name == settings.item_table_active_preset)
        .map_or(&[], |p| p.hidden_columns.as_slice())
}

/// What the item table shows (F11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableMode {
    /// The latest Snapshot's items.
    Latest,
    /// The differences between the two compared Snapshots, the Group's too.
    Comparison,
    /// The selected Group players' merged items, which have no tabs.
    Group,
}

impl TableMode {
    fn new(comparison: bool, group: bool) -> Self {
        if comparison {
            Self::Comparison
        } else if group {
            Self::Group
        } else {
            Self::Latest
        }
    }
}

/// The columns the item table shows, in display order: all but the active
/// preset's hidden ones. A Group leaves out Tabs, Comparison also Cumulative.
pub fn visible_columns(settings: &Settings, mode: TableMode) -> Vec<ItemColumn> {
    let hidden = hidden_columns(settings);
    ItemColumn::ALL
        .into_iter()
        .filter(|c| !hidden.contains(c))
        .filter(|c| match mode {
            TableMode::Latest => true,
            TableMode::Group => *c != ItemColumn::Tabs,
            TableMode::Comparison => !matches!(c, ItemColumn::Tabs | ItemColumn::Cumulative),
        })
        .collect()
}

/// The presets with `column` shown or hidden in the active one; `None` when
/// that would hide the last visible column, or no preset is active.
pub fn toggle_column(settings: &Settings, column: ItemColumn) -> Option<Vec<ColumnPreset>> {
    let mut presets = settings.item_table_presets.clone();
    let preset = presets
        .iter_mut()
        .find(|p| p.name == settings.item_table_active_preset)?;
    if let Some(ix) = preset.hidden_columns.iter().position(|c| *c == column) {
        preset.hidden_columns.remove(ix);
    } else if ItemColumn::ALL
        .iter()
        .filter(|c| !preset.hidden_columns.contains(c))
        .count()
        > 1
    {
        preset.hidden_columns.push(column);
    } else {
        return None;
    }
    Some(presets)
}

/// The number of pages `rows` rows fill at `page_size` per page; at least 1.
pub fn page_count(rows: usize, page_size: u32) -> usize {
    rows.div_ceil(page_size as usize).max(1)
}

/// The rows on page `page`, counted from 0.
pub fn page_rows(rows: usize, page: usize, page_size: u32) -> Range<usize> {
    let size = page_size as usize;
    let start = page.saturating_mul(size).min(rows);
    start..(start + size).min(rows)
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

const fn header_key(col: ItemColumn) -> MessageKey {
    match col {
        ItemColumn::Icon => MessageKey::ItemTableIcon,
        ItemColumn::Name => MessageKey::ItemTableName,
        ItemColumn::IlvlTier => MessageKey::ItemTableIlvlTier,
        ItemColumn::Tabs => MessageKey::ItemTableTabs,
        ItemColumn::Corrupted => MessageKey::ItemTableCorrupted,
        ItemColumn::Links => MessageKey::ItemTableLinks,
        ItemColumn::Quality => MessageKey::ItemTableQuality,
        ItemColumn::Level => MessageKey::ItemTableLevel,
        ItemColumn::Quantity => MessageKey::ItemTableQuantity,
        ItemColumn::Trend => MessageKey::ItemTableTrend,
        ItemColumn::Price => MessageKey::ItemTablePriceUnit,
        ItemColumn::Total => MessageKey::ItemTableTotalUnit,
        ItemColumn::Cumulative => MessageKey::ItemTableCumulativeUnit,
    }
}

/// The preset's name in the locale: its `item-table-preset-*` message, or
/// the name itself for a preset the locale does not know.
fn preset_label(locale: &Locale, name: &str) -> String {
    let id = format!("item-table-preset-{}", name.replace('_', "-"));
    MessageKey::ALL
        .iter()
        .find(|key| key.id() == id)
        .map_or_else(|| name.to_owned(), |key| locale.key(*key))
}

/// Item table text resolved from the locale: column headers indexed by
/// `ItemColumn as usize`, and the cell words.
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
            headers: ItemColumn::ALL
                .into_iter()
                .map(|col| {
                    locale
                        .text(&Message::new(header_key(col)).arg("unit", unit.as_str()))
                        .into()
                })
                .collect(),
            yes: locale.key(MessageKey::ItemTableYes).into(),
            not_available: locale.key(MessageKey::ItemTableNotAvailable).into(),
            locale: Arc::clone(locale),
        }
    }

    fn header(&self, col: ItemColumn) -> SharedString {
        self.headers[col as usize].clone()
    }
}

/// Width and minimum width, in pixels at 100 % UI scale, of a column the
/// user has not resized.
const fn col_spec(col: ItemColumn) -> (f32, f32) {
    match col {
        ItemColumn::Icon => (80.0, 56.0),
        ItemColumn::Name => (220.0, 140.0),
        ItemColumn::Tabs => (140.0, 90.0),
        ItemColumn::IlvlTier => (80.0, 64.0),
        ItemColumn::Corrupted => (88.0, 72.0),
        ItemColumn::Links => (96.0, 72.0),
        ItemColumn::Quality | ItemColumn::Level => (70.0, 56.0),
        ItemColumn::Quantity => (110.0, 80.0),
        ItemColumn::Trend => (260.0, 180.0),
        ItemColumn::Price => (135.0, 96.0),
        ItemColumn::Total | ItemColumn::Cumulative => (145.0, 104.0),
    }
}

const fn right_aligned(col: ItemColumn) -> bool {
    matches!(
        col,
        ItemColumn::IlvlTier
            | ItemColumn::Quality
            | ItemColumn::Level
            | ItemColumn::Quantity
            | ItemColumn::Trend
            | ItemColumn::Price
            | ItemColumn::Total
            | ItemColumn::Cumulative
    )
}

/// Column widths for a table `table_width` wide: a resized column keeps its
/// remembered width, the others share the rest in proportion to their
/// default widths, down to their minimums.
fn compute_column_widths(
    visible: &[ItemColumn],
    resized: &BTreeMap<ItemColumn, u32>,
    table_width: f32,
) -> Vec<(ItemColumn, f32)> {
    let fixed = |col: &ItemColumn| resized.get(col).map(|&w| (w as f32).max(col_spec(*col).1));
    let flexible: Vec<ItemColumn> = visible
        .iter()
        .filter(|c| !resized.contains_key(c))
        .copied()
        .collect();
    let flexible_width = table_width - visible.iter().filter_map(fixed).sum::<f32>();
    let flexible = fill_widths(&flexible, flexible_width);
    visible
        .iter()
        .map(|col| {
            let width = fixed(col).unwrap_or_else(|| {
                flexible
                    .iter()
                    .find(|(c, _)| c == col)
                    .map_or(col_spec(*col).0, |(_, w)| *w)
            });
            (*col, width)
        })
        .collect()
}

/// Widths of `cols` filling `width`, scaled from their default widths and
/// never below their minimums.
fn fill_widths(cols: &[ItemColumn], width: f32) -> Vec<(ItemColumn, f32)> {
    let total_base: f32 = cols.iter().map(|c| col_spec(*c).0).sum();
    let total_min: f32 = cols.iter().map(|c| col_spec(*c).1).sum();
    let target = width.max(total_min);

    let mut widths: Vec<(ItemColumn, f32)> = if target >= total_base {
        let scale = target / total_base;
        cols.iter()
            .map(|c| {
                let (base, min) = col_spec(*c);
                (*c, (base * scale).round().max(min))
            })
            .collect()
    } else {
        let shrink_room = (total_base - total_min).max(1.0);
        let ratio = ((target - total_min) / shrink_room).clamp(0.0, 1.0);
        cols.iter()
            .map(|c| {
                let (base, min) = col_spec(*c);
                (*c, (min + (base - min) * ratio).round().max(min))
            })
            .collect()
    };

    let sum: f32 = widths.iter().map(|(_, w)| *w).sum();
    if let Some(last) = widths.last_mut() {
        last.1 = (last.1 + (target - sum)).max(col_spec(last.0).1);
    }
    widths
}

/// The item table's layout from the `Settings` slice.
struct TableLayout {
    visible: Vec<ItemColumn>,
    sort: ItemTableSort,
    widths: BTreeMap<ItemColumn, u32>,
    page_size: u32,
}

impl TableLayout {
    fn new(settings: &Settings, mode: TableMode) -> Self {
        Self {
            visible: visible_columns(settings, mode),
            sort: settings.item_table_sort,
            widths: settings.item_table_column_widths.clone(),
            page_size: settings.item_table_page_size,
        }
    }
}

/// Table delegate driving `gpui-kit`'s `DataTable` over one page of rows.
pub struct ItemTableDelegate {
    app_state: Entity<AppState>,
    /// Every filtered row, sorted.
    rows: Vec<ItemRow>,
    tabs: Vec<ItemTab>,
    cumulative: Vec<f64>,
    currency: Currency,
    texts: TableTexts,
    prices: Prices,
    layout: TableLayout,
    /// Counted from 0.
    page: usize,
    columns: Vec<Column>,
    table_width: f32,
}

impl ItemTableDelegate {
    fn new(app_state: Entity<AppState>, texts: TableTexts, layout: TableLayout) -> Self {
        let mut this = Self {
            app_state,
            rows: Vec::new(),
            tabs: Vec::new(),
            cumulative: Vec::new(),
            currency: Currency::Chaos,
            texts,
            prices: Prices::default(),
            layout,
            page: 0,
            columns: Vec::new(),
            table_width: 1200.0,
        };
        this.build_columns();
        this
    }

    fn build_columns(&mut self) {
        let sort = self.layout.sort;
        self.columns =
            compute_column_widths(&self.layout.visible, &self.layout.widths, self.table_width)
                .into_iter()
                .map(|(col, width)| {
                    let (id, sortable) = match col {
                        ItemColumn::Icon => ("icon", false),
                        ItemColumn::Name => ("name", true),
                        ItemColumn::IlvlTier => ("ilvl", true),
                        ItemColumn::Tabs => ("tabs", true),
                        ItemColumn::Corrupted => ("corrupted", true),
                        ItemColumn::Links => ("links", true),
                        ItemColumn::Quality => ("quality", true),
                        ItemColumn::Level => ("level", true),
                        ItemColumn::Quantity => ("qty", true),
                        ItemColumn::Trend => ("trend", true),
                        ItemColumn::Price => ("price", true),
                        ItemColumn::Total => ("total", true),
                        ItemColumn::Cumulative => ("cumulative", false),
                    };
                    let column = Column::new(id, self.texts.header(col))
                        .width(ui_px(width))
                        .min_width(ui_px(col_spec(col).1))
                        .when(right_aligned(col), Column::text_right);
                    if !sortable {
                        column
                    } else if sort.column != col {
                        column.sort(ColumnSort::Default)
                    } else if sort.descending {
                        column.sort(ColumnSort::Descending)
                    } else {
                        column.sort(ColumnSort::Ascending)
                    }
                })
                .collect();
    }

    fn set_data(
        &mut self,
        rows: Vec<ItemRow>,
        tabs: Vec<ItemTab>,
        currency: Currency,
        texts: TableTexts,
        prices: Prices,
        layout: TableLayout,
    ) {
        self.rows = rows;
        self.tabs = tabs;
        self.currency = currency;
        self.texts = texts;
        self.prices = prices;
        self.layout = layout;
        self.page = self
            .page
            .min(page_count(self.rows.len(), self.layout.page_size) - 1);
        self.resort();
    }

    fn set_table_width(&mut self, width: f32) {
        self.table_width = width;
        self.build_columns();
    }

    fn resort(&mut self) {
        sort_rows(&mut self.rows, &self.tabs, self.layout.sort);
        self.cumulative = cumulative_totals(&self.rows);
        self.build_columns();
    }

    /// The rows on the current page, as indices into `rows`.
    fn page_rows(&self) -> Range<usize> {
        page_rows(self.rows.len(), self.page, self.layout.page_size)
    }

    /// The row shown at `row_ix` of the current page.
    fn row(&self, row_ix: usize) -> Option<&ItemRow> {
        self.rows.get(self.page_rows().start + row_ix)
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
        self.page_rows().len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        self.columns.get(col_ix).cloned().unwrap_or_default()
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        _sort: ColumnSort,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let Some(&column) = self.layout.visible.get(col_ix) else {
            return;
        };
        self.layout.sort = next_sort(self.layout.sort, column);
        self.page = 0;
        self.resort();
        self.app_state.read(cx).update_settings(SettingsPatch {
            item_table_sort: Some(self.layout.sort),
            ..SettingsPatch::default()
        });
        // The table has already marked the header with its own next sort;
        // show this one.
        let table = cx.entity();
        cx.defer(move |cx| {
            table.update(cx, |table, cx| {
                table.refresh(cx);
                cx.notify();
            });
        });
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _cx: &App) -> Option<SharedString> {
        let row = self.row(row_ix)?;
        let text = match *self.layout.visible.get(col_ix)? {
            ItemColumn::Icon => String::new(),
            ItemColumn::Name => row.name.clone(),
            ItemColumn::Tabs => row.tab_names(&self.tabs),
            ItemColumn::IlvlTier => {
                let v = row.tier.max(row.ilvl);
                if v > 0 { v.to_string() } else { String::new() }
            }
            ItemColumn::Corrupted => {
                if row.corrupted {
                    self.texts.yes.to_string()
                } else {
                    String::new()
                }
            }
            ItemColumn::Links => {
                if row.links > 0 {
                    row.links.to_string()
                } else {
                    self.texts.not_available.to_string()
                }
            }
            ItemColumn::Quality => {
                if row.quality > 0 {
                    format!("{}%", row.quality)
                } else {
                    String::new()
                }
            }
            ItemColumn::Level => {
                if row.level > 0 {
                    row.level.to_string()
                } else {
                    String::new()
                }
            }
            ItemColumn::Quantity => row.quantity.to_string(),
            ItemColumn::Trend => row
                .trend
                .as_ref()
                .map(|t| format!("{:.2} %", t.change))
                .unwrap_or_default(),
            ItemColumn::Price => self.format_amount(row.price),
            ItemColumn::Total => self.format_amount(row.total),
            ItemColumn::Cumulative => self.format_amount(
                self.cumulative
                    .get(self.page_rows().start + row_ix)
                    .copied()
                    .unwrap_or_default(),
            ),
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
        let Some(&column) = self.layout.visible.get(col_ix) else {
            return div().into_any_element();
        };
        if column == ItemColumn::Icon {
            let (rarity, icon_url) = self
                .row(row_ix)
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
        if column == ItemColumn::Name {
            let (rarity, ninja_url) = self
                .row(row_ix)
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
        if column == ItemColumn::Trend {
            let (pts, color, data) = self
                .row(row_ix)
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
        let tip_val = match column {
            ItemColumn::Price => self.row(row_ix).map(|r| r.price).filter(|&v| v > 0.0),
            ItemColumn::Total => self.row(row_ix).map(|r| r.total).filter(|&v| v > 0.0),
            _ => None,
        };
        let cell = div()
            .size_full()
            .flex()
            .items_center()
            .when(right_aligned(column), |el| el.justify_end())
            .overflow_hidden()
            .child(text);
        if let Some(chaos) = tip_val {
            cell.id((
                "item-val-tip",
                row_ix * 2 + usize::from(column == ItemColumn::Total),
            ))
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

/// The Net worth page.
pub struct DashboardView {
    app_state: Entity<AppState>,
    search_input: Entity<InputState>,
    table_state: Entity<TableState<ItemTableDelegate>>,
    smooth_scroll: SmoothScroll,
    selected_tab_idx: usize,
    comparison_mode: bool,
    excluded_tabs: HashSet<u32>,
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
        let (search_placeholder, texts, layout) = {
            let state = app_state.read(cx);
            (
                state.locale.key(MessageKey::ItemTableSearch),
                TableTexts::new(&state.locale, state.ui.slices.settings.currency),
                TableLayout::new(&state.ui.slices.settings, TableMode::Latest),
            )
        };
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder(search_placeholder));
        let delegate = ItemTableDelegate::new(app_state.clone(), texts, layout);
        let table_state = cx.new(|cx| TableState::new(delegate, window, cx).col_selectable(false));

        let sub_state = cx.observe(&app_state, |this, _, cx| {
            this.sync_table(cx);
            cx.notify();
        });
        let sub_input = cx.subscribe(&search_input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.show_first_page(cx);
            }
        });
        let sub_table = cx.subscribe(&table_state, |this, _, event: &TableEvent, cx| {
            if let TableEvent::ColumnWidthsChanged(widths) = event {
                this.save_column_widths(widths, cx);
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
            last_table_width: 0.0,
            last_ui_scale: theme::ui_scale_pct(),
            _subscriptions: vec![sub_state, sub_input, sub_table],
        };
        this.sync_table(cx);
        this
    }

    /// What the item table shows now.
    fn table_mode(&self, state: &AppState) -> TableMode {
        TableMode::new(self.comparison_mode, state.ui.slices.items.group_combined)
    }

    fn sync_table(&mut self, cx: &mut Context<Self>) {
        let filter_text = self.search_input.read(cx).value().to_string();
        let (rows, tabs, currency, texts, prices, layout) = {
            let state = self.app_state.read(cx);
            let mode = self.table_mode(state);
            let source = if mode == TableMode::Comparison {
                &state.ui.slices.items.comparison_rows
            } else {
                &state.ui.slices.items.rows
            };
            let mut filtered = filter_rows(source, &state.ui.slices.items.tabs, &filter_text);
            if mode == TableMode::Latest && !self.excluded_tabs.is_empty() {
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
                TableLayout::new(&state.ui.slices.settings, mode),
            )
        };
        self.table_state.update(cx, |table, cx| {
            table
                .delegate_mut()
                .set_data(rows, tabs, currency, texts, prices, layout);
            table.refresh(cx);
        });
    }

    /// Shows page `page` of the item table, counted from 0.
    fn show_page(&mut self, page: usize, cx: &mut Context<Self>) {
        self.table_state.update(cx, |table, cx| {
            table.delegate_mut().page = page;
            table.refresh(cx);
            table.scroll_to_row(0, cx);
        });
        cx.notify();
    }

    /// Refilters the rows and shows their first page.
    fn show_first_page(&mut self, cx: &mut Context<Self>) {
        self.sync_table(cx);
        self.show_page(0, cx);
    }

    /// Remembers the width of each column the user resized.
    fn save_column_widths(&mut self, widths: &[Pixels], cx: &mut Context<Self>) {
        let resized = self.table_state.update(cx, |table, cx| {
            let delegate = table.delegate_mut();
            let mut changed = false;
            for ((col, column), width) in delegate
                .layout
                .visible
                .iter()
                .zip(&delegate.columns)
                .zip(widths)
            {
                if column.width != *width {
                    let width = theme::unscaled(*width).round() as u32;
                    delegate.layout.widths.insert(*col, width);
                    changed = true;
                }
            }
            if !changed {
                return None;
            }
            delegate.build_columns();
            let resized = delegate.layout.widths.clone();
            table.refresh(cx);
            Some(resized)
        });
        if let Some(resized) = resized {
            self.app_state.read(cx).update_settings(SettingsPatch {
                item_table_column_widths: Some(resized),
                ..SettingsPatch::default()
            });
            cx.notify();
        }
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
        let (row_count, subtotal_chaos, row_keys, tabs, texts, visible) = {
            let table = self.table_state.read(cx);
            let del = table.delegate();
            (
                del.rows.len(),
                del.subtotal_chaos(),
                del.row_keys(),
                del.tabs.clone(),
                del.texts.clone(),
                del.layout.visible.clone(),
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
        let mode = self.table_mode(state);
        // Comparison has no column choice or export; only the latest
        // Snapshot's items have tabs to filter by.
        let columns_disabled = mode == TableMode::Comparison;
        let filter_disabled = mode != TableMode::Latest;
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
        let export_disabled = row_keys.is_empty() || mode == TableMode::Comparison;
        let items_open = snap.items_open;
        let comparison = self.comparison_mode;
        let excluded_tabs = self.excluded_tabs.clone();
        let view_filter = cx.entity();
        let settings = &state.ui.slices.settings;
        let active_preset = settings.item_table_active_preset.clone();
        let presets: Vec<(String, String)> = settings
            .item_table_presets
            .iter()
            .map(|p| (p.name.clone(), preset_label(locale, &p.name)))
            .collect();
        let hidden = hidden_columns(settings).to_vec();
        let shown_count = ItemColumn::ALL
            .iter()
            .filter(|c| !hidden.contains(c))
            .count();
        let preset_title = locale.key(MessageKey::ItemTableColumnPreset);
        let columns_title = locale.key(MessageKey::ItemTableVisibleColumns);
        let columns_state = self.app_state.clone();
        let column_texts = texts.clone();

        let columns_trigger = Button::new("edit-columns-btn")
            .small()
            .icon(IconName::Columns3)
            .label(edit_columns_label);
        let columns_control = if columns_disabled {
            columns_trigger.outline().disabled(true).into_any_element()
        } else {
            Popover::new("edit-columns-pop")
                .anchor(Anchor::TopRight)
                .trigger(columns_trigger.primary())
                .content(move |_, _, _| {
                    let mut preset_buttons = h_flex().flex_wrap().gap_1();
                    for (ix, (name, label)) in presets.iter().enumerate() {
                        let state = columns_state.clone();
                        let chosen = name.clone();
                        let btn = Button::new(("col-preset", ix))
                            .xsmall()
                            .label(label.clone())
                            .on_click(move |_, _, cx| {
                                state.read(cx).update_settings(SettingsPatch {
                                    item_table_active_preset: Some(chosen.clone()),
                                    ..SettingsPatch::default()
                                });
                            });
                        preset_buttons = preset_buttons.child(if *name == active_preset {
                            btn.primary()
                        } else {
                            btn.ghost()
                        });
                    }
                    let mut list = v_flex().gap_2();
                    for col in ItemColumn::ALL {
                        let shown = !hidden.contains(&col);
                        let state = columns_state.clone();
                        list = list.child(
                            Checkbox::new(("col-vis", col as usize))
                                .label(column_texts.header(col))
                                .checked(shown)
                                .disabled(shown && shown_count == 1)
                                .on_change(move |_, _, cx| {
                                    let state = state.read(cx);
                                    if let Some(presets) =
                                        toggle_column(&state.ui.slices.settings, col)
                                    {
                                        state.update_settings(SettingsPatch {
                                            item_table_presets: Some(presets),
                                            ..SettingsPatch::default()
                                        });
                                    }
                                }),
                        );
                    }
                    v_flex()
                        .w(ui_px(320.))
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_secondary())
                                .child(preset_title.clone()),
                        )
                        .child(preset_buttons)
                        .child(
                            div()
                                .pt_2()
                                .text_xs()
                                .text_color(theme::text_secondary())
                                .child(columns_title.clone()),
                        )
                        .child(list)
                })
                .into_any_element()
        };

        let filter_trigger = Button::new("create-filter-btn")
            .small()
            .icon(IconName::ListFilter)
            .label(create_filter_label);
        let filter_control = if filter_disabled {
            filter_trigger.outline().disabled(true).into_any_element()
        } else {
            Popover::new("create-filter-pop")
                .anchor(Anchor::TopRight)
                .trigger(filter_trigger.primary())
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
                                            this.show_first_page(cx);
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
                })
                .into_any_element()
        };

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
                                                            this.show_first_page(cx);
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
                                                            this.show_first_page(cx);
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
                                        .child(columns_control)
                                        .child(filter_control)
                                        .child({
                                            let btn = Button::new("export-csv")
                                                .small()
                                                .icon(IconName::Download)
                                                .label(export_label)
                                                .disabled(export_disabled)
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
                            let mut header_row = h_flex()
                                .px_3()
                                .py_2()
                                .border_b_1()
                                .border_color(theme::border_subtle())
                                .text_xs()
                                .font_semibold()
                                .text_color(theme::text_secondary());
                            for col in visible {
                                header_row = header_row.child(
                                    div()
                                        .flex_1()
                                        .when(right_aligned(col), |d| d.text_right())
                                        .child(texts.header(col)),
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
                            v_flex()
                                .flex_1()
                                .min_h_0()
                                .child(
                                    div()
                                        .relative()
                                        .flex_1()
                                        .min_h(ui_px(240.))
                                        .w_full()
                                        .border_t_1()
                                        .border_color(theme::border_subtle())
                                        .child(smooth_scroll_layer(
                                            self.smooth_scroll.clone(),
                                            self.table_state
                                                .read(cx)
                                                .vertical_scroll_handle
                                                .clone(),
                                        ))
                                        .text_sm()
                                        .child(
                                            DataTable::new(&self.table_state)
                                                .with_size(Size::Size(ui_px(32.)))
                                                .stripe(true)
                                                .bordered(false),
                                        ),
                                )
                                .child(self.render_pager(cx))
                                .into_any_element()
                        }),
                )
            })
    }

    /// Rows per page, the rows shown and page navigation, below the table.
    fn render_pager(&self, cx: &Context<Self>) -> gpui_kit::Div {
        let (rows, page, page_size) = {
            let del = self.table_state.read(cx).delegate();
            (del.rows.len(), del.page, del.layout.page_size)
        };
        let last_page = page_count(rows, page_size) - 1;
        let shown = page_rows(rows, page, page_size);
        let count = |n: usize| u64::try_from(n).unwrap_or(u64::MAX);
        let locale = &self.app_state.read(cx).locale;
        let range_text = locale.text(
            &Message::new(MessageKey::ItemTablePage)
                .arg("from", count(shown.start + 1))
                .arg("to", count(shown.end))
                .arg("count", count(rows)),
        );
        let nav = [
            (
                "page-first",
                IconName::ChevronFirst,
                MessageKey::ItemTableFirstPage,
                0,
                page == 0,
            ),
            (
                "page-previous",
                IconName::ChevronLeft,
                MessageKey::ItemTablePreviousPage,
                page.saturating_sub(1),
                page == 0,
            ),
            (
                "page-next",
                IconName::ChevronRight,
                MessageKey::ItemTableNextPage,
                (page + 1).min(last_page),
                page == last_page,
            ),
            (
                "page-last",
                IconName::ChevronLast,
                MessageKey::ItemTableLastPage,
                last_page,
                page == last_page,
            ),
        ]
        .map(|(id, icon, tooltip, target, disabled)| {
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(icon)
                .tooltip(locale.key(tooltip))
                .disabled(disabled)
                .on_click(cx.listener(move |this, _, _, cx| this.show_page(target, cx)))
        });
        let mut sizes = h_flex().gap_1().items_center();
        for size in ITEM_TABLE_PAGE_SIZES {
            let btn = Button::new(("page-size", size as usize))
                .xsmall()
                .label(size.to_string())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.app_state.read(cx).update_settings(SettingsPatch {
                        item_table_page_size: Some(size),
                        ..SettingsPatch::default()
                    });
                    this.show_page(0, cx);
                }));
            sizes = sizes.child(if size == page_size {
                btn.primary()
            } else {
                btn.ghost()
            });
        }
        h_flex()
            .px_4()
            .py_1()
            .gap_4()
            .justify_end()
            .items_center()
            .border_t_1()
            .border_color(theme::border_subtle())
            .text_xs()
            .text_color(theme::text_secondary())
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(locale.key(MessageKey::ItemTableRowsPerPage))
                    .child(sizes),
            )
            .child(range_text)
            .child(h_flex().gap_1().children(nav))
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

        sort_rows(
            &mut filtered,
            &tabs,
            ItemTableSort {
                column: ItemColumn::Total,
                descending: true,
            },
        );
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
        let cols = visible_columns(&Settings::default(), TableMode::Latest);
        let wide = compute_column_widths(&cols, &BTreeMap::new(), 1600.0);
        let wide_sum: f32 = wide.iter().map(|(_, w)| *w).sum();
        assert!((wide_sum - 1600.0).abs() < 0.01);

        let narrow = compute_column_widths(&cols, &BTreeMap::new(), 600.0);
        for (col, w) in narrow {
            assert!(w >= col_spec(col).1);
        }
    }

    #[test]
    fn f11_a_resized_column_keeps_its_width_and_the_rest_fill_the_table() {
        let cols = visible_columns(&Settings::default(), TableMode::Latest);
        let resized = BTreeMap::from([(ItemColumn::Name, 400)]);
        let widths = compute_column_widths(&cols, &resized, 1600.0);
        assert_eq!(
            widths.iter().find(|(c, _)| *c == ItemColumn::Name),
            Some(&(ItemColumn::Name, 400.0))
        );
        let sum: f32 = widths.iter().map(|(_, w)| *w).sum();
        assert!((sum - 1600.0).abs() < 0.01);
    }

    #[test]
    fn f11_visible_columns_follow_the_active_preset() {
        use ItemColumn::*;
        let mut settings = Settings::default();
        assert_eq!(
            visible_columns(&settings, TableMode::Latest),
            [
                Icon, Name, Tabs, Links, Quantity, Trend, Price, Total, Cumulative
            ]
        );

        settings.item_table_active_preset = "catalysts".to_owned();
        assert_eq!(
            visible_columns(&settings, TableMode::Latest),
            [
                Icon, Name, Tabs, Corrupted, Links, Quality, Level, Trend, Total, Cumulative
            ]
        );
        assert_eq!(
            visible_columns(&settings, TableMode::Comparison),
            [Icon, Name, Corrupted, Links, Quality, Level, Trend, Total]
        );
    }

    #[test]
    fn f11_a_group_table_leaves_out_tabs_whatever_the_preset() {
        let mut settings = Settings::default();
        for preset in settings.item_table_presets.clone() {
            settings.item_table_active_preset = preset.name;
            let latest = visible_columns(&settings, TableMode::Latest);
            let group = visible_columns(&settings, TableMode::Group);
            assert!(!group.contains(&ItemColumn::Tabs));
            let expected: Vec<_> = latest
                .into_iter()
                .filter(|c| *c != ItemColumn::Tabs)
                .collect();
            assert_eq!(group, expected);
        }
        // An unknown preset hides nothing; the Group still leaves out Tabs.
        settings.item_table_active_preset = "none".to_owned();
        assert_eq!(
            visible_columns(&settings, TableMode::Group).len(),
            ItemColumn::ALL.len() - 1
        );
    }

    #[test]
    fn f11_toggling_a_column_changes_the_active_preset_and_keeps_one_column() {
        let mut settings = Settings {
            item_table_active_preset: "breachstones".to_owned(),
            ..Settings::default()
        };
        let presets = toggle_column(&settings, ItemColumn::Quality).unwrap();
        assert_eq!(
            presets[1].hidden_columns,
            [ItemColumn::Corrupted, ItemColumn::IlvlTier]
        );
        assert_eq!(presets[0], settings.item_table_presets[0]);
        settings.item_table_presets = presets;
        let presets = toggle_column(&settings, ItemColumn::Quality).unwrap();
        assert!(presets[1].hidden_columns.contains(&ItemColumn::Quality));

        settings.item_table_presets[1].hidden_columns = ItemColumn::ALL[1..].to_vec();
        assert_eq!(toggle_column(&settings, ItemColumn::Icon), None);
        assert!(toggle_column(&settings, ItemColumn::Name).is_some());
    }

    #[test]
    fn f11_header_clicks_toggle_the_sort_without_an_unsorted_state() {
        let sort = next_sort(ItemTableSort::default(), ItemColumn::Name);
        assert_eq!(sort.column, ItemColumn::Name);
        assert!(!sort.descending);
        let sort = next_sort(sort, ItemColumn::Name);
        assert!(sort.descending);
        let sort = next_sort(sort, ItemColumn::Name);
        assert_eq!(sort.column, ItemColumn::Name);
        assert!(!sort.descending);
    }

    #[test]
    fn f11_pages_hold_page_size_rows() {
        assert_eq!(page_count(0, 25), 1);
        assert_eq!(page_count(51, 25), 3);
        assert_eq!(page_rows(51, 0, 25), 0..25);
        assert_eq!(page_rows(51, 2, 25), 50..51);
        assert_eq!(page_rows(51, 3, 25), 51..51);
        assert_eq!(page_rows(0, 0, 5), 0..0);
    }

    #[test]
    fn f11_every_legacy_preset_has_a_name_in_the_locale() {
        let locale = Locale::english();
        for preset in ColumnPreset::legacy() {
            assert_ne!(preset_label(&locale, &preset.name), preset.name);
        }
    }
}
