//! The Net worth item table: filtering, sorting, columns and pages (F11),
//! and the table delegate.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use exilence_core::links;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::table::{Column, TableDelegate, TableState};
use gpui_kit::component::{Icon, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Context, Entity, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, img,
    rgba,
};
use ipc::command::SettingsPatch;
use ipc::currency::{self, NumberFormat};
use ipc::slices::{
    ColumnPreset, Currency, ItemColumn, ItemRow, ItemTab, ItemTableSort, Prices, Settings,
};
use ipc::{Locale, Message, MessageKey};
use regex::{Regex, RegexBuilder};

use crate::icons::Material;
use crate::state::AppState;
use crate::theme::{self, ui_px};

use super::sparkline::{currency_tooltip, sparkline_with_tooltip, trend_sparkline_data};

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
pub(super) fn hidden_columns(settings: &Settings) -> &[ItemColumn] {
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
    pub(super) fn new(comparison: bool, group: bool) -> Self {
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

/// How the item table shows a column.
pub(super) struct ColumnSpec {
    /// The column's id in the table.
    id: &'static str,
    /// Its header; `{ $unit }` is the display currency.
    title: MessageKey,
    /// Width and minimum width, in pixels at 100 % UI scale, while the user
    /// has not resized the column.
    width: f32,
    min_width: f32,
    pub(super) right_aligned: bool,
    sortable: bool,
}

pub(super) const fn column_spec(col: ItemColumn) -> ColumnSpec {
    use ItemColumn as C;
    use MessageKey as K;
    let (id, title, width, min_width) = match col {
        C::Icon => ("icon", K::ItemTableIcon, 80.0, 56.0),
        C::Name => ("name", K::ItemTableName, 220.0, 140.0),
        C::IlvlTier => ("ilvl", K::ItemTableIlvlTier, 80.0, 64.0),
        C::Tabs => ("tabs", K::ItemTableTabs, 140.0, 90.0),
        C::Corrupted => ("corrupted", K::ItemTableCorrupted, 88.0, 72.0),
        C::Links => ("links", K::ItemTableLinks, 96.0, 72.0),
        C::Quality => ("quality", K::ItemTableQuality, 70.0, 56.0),
        C::Level => ("level", K::ItemTableLevel, 70.0, 56.0),
        C::Quantity => ("qty", K::ItemTableQuantity, 110.0, 80.0),
        C::Trend => ("trend", K::ItemTableTrend, 260.0, 180.0),
        C::Price => ("price", K::ItemTablePriceUnit, 135.0, 96.0),
        C::Total => ("total", K::ItemTableTotalUnit, 145.0, 104.0),
        C::Cumulative => ("cumulative", K::ItemTableCumulativeUnit, 145.0, 104.0),
    };
    ColumnSpec {
        id,
        title,
        width,
        min_width,
        right_aligned: !matches!(col, C::Icon | C::Name | C::Tabs | C::Corrupted | C::Links),
        sortable: !matches!(col, C::Icon | C::Cumulative),
    }
}

/// The preset's name in the locale: its `item-table-preset-*` message, or
/// the name itself for a preset the locale does not know.
pub(super) fn preset_label(locale: &Locale, name: &str) -> String {
    let id = format!("item-table-preset-{}", name.replace('_', "-"));
    MessageKey::ALL
        .iter()
        .find(|key| key.id() == id)
        .map_or_else(|| name.to_owned(), |key| locale.key(*key))
}

/// Item table text resolved from the locale: column headers and the cell
/// words.
#[derive(Clone)]
pub(super) struct TableTexts {
    headers: BTreeMap<ItemColumn, SharedString>,
    yes: SharedString,
    not_available: SharedString,
    /// For the trend sparklines' tooltips.
    locale: Arc<Locale>,
}

impl TableTexts {
    pub(super) fn new(locale: &Arc<Locale>, curr: Currency) -> Self {
        let unit = locale.key(currency::short(curr));
        Self {
            headers: ItemColumn::ALL
                .into_iter()
                .map(|col| {
                    let title = Message::new(column_spec(col).title).arg("unit", unit.as_str());
                    (col, locale.text(&title).into())
                })
                .collect(),
            yes: locale.key(MessageKey::ItemTableYes).into(),
            not_available: locale.key(MessageKey::ItemTableNotAvailable).into(),
            locale: Arc::clone(locale),
        }
    }

    pub(super) fn header(&self, col: ItemColumn) -> SharedString {
        self.headers[&col].clone()
    }
}

/// Column widths for a table `table_width` wide: a resized column keeps its
/// remembered width, the others share the rest in proportion to their
/// default widths, down to their minimums.
fn compute_column_widths(
    visible: &[ItemColumn],
    resized: &BTreeMap<ItemColumn, u32>,
    table_width: f32,
) -> Vec<(ItemColumn, f32)> {
    let fixed = |col: &ItemColumn| {
        resized
            .get(col)
            .map(|&w| (w as f32).max(column_spec(*col).min_width))
    };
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
                    .map_or(column_spec(*col).width, |(_, w)| *w)
            });
            (*col, width)
        })
        .collect()
}

