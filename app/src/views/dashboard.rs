//! Unified Net Worth view: 3 summary widgets, 7:5 collapsible charts, and collapsible item table.

use std::cmp::Ordering;
use std::ops::Range;
use std::sync::Arc;

use chrono::{Local, TimeZone as _};
use exilence_core::{csv_export, links, net_worth};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::chart::LineChart;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::table::{Column, ColumnSort, DataTable, TableDelegate, TableState};
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px, relative,
};
use ipc::command::SettingsPatch;
use ipc::currency::{self, NumberFormat};
use ipc::links as allowed_links;
use ipc::slices::{Currency, ItemRow, ItemTab, Prices, TimeSpan};
use regex::{Regex, RegexBuilder};

use crate::state::AppState;
use crate::theme;
use crate::views::charts::series_points;

const SNAPSHOT_CAP: u32 = 1000;

const TIME_SPANS: [(TimeSpan, &str); 4] = [
    (TimeSpan::Day, "24h"),
    (TimeSpan::Week, "7d"),
    (TimeSpan::Month, "30d"),
    (TimeSpan::All, "All"),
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
    Quantity,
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
                .then(|| RegexBuilder::new(&trimmed).case_insensitive(true).build().ok())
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
            SortCol::Quantity => a.quantity.cmp(&b.quantity),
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

/// Virtualized table delegate driving `gpui-kit`'s `DataTable`.
pub struct ItemTableDelegate {
    rows: Vec<ItemRow>,
    tabs: Vec<ItemTab>,
    cumulative: Vec<f64>,
    currency: Currency,
    prices: Prices,
    sort_col: SortCol,
    sort_desc: bool,
    columns: [Column; 6],
}

impl Default for ItemTableDelegate {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            tabs: Vec::new(),
            cumulative: Vec::new(),
            currency: Currency::Chaos,
            prices: Prices::default(),
            sort_col: SortCol::Total,
            sort_desc: true,
            columns: Self::build_columns(SortCol::Total, true),
        }
    }
}

impl ItemTableDelegate {
    fn build_columns(sort_col: SortCol, sort_desc: bool) -> [Column; 6] {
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
        [
            Column::new("name", "Name")
                .width(px(280.))
                .sort(sort_for(SortCol::Name)),
            Column::new("tabs", "Tabs")
                .width(px(160.))
                .sort(sort_for(SortCol::Tabs)),
            Column::new("qty", "Qty")
                .width(px(80.))
                .text_right()
                .sort(sort_for(SortCol::Quantity)),
            Column::new("price", "Price")
                .width(px(120.))
                .text_right()
                .sort(sort_for(SortCol::Price)),
            Column::new("total", "Total")
                .width(px(120.))
                .text_right()
                .sort(sort_for(SortCol::Total)),
            Column::new("cumulative", "Cumulative")
                .width(px(130.))
                .text_right(),
        ]
    }

    fn set_data(
        &mut self,
        rows: Vec<ItemRow>,
        tabs: Vec<ItemTab>,
        currency: Currency,
        prices: Prices,
    ) {
        self.rows = rows;
        self.tabs = tabs;
        self.currency = currency;
        self.prices = prices;
        self.resort();
    }

