//! Unified Net Worth view: 3 summary widgets, 7:5 collapsible charts, and collapsible item table.

use std::collections::HashSet;
use std::sync::Arc;

use chrono::{Local, TimeZone as _};
use exilence_core::{csv_export, links, net_worth};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::table::{DataTable, TableEvent, TableState};
use gpui_kit::component::{Icon, Sizable as _, Size, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, relative, rgba,
};
use ipc::command::SettingsPatch;
use ipc::currency;
use ipc::links as allowed_links;
use ipc::slices::{Currency, ITEM_TABLE_PAGE_SIZES, ItemColumn, Prices, TimeSpan};
use ipc::{Locale, Message, MessageKey};

use crate::core_call;
use crate::icons::Material;
use crate::smooth_scroll::{SmoothScroll, smooth_scroll_layer};
use crate::state::AppState;
use crate::theme::{self, ui_px};
use crate::views::charts::{TimeChart, ZoomKey};
use crate::views::tour::{self, TourStep};
use crate::views::widgets::PointerExt as _;

mod item_table;
pub(crate) mod sparkline;

use item_table::{
    ItemTableDelegate, TableLayout, TableMode, TableTexts, column_spec, filter_rows,
    hidden_columns, page_count, page_rows, preset_label, toggle_column,
};
use sparkline::{rgb_white, series_sparkline_data, sparkline_with_tooltip};

const SNAPSHOT_CAP: u32 = 1000;

const TIME_SPANS: [(TimeSpan, MessageKey); 4] = [
    (TimeSpan::Day, MessageKey::ChartTimeSpanDay),
    (TimeSpan::Week, MessageKey::ChartTimeSpanWeek),
    (TimeSpan::Month, MessageKey::ChartTimeSpanMonth),
    (TimeSpan::All, MessageKey::ChartTimeSpanAll),
];

/// The Net worth page.
pub struct DashboardView {
    app_state: Entity<AppState>,
    search_input: Entity<InputState>,
    table_state: Entity<TableState<ItemTableDelegate>>,
    nw_chart: Entity<TimeChart>,
    tab_chart: Entity<TimeChart>,
    smooth_scroll: SmoothScroll,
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
    in_group: bool,
    nw_chart_open: bool,
    tab_chart_open: bool,
    items_open: bool,
    time_span: TimeSpan,
    prices: Prices,
    prices_fetched_at: Option<i64>,
}

impl DashboardView {
    /// Creates a Net Worth view synced to `app_state`.
    pub fn new(app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (search_placeholder, texts, layout, nw_chart, tab_chart) = {
            let state = app_state.read(cx);
            let locale = &state.locale;
            let reset = || locale.key(MessageKey::ChartResetZoom);
            (
                locale.key(MessageKey::ItemTableSearch),
                TableTexts::new(locale, state.ui.slices.settings.currency),
                TableLayout::new(&state.ui.slices.settings, TableMode::Latest),
                TimeChart::net_worth(locale.key(MessageKey::ChartNetWorthEmpty), reset()),
                TimeChart::tabs(locale.key(MessageKey::ChartTabsEmpty), reset()),
            )
        };
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder(search_placeholder));
        let delegate = ItemTableDelegate::new(app_state.clone(), texts, layout);
        let table_state = cx.new(|cx| TableState::new(delegate, window, cx).col_selectable(false));

        let sub_state = cx.observe(&app_state, |this, _, cx| {
            this.sync_table(cx);
            this.sync_charts(cx);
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
            nw_chart: cx.new(|_| nw_chart),
            tab_chart: cx.new(|_| tab_chart),
            smooth_scroll: SmoothScroll::default(),
            comparison_mode: false,
            excluded_tabs: HashSet::new(),
            last_table_width: 0.0,
            last_ui_scale: theme::ui_scale_pct(),
            _subscriptions: vec![sub_state, sub_input, sub_table],
        };
        this.sync_table(cx);
        this.sync_charts(cx);
        this
    }