/// Widths of `cols` filling `width`, scaled from their default widths and
/// never below their minimums.
fn fill_widths(cols: &[ItemColumn], width: f32) -> Vec<(ItemColumn, f32)> {
    let total_base: f32 = cols.iter().map(|c| column_spec(*c).width).sum();
    let total_min: f32 = cols.iter().map(|c| column_spec(*c).min_width).sum();
    let target = width.max(total_min);

    let mut widths: Vec<(ItemColumn, f32)> = if target >= total_base {
        let scale = target / total_base;
        cols.iter()
            .map(|c| {
                let ColumnSpec {
                    width: base,
                    min_width: min,
                    ..
                } = column_spec(*c);
                (*c, (base * scale).round().max(min))
            })
            .collect()
    } else {
        let shrink_room = (total_base - total_min).max(1.0);
        let ratio = ((target - total_min) / shrink_room).clamp(0.0, 1.0);
        cols.iter()
            .map(|c| {
                let ColumnSpec {
                    width: base,
                    min_width: min,
                    ..
                } = column_spec(*c);
                (*c, (min + (base - min) * ratio).round().max(min))
            })
            .collect()
    };

    let sum: f32 = widths.iter().map(|(_, w)| *w).sum();
    if let Some(last) = widths.last_mut() {
        last.1 = (last.1 + (target - sum)).max(column_spec(last.0).min_width);
    }
    widths
}

/// The item table's layout from the `Settings` slice.
pub(super) struct TableLayout {
    pub(super) visible: Vec<ItemColumn>,
    sort: ItemTableSort,
    pub(super) widths: BTreeMap<ItemColumn, u32>,
    pub(super) page_size: u32,
}