    fn resort(&mut self) {
        sort_rows(&mut self.rows, &self.tabs, self.sort_col, self.sort_desc);
        self.cumulative = cumulative_totals(&self.rows);
        self.columns = Self::build_columns(self.sort_col, self.sort_desc);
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
        let (col, desc) = match sort {
            ColumnSort::Default => (SortCol::Total, true),
            ColumnSort::Ascending => (col_for_ix(col_ix).unwrap_or(SortCol::Total), false),
            ColumnSort::Descending => (col_for_ix(col_ix).unwrap_or(SortCol::Total), true),
        };
        self.sort_col = col;
        self.sort_desc = desc;
        self.resort();
        cx.notify();
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _cx: &App) -> Option<SharedString> {
        let row = self.rows.get(row_ix)?;
        let text = match col_ix {
            0 => row.name.clone(),
            1 => row.tab_names(&self.tabs),
            2 => row.quantity.to_string(),
            3 => self.format_amount(row.price),
            4 => self.format_amount(row.total),
            5 => self.format_amount(self.cumulative.get(row_ix).copied().unwrap_or_default()),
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
        let text: SharedString = self
            .cell_label(row_ix, col_ix, cx)
            .unwrap_or_else(|| "".into());
        if col_ix == 0 {
            let rarity = self
                .rows
                .get(row_ix)
                .map(|r| theme::rarity_color(r.frame_type))
                .unwrap_or_else(|| theme::rarity_color(0));
            return h_flex()
                .size_full()
                .items_center()
                .gap_2()
                .overflow_hidden()
                .child(div().w(px(4.)).h_full().bg(rarity))
                .child(div().text_color(rarity).overflow_hidden().child(text))
                .into_any_element();
        }
        let right = col_ix >= 2;
        div()
            .size_full()
            .flex()
            .items_center()
            .when(right, |el| el.justify_end())
            .overflow_hidden()
            .child(text)
            .into_any_element()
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
        0 => Some(SortCol::Name),
        1 => Some(SortCol::Tabs),
        2 => Some(SortCol::Quantity),
        3 => Some(SortCol::Price),
        4 => Some(SortCol::Total),
        _ => None,
    }
}

/// Unified Net Worth view matching original `ui/src/main.rs::NetWorth`.
pub struct DashboardView {
    app_state: Entity<AppState>,
    search_input: Entity<InputState>,
    table_state: Entity<TableState<ItemTableDelegate>>,
    selected_tab_idx: usize,
    _subscriptions: Vec<Subscription>,
}

struct DashboardSnapshot {
    total_text: String,
    change_text: String,
    change_val: f64,
    income_text: String,
    snapshot_count: u32,
    last_snapshot_text: String,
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
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter items or regex..."));
        let table_state = cx.new(|cx| {
            TableState::new(ItemTableDelegate::default(), window, cx).col_selectable(false)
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
            selected_tab_idx: 0,
            _subscriptions: vec![sub_state, sub_input],
        };
        this.sync_table(cx);
        this
    }

    fn sync_table(&mut self, cx: &mut Context<Self>) {
        let filter_text = self.search_input.read(cx).value().to_string();
        let (rows, tabs, currency, prices) = {
            let state = self.app_state.read(cx);
            let filtered = filter_rows(
                &state.ui.slices.items.rows,
                &state.ui.slices.items.tabs,
                &filter_text,
            );
            (
                filtered,
                state.ui.slices.items.tabs.clone(),
                state.ui.slices.settings.currency,
                state.ui.slices.prices.clone(),
            )
        };
        self.table_state.update(cx, |table, cx| {
            table.delegate_mut().set_data(rows, tabs, currency, prices);
            table.refresh(cx);
        });
    }