    /// Hands the charts their series when they changed, the currency the
    /// switch shows (chaos while it has no rate), and the time span and
    /// Group player selection that reset their zoom.
    fn sync_charts(&mut self, cx: &mut Context<Self>) {
        let (zoom_key, net_worth, tabs, rate, unit) = {
            let state = self.app_state.read(cx);
            let charts = &state.ui.slices.charts;
            let players = state
                .ui
                .slices
                .group
                .members
                .iter()
                .filter(|m| m.selected)
                .map(|m| m.account_name.clone())
                .collect();
            let changed = |chart: &Entity<TimeChart>, series: &[ipc::slices::Series]| {
                (chart.read(cx).series() != series).then(|| series.to_vec())
            };
            let chosen = state.ui.slices.settings.currency;
            let (rate, shown) = currency::rate(chosen, &state.ui.slices.prices)
                .map_or((1.0, Currency::Chaos), |rate| (rate, chosen));
            let zoom_key: ZoomKey = (charts.time_span, players);
            (
                zoom_key,
                changed(&self.nw_chart, &charts.net_worth),
                changed(&self.tab_chart, &charts.tabs),
                rate,
                SharedString::from(state.locale.key(currency::short(shown))),
            )
        };
        self.nw_chart.update(cx, |chart, cx| {
            chart.set_data(net_worth, zoom_key.clone(), rate, unit.clone(), cx)
        });
        self.tab_chart.update(cx, |chart, cx| {
            chart.set_data(tabs, zoom_key, rate, unit, cx)
        });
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
            in_group: nw.group_combined,
            nw_chart_open: s.net_worth_chart_open,
            tab_chart_open: s.tab_chart_open,
            items_open: s.items_open,
            time_span: state.ui.slices.charts.time_span,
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
            snap.sparkline.iter().copied().map(Some).collect(),
            90.0,
            25.0,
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
                                        Icon::new(Material::MonetizationOn)
                                            .size(ui_px(24.))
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
                                                widget_adornment(
                                                    "currency-switch",
                                                    Material::ChangeCircle,
                                                )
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
                                Icon::new(Material::TrendingUp)
                                    .size(ui_px(24.))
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
                                                    widget_adornment(
                                                        "reset-income",
                                                        Material::Cancel,
                                                    )
                                                    .on_click(move |_, _, cx| {
                                                        let core =
                                                            Arc::clone(&reset_state.read(cx).core);
                                                        core_call::fire(
                                                            &core,
                                                            "resetting the income",
                                                            |core| async move {
                                                                net_worth::reset_income(&core)
                                                                    .await;
                                                            },
                                                        );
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
                                Icon::new(Material::Update)
                                    .size(ui_px(24.))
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
        let (nw_title, tabs_title, span_labels) = {
            let locale = &self.app_state.read(cx).locale;
            (
                locale.key(MessageKey::ChartNetWorth).to_uppercase(),
                locale.key(MessageKey::ChartTabs).to_uppercase(),
                TIME_SPANS.map(|(span, key)| (span, locale.key(key))),
            )
        };

        // Legacy `ChartToolbox`: the time spans under the chart.
        let mut time_spans = h_flex().mt_2().justify_end().items_center();
        for (span, label) in span_labels {
            let state_handle = self.app_state.clone();
            let selected = span == snap.time_span;
            time_spans = time_spans.child(
                div()
                    .id(("nw-span", span as usize))
                    .px_3()
                    .py_1p5()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_xs()
                    .when(selected, |el| {
                        el.bg(rgba(0xffffff14)).text_color(rgb_white())
                    })
                    .when(!selected, |el| {
                        el.text_color(theme::text_secondary())
                            .hover(|s| s.bg(rgba(0xffffff0a)))
                    })
                    .child(label)
                    .on_click(move |_, _, cx| {
                        state_handle.read(cx).update_settings(SettingsPatch {
                            chart_time_span: Some(span),
                            ..SettingsPatch::default()
                        });
                    }),
            );
        }

        let stacked = avail_w < 900.0;
        let nw_card = v_flex()
            .when(stacked, |el| el.w_full())
            .when(!stacked, |el| el.w(relative(7.0 / 12.0)))
            .rounded_sm()
            .bg(theme::paper())
            .border_1()
            .border_color(theme::border_subtle())
            .child(
                section_header(
                    "toggle-nw-chart-hdr",
                    Material::ShowChart,
                    nw_title,
                    None,
                    nw_open,
                )
                .on_click(move |_, _, cx| {
                    toggle_nw_state.read(cx).update_settings(SettingsPatch {
                        net_worth_chart_open: Some(!nw_open),
                        ..SettingsPatch::default()
                    });
                }),
            )
            .when(nw_open, |card| {
                card.child(
                    div()
                        .px_3()
                        .pb_3()
                        .child(self.nw_chart.clone())
                        .child(time_spans),
                )
            });

        let tab_card = v_flex()
            .when(stacked, |el| el.w_full())
            .when(!stacked, |el| el.w(relative(5.0 / 12.0)))
            .rounded_sm()
            .bg(theme::paper())
            .border_1()
            .border_color(theme::border_subtle())
            .child(
                section_header(
                    "toggle-tab-chart-hdr",
                    Material::StackedLineChart,
                    tabs_title,
                    None,
                    tab_open,
                )
                .on_click(move |_, _, cx| {
                    toggle_tab_state.read(cx).update_settings(SettingsPatch {
                        tab_chart_open: Some(!tab_open),
                        ..SettingsPatch::default()
                    });
                }),
            )
            .when(tab_open, |card| {
                card.child(div().px_3().pb_3().child(self.tab_chart.clone()))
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
            .font_semibold()
            .cursor_pointer()
            .icon(Material::ViewColumn)
            .label(edit_columns_label);
        let columns_control = if columns_disabled {
            columns_trigger
                .outline()
                .disabled_or_pointer(true)
                .into_any_element()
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
                            .cursor_pointer()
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
                                .disabled_or_pointer(shown && shown_count == 1)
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
            .font_semibold()
            .cursor_pointer()
            .icon(Material::FilterList)
            .label(create_filter_label);
        let filter_control = if filter_disabled {
            filter_trigger
                .outline()
                .disabled_or_pointer(true)
                .into_any_element()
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
                                    .cursor_pointer()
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
                section_header(
                    "toggle-items-hdr",
                    Material::Update,
                    header_title,
                    fetched_label.map(|label| {
                        div()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .child(
                                Button::new("ninja-link")
                                    .cursor_pointer()
                                    .ghost()
                                    .xsmall()
                                    .label(label)
                                    .text_color(theme::text_secondary())
                                    .on_click(|_, _, _| {
                                        let _ = links::open(allowed_links::POE_NINJA);
                                    }),
                            )
                            .into_any_element()
                    }),
                    items_open,
                )
                .on_click(move |_, _, cx| {
                    toggle_items_state.read(cx).update_settings(SettingsPatch {
                        items_open: Some(!items_open),
                        ..SettingsPatch::default()
                    });
                }),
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
                                                        .cursor_pointer()
                                                        .with_size(Size::Size(ui_px(30.)))
                                                        .icon(Material::Update)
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
                                                        .cursor_pointer()
                                                        .with_size(Size::Size(ui_px(30.)))
                                                        .icon(Material::Compare)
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
                                                    .prefix(
                                                        Icon::new(Material::Search)
                                                            .size(ui_px(18.))
                                                            .text_color(theme::text_secondary()),
                                                    )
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
                                                .font_semibold()
                                                .icon(Material::GetApp)
                                                .label(export_label)
                                                .disabled_or_pointer(export_disabled)
                                                .on_click(move |_, _, cx| {
                                                    let core =
                                                        Arc::clone(&export_state.read(cx).core);
                                                    let keys = row_keys.clone();
                                                    core_call::fire(
                                                        &core,
                                                        "the CSV export",
                                                        |core| async move {
                                                            csv_export::export(&core, &keys).await
                                                        },
                                                    );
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
                                        .when(column_spec(col).right_aligned, |d| d.text_right())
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
                Material::FirstPage,
                MessageKey::ItemTableFirstPage,
                0,
                page == 0,
            ),
            (
                "page-previous",
                Material::ChevronLeft,
                MessageKey::ItemTablePreviousPage,
                page.saturating_sub(1),
                page == 0,
            ),
            (
                "page-next",
                Material::ChevronRight,
                MessageKey::ItemTableNextPage,
                (page + 1).min(last_page),
                page == last_page,
            ),
            (
                "page-last",
                Material::LastPage,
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
                .disabled_or_pointer(disabled)
                .on_click(cx.listener(move |this, _, _, cx| this.show_page(target, cx)))
        });
        let mut sizes = h_flex().gap_1().items_center();
        for size in ITEM_TABLE_PAGE_SIZES {
            let btn = Button::new(("page-size", size as usize))
                .cursor_pointer()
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

/// A round icon button beside a widget's value (legacy's adornments).
fn widget_adornment(id: &'static str, icon: Material) -> gpui_kit::Stateful<gpui_kit::Div> {
    div()
        .id(id)
        .flex_none()
        .p(ui_px(3.))
        .rounded_full()
        .cursor_pointer()
        .text_color(theme::primary_lighter())
        .hover(|s| s.bg(rgba(0xffffff14)))
        .child(Icon::new(icon).size(ui_px(24.)))
}

/// A collapsible section's header: its `icon` and `title`, `aside` before
/// the chevron at the right; a click on it toggles the section.
fn section_header(
    id: &'static str,
    icon: Material,
    title: String,
    aside: Option<gpui_kit::AnyElement>,
    open: bool,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    h_flex()
        .id(id)
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0xffffff0a)))
        .px_4()
        .py_2()
        .justify_between()
        .items_center()
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    Icon::new(icon)
                        .size(ui_px(18.))
                        .text_color(theme::text_secondary()),
                )
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(theme::text_secondary())
                        .child(title),
                ),
        )
        .child(
            h_flex().gap_2().items_center().children(aside).child(
                Icon::new(if open {
                    Material::ExpandLess
                } else {
                    Material::ExpandMore
                })
                .size(ui_px(20.))
                .text_color(theme::text_secondary()),
            ),
        )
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