impl TableLayout {
    pub(super) fn new(settings: &Settings, mode: TableMode) -> Self {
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
    pub(super) rows: Vec<ItemRow>,
    pub(super) tabs: Vec<ItemTab>,
    cumulative: Vec<f64>,
    currency: Currency,
    pub(super) texts: TableTexts,
    prices: Prices,
    pub(super) layout: TableLayout,
    /// Counted from 0.
    pub(super) page: usize,
    pub(super) columns: Vec<Column>,
    table_width: f32,
}

impl ItemTableDelegate {
    pub(super) fn new(app_state: Entity<AppState>, texts: TableTexts, layout: TableLayout) -> Self {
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

    pub(super) fn build_columns(&mut self) {
        self.columns =
            compute_column_widths(&self.layout.visible, &self.layout.widths, self.table_width)
                .into_iter()
                .map(|(col, width)| {
                    let spec = column_spec(col);
                    Column::new(spec.id, self.texts.header(col))
                        .width(ui_px(width))
                        .min_width(ui_px(spec.min_width))
                        .when(spec.right_aligned, Column::text_right)
                })
                .collect();
    }

    /// Sorts by the column at `col_ix` after a click on its header.
    fn sort_by(&mut self, col_ix: usize, cx: &App) {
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
    }

    pub(super) fn set_data(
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

    pub(super) fn set_table_width(&mut self, width: f32) {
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

    pub(super) fn row_keys(&self) -> Vec<String> {
        self.rows.iter().map(|r| r.key.clone()).collect()
    }

    pub(super) fn subtotal_chaos(&self) -> f64 {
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

    /// The header's name and legacy's sort arrow (MUI `TableSortLabel`):
    /// shown on the sorted column, at half strength on a hovered sortable
    /// one, its place kept either way. A click on a sortable header sorts by
    /// it.
    fn render_th(
        &mut self,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        const GROUP: &str = "item-th";
        let column = self.layout.visible.get(col_ix).copied();
        let spec = column.map(column_spec);
        let sortable = spec.as_ref().is_some_and(|spec| spec.sortable);
        let right_aligned = spec.as_ref().is_some_and(|spec| spec.right_aligned);
        let sort = self.layout.sort;
        let sorted = sortable && column == Some(sort.column);
        let arrow = if sorted && !sort.descending {
            Material::ArrowUpward
        } else {
            Material::ArrowDownward
        };
        h_flex()
            .id(("item-th", col_ix))
            .group(GROUP)
            .w_full()
            .min_w_0()
            .gap_1()
            .items_center()
            .when(right_aligned, |th| th.justify_end())
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(column.map(|c| self.texts.header(c)).unwrap_or_default()),
            )
            .when(sortable, |th| {
                th.child(
                    div()
                        .flex_none()
                        .when(!sorted, |a| {
                            a.opacity(0.).group_hover(GROUP, |s| s.opacity(0.5))
                        })
                        .child(Icon::new(arrow).size(ui_px(16.))),
                )
                .cursor_pointer()
                .on_click(cx.listener(move |table, _, _, cx| {
                    table.delegate_mut().sort_by(col_ix, cx);
                    table.refresh(cx);
                    cx.notify();
                }))
            })
            // A header that does not sort keeps a right-aligned name clear
            // of the arrows' place.
            .when(!sortable && right_aligned, |th| th.pr(ui_px(20.)))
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
                            .cursor_pointer()
                            .ghost()
                            .xsmall()
                            .icon(Material::Timeline)
                            .text_color(theme::primary_light())
                            .on_click(move |_, _, _| {
                                let _ = links::open(&url);
                            }),
                    )
                })
                .into_any_element();
        }
        if column == ItemColumn::Trend {
            let (pts, color, data) = self.row(row_ix).and_then(|r| r.trend.as_ref()).map_or_else(
                || (Vec::new(), theme::text_secondary(), None),
                |t| {
                    let pts: Vec<Option<f64>> =
                        t.points.iter().map(|p| p.map(|p| p.percent)).collect();
                    let color = if t.change > 0.0 {
                        theme::positive()
                    } else if t.change < 0.0 {
                        theme::negative()
                    } else {
                        theme::text_secondary()
                    };
                    let data = trend_sparkline_data(
                        t,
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
                    90.0,
                    25.0,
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
            .when(column_spec(column).right_aligned, |el| el.justify_end())
            .overflow_hidden()
            // Legacy's `text.disabled` for a value the item does not have.
            .when(text == self.texts.not_available, |el| {
                el.text_color(rgba(0xffffff80))
            })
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
    fn compute_column_widths_scales_wide_and_respects_minimums() {
        let cols = visible_columns(&Settings::default(), TableMode::Latest);
        let wide = compute_column_widths(&cols, &BTreeMap::new(), 1600.0);
        let wide_sum: f32 = wide.iter().map(|(_, w)| *w).sum();
        assert!((wide_sum - 1600.0).abs() < 0.01);

        let narrow = compute_column_widths(&cols, &BTreeMap::new(), 600.0);
        for (col, w) in narrow {
            assert!(w >= column_spec(col).min_width);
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