    fn snapshot(&self, cx: &App) -> DashboardSnapshot {
        let state = self.app_state.read(cx);
        let nw = &state.ui.slices.net_worth;
        let s = &state.ui.slices.settings;
        let last_snapshot_text = nw
            .last_snapshot_at
            .and_then(|ms| Local.timestamp_millis_opt(ms).earliest())
            .map_or_else(
                || "No snapshots yet".to_owned(),
                |dt| dt.format("%H:%M:%S").to_string(),
            );
        DashboardSnapshot {
            total_text: state.format_currency(nw.total, false),
            change_text: state.format_currency(nw.change, true),
            change_val: nw.change,
            income_text: state.format_currency(nw.income, true),
            snapshot_count: nw.snapshot_count,
            last_snapshot_text,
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
        let currency_label = self
            .app_state
            .read(cx)
            .locale
            .key(currency::short(snap.currency_kind));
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

        h_flex()
            .gap_4()
            .child(
                widget_card(cx)
                    .child(
                        h_flex()
                            .h(px(43.))
                            .pb_2()
                            .justify_between()
                            .items_center()
                            .border_b_1()
                            .border_color(theme::widget_divider())
                            .child(div().text_sm().text_color(theme::text_secondary()).child("Total"))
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
                                        Button::new("currency-switch")
                                            .ghost()
                                            .xsmall()
                                            .label(currency_label)
                                            .text_color(theme::primary_lighter())
                                            .on_click(move |_, _, cx| {
                                                let next = currency::next(
                                                    currency_state.read(cx).ui.slices.settings.currency,
                                                );
                                                currency_state.read(cx).update_settings(SettingsPatch {
                                                    currency: Some(next),
                                                    ..SettingsPatch::default()
                                                });
                                            }),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .pt_2()
                            .justify_between()
                            .items_center()
                            .text_xs()
                            .child(div().text_color(theme::text_secondary()).child("Net worth"))
                            .child(div().font_semibold().text_color(change_color).child(snap.change_text.clone())),
                    ),
            )
            .child(
                widget_card(cx)
                    .child(
                        h_flex()
                            .h(px(43.))
                            .pb_2()
                            .justify_between()
                            .items_center()
                            .border_b_1()
                            .border_color(theme::widget_divider())
                            .child(div().text_sm().text_color(theme::text_secondary()).child("Rate"))
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_lg()
                                            .font_semibold()
                                            .text_color(theme::currency_gold())
                                            .child(snap.income_text.clone()),
                                    )
                                    .child(div().text_sm().text_color(theme::text_secondary()).child("/ hr"))
                                    .when(!snap.in_group, |row| {
                                        row.child(
                                            Button::new("reset-income")
                                                .ghost()
                                                .xsmall()
                                                .label("×")
                                                .text_color(theme::primary_lighter())
                                                .on_click(move |_, _, cx| {
                                                    let core = Arc::clone(&reset_state.read(cx).core);
                                                    core.spawn({
                                                        let core = Arc::clone(&core);
                                                        async move {
                                                            net_worth::reset_income(&core).await;
                                                        }
                                                    });
                                                }),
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
                            .child(div().text_color(theme::text_secondary()).child("Income"))
                            .child(div().text_color(rgb_white()).child("Based on current session")),
                    ),
            )
            .child(
                widget_card(cx)
                    .child(
                        h_flex()
                            .h(px(43.))
                            .pb_2()
                            .justify_between()
                            .items_center()
                            .border_b_1()
                            .border_color(theme::widget_divider())
                            .child(div().text_sm().text_color(theme::text_secondary()).child("Count"))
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
                            .child(div().text_color(theme::text_secondary()).child("Snapshots"))
                            .child(div().text_color(rgb_white()).child(snap.last_snapshot_text.clone())),
                    ),
            )
    }

    fn render_charts(&self, snap: &DashboardSnapshot, cx: &mut Context<Self>) -> gpui_kit::Div {
        let toggle_nw_state = self.app_state.clone();
        let toggle_tab_state = self.app_state.clone();
        let nw_open = snap.nw_chart_open;
        let tab_open = snap.tab_chart_open;

        let mut span_bar = h_flex().gap_1().items_center();
        for (span, label) in TIME_SPANS {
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

        let nw_chart_body = match snap.nw_series.first() {
            Some(series) if !series.points.is_empty() => {
                let points = series_points(series, snap.currency_kind, &snap.prices);
                div()
                    .h(px(220.))
                    .w_full()
                    .child(
                        LineChart::new(points)
                            .id("nw-line-chart")
                            .x(|p| p.label.clone())
                            .y(|p| p.value)
                            .stroke(theme::primary_light())
                            .linear()
                            .dot()
                            .name(series.name.clone()),
                    )
                    .into_any_element()
            }
            _ => empty_chart("No snapshot data in selected time span.", cx),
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
                let points = series_points(series, snap.currency_kind, &snap.prices);
                div()
                    .h(px(220.))
                    .w_full()
                    .child(
                        LineChart::new(points)
                            .id("tab-line-chart")
                            .x(|p| p.label.clone())
                            .y(|p| p.value)
                            .stroke(theme::currency_gold())
                            .linear()
                            .dot()
                            .name(series.name.clone()),
                    )
                    .into_any_element()
            }
            _ => empty_chart("No per-tab snapshot data yet.", cx),
        };

        h_flex()
            .gap_4()
            .items_start()
            .child(
                v_flex()
                    .w(relative(7.0 / 12.0))
                    .rounded_sm()
                    .bg(theme::paper())
                    .border_1()
                    .border_color(theme::border_subtle())
                    .child(
                        h_flex()
                            .px_4()
                            .py_2()
                            .justify_between()
                            .items_center()
                            .child(
                                Button::new("toggle-nw-chart")
                                    .ghost()
                                    .small()
                                    .label(if nw_open {
                                        "▾ Net worth chart"
                                    } else {
                                        "▸ Net worth chart"
                                    })
                                    .on_click(move |_, _, cx| {
                                        toggle_nw_state.read(cx).update_settings(SettingsPatch {
                                            net_worth_chart_open: Some(!nw_open),
                                            ..SettingsPatch::default()
                                        });
                                    }),
                            )
                            .child(span_bar),
                    )
                    .when(nw_open, |card| {
                        card.child(div().px_3().pb_3().child(nw_chart_body))
                    }),
            )
            .child(
                v_flex()
                    .w(relative(5.0 / 12.0))
                    .rounded_sm()
                    .bg(theme::paper())
                    .border_1()
                    .border_color(theme::border_subtle())
                    .child(
                        h_flex()
                            .px_4()
                            .py_2()
                            .justify_between()
                            .items_center()
                            .child(
                                Button::new("toggle-tab-chart")
                                    .ghost()
                                    .small()
                                    .label(if tab_open { "▾ Tab chart" } else { "▸ Tab chart" })
                                    .on_click(move |_, _, cx| {
                                        toggle_tab_state.read(cx).update_settings(SettingsPatch {
                                            tab_chart_open: Some(!tab_open),
                                            ..SettingsPatch::default()
                                        });
                                    }),
                            )
                            .child(tab_pills),
                    )
                    .when(tab_open, |card| {
                        card.child(div().px_3().pb_3().child(tab_chart_body))
                    }),
            )
    }

    fn render_items(&self, snap: &DashboardSnapshot, cx: &App) -> gpui_kit::Div {
        let (row_count, subtotal_chaos, row_keys) = {
            let table = self.table_state.read(cx);
            let del = table.delegate();
            (del.rows.len(), del.subtotal_chaos(), del.row_keys())
        };
        let subtotal_text = self.app_state.read(cx).format_currency(subtotal_chaos, false);
        let fetched_label = snap.prices_fetched_at.and_then(|ms| {
            Local
                .timestamp_millis_opt(ms)
                .earliest()
                .map(|dt| format!("Prices fetched from {} at {}", allowed_links::POE_NINJA, dt.format("%H:%M")))
        });
        let toggle_items_state = self.app_state.clone();
        let export_state = self.app_state.clone();
        let items_open = snap.items_open;

        v_flex()
            .rounded_sm()
            .bg(theme::paper())
            .border_1()
            .border_color(theme::border_subtle())
            .child(
                h_flex()
                    .px_4()
                    .py_2()
                    .justify_between()
                    .items_center()
                    .child(
                        Button::new("toggle-items")
                            .ghost()
                            .small()
                            .label(if items_open { "▾ Items" } else { "▸ Items" })
                            .on_click(move |_, _, cx| {
                                toggle_items_state.read(cx).update_settings(SettingsPatch {
                                    items_open: Some(!items_open),
                                    ..SettingsPatch::default()
                                });
                            }),
                    )
                    .when_some(fetched_label, |row, label| {
                        row.child(
                            Button::new("ninja-link")
                                .ghost()
                                .xsmall()
                                .label(label)
                                .text_color(theme::text_secondary())
                                .on_click(|_, _, _| {
                                    let _ = links::open(allowed_links::POE_NINJA);
                                }),
                        )
                    }),
            )
            .when(items_open, |section| {
                section.child(
                    v_flex()
                        .gap_3()
                        .px_4()
                        .pb_4()
                        .child(
                            h_flex()
                                .gap_3()
                                .items_center()
                                .justify_between()
                                .child(
                                    h_flex()
                                        .gap_3()
                                        .items_center()
                                        .child(
                                            div()
                                                .w(px(280.))
                                                .child(Input::new(&self.search_input).cleanable(true)),
                                        )
                                        .child(
                                            div()
                                                .text_sm()
                                                .text_color(theme::text_secondary())
                                                .child(format!("{row_count} items · {subtotal_text}")),
                                        ),
                                )
                                .child(
                                    Button::new("export-csv")
                                        .outline()
                                        .small()
                                        .label("Export CSV")
                                        .disabled(row_keys.is_empty())
                                        .on_click(move |_, _, cx| {
                                            let core = Arc::clone(&export_state.read(cx).core);
                                            let keys = row_keys.clone();
                                            core.spawn({
                                                let core = Arc::clone(&core);
                                                async move {
                                                    if let Err(error) = csv_export::export(&core, &keys).await {
                                                        log::warn!("CSV export failed: {error}");
                                                    }
                                                }
                                            });
                                        }),
                                ),
                        )
                        .child(
                            div().h(px(460.)).w_full().child(
                                DataTable::new(&self.table_state)
                                    .stripe(true)
                                    .bordered(true),
                            ),
                        ),
                )
            })
    }
}

impl Render for DashboardView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.snapshot(cx);
        if self.selected_tab_idx >= snap.tab_series.len() {
            self.selected_tab_idx = 0;
        }

        div()
            .id("net-worth-scroll")
            .size_full()
            .overflow_y_scroll()
            .bg(theme::background())
            .p_4()
            .child(
                v_flex()
                    .gap_4()
                    .child(self.render_widgets(&snap, cx))
                    .child(self.render_charts(&snap, cx))
                    .child(self.render_items(&snap, cx)),
            )
    }
}

fn widget_card(_cx: &App) -> gpui_kit::Div {
    v_flex()
        .flex_1()
        .h(px(100.))
        .p_4()
        .rounded_sm()
        .bg(theme::widget_bg())
        .border_1()
        .border_color(theme::border_subtle())
}

fn rgb_white() -> gpui_kit::Hsla {
    gpui_kit::rgb(0xffffff).into()
}

fn empty_chart(msg: &str, _cx: &App) -> gpui_kit::AnyElement {
    div()
        .h(px(220.))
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
}
