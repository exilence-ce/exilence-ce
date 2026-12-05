//! Prices view: inspect poe.ninja prices per league and set or clear custom chaos prices.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use exilence_core::prices;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::table::{
    Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, Size, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, AsyncApp, Context, Entity, InteractiveElement as _, IntoElement,
    ObjectFit, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, Subscription, WeakEntity, Window, div, img,
};
use ipc::command::{PriceKey, PriceTableRow};
use ipc::{Locale, Message, MessageKey};

use crate::smooth_scroll::{SmoothScroll, smooth_scroll_layer};
use crate::state::AppState;
use crate::theme::{self, ui_px};
use crate::views::dashboard::{currency_tooltip, sparkline_with_tooltip, trend_sparkline_data};

/// Filters `rows` by case-insensitive item name and optional custom-price presence.
pub fn filter_price_rows(
    rows: &[PriceTableRow],
    query: &str,
    custom_only: bool,
) -> Vec<PriceTableRow> {
    let needle = query.trim().to_lowercase();
    rows.iter()
        .filter(|row| {
            (!custom_only || row.custom_price.is_some())
                && (needle.is_empty() || row.key.name.to_lowercase().contains(&needle))
        })
        .cloned()
        .collect()
}

/// Parses and validates a custom chaos price (`>= 0.0`, finite).
pub fn parse_custom_price(text: &str) -> Result<f64, MessageKey> {
    let text = text.trim();
    if text.is_empty() {
        return Err(MessageKey::ErrorCustomPriceRequired);
    }
    let value = text
        .parse::<f64>()
        .map_err(|_| MessageKey::ErrorCustomPriceInvalid)?;
    if !value.is_finite() || value < 0.0 {
        return Err(MessageKey::ErrorCustomPriceInvalid);
    }
    Ok(value)
}

/// A column of the price table, in its default order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PriceColumn {
    Icon,
    Name,
    /// The poe.ninja price.
    Price,
    Custom,
    Trend,
}

/// How the price table shows a column.
struct PriceColumnSpec {
    /// The column's id in the table.
    id: &'static str,
    /// Its header; `{ $unit }` is chaos.
    title: MessageKey,
    /// Its share of the width beside the icon column. The icon column is
    /// [`ICON_WIDTH`] wide; Trend takes what the others leave.
    share: f32,
    right_aligned: bool,
    sortable: bool,
}

/// The icon column's width, in pixels at 100 % UI scale.
const ICON_WIDTH: f32 = 64.0;

impl PriceColumn {
    const ALL: [Self; 5] = [
        Self::Icon,
        Self::Name,
        Self::Price,
        Self::Custom,
        Self::Trend,
    ];

    const fn spec(self) -> PriceColumnSpec {
        let (id, title, share) = match self {
            Self::Icon => ("icon", MessageKey::CustomPricesIcon, 0.0),
            Self::Name => ("name", MessageKey::CustomPricesName, 0.38),
            Self::Price => ("ninja", MessageKey::CustomPricesNinjaColumn, 0.17),
            Self::Custom => ("custom", MessageKey::CustomPricesCustomColumn, 0.17),
            Self::Trend => ("trend", MessageKey::ItemTableTrend, 0.0),
        };
        PriceColumnSpec {
            id,
            title,
            share,
            right_aligned: !matches!(self, Self::Icon | Self::Name),
            sortable: !matches!(self, Self::Icon),
        }
    }
}

/// Sorts `rows` in place by `col` and direction. Icon, which cannot be
/// sorted by, keeps name order.
pub fn sort_price_rows(rows: &mut [PriceTableRow], col: PriceColumn, descending: bool) {
    rows.sort_by(|a, b| {
        let ord = match col {
            PriceColumn::Icon => Ordering::Equal,
            PriceColumn::Name => a.key.name.to_lowercase().cmp(&b.key.name.to_lowercase()),
            PriceColumn::Price => a.price.total_cmp(&b.price),
            PriceColumn::Custom => a
                .custom_price
                .unwrap_or(-1.0)
                .total_cmp(&b.custom_price.unwrap_or(-1.0)),
            PriceColumn::Trend => a
                .trend
                .as_ref()
                .map_or(f64::NEG_INFINITY, |t| t.change)
                .total_cmp(&b.trend.as_ref().map_or(f64::NEG_INFINITY, |t| t.change)),
        };
        let ord = if descending { ord.reverse() } else { ord };
        if ord == Ordering::Equal {
            a.key.name.cmp(&b.key.name)
        } else {
            ord
        }
    });
}

/// Virtualized table delegate for poe.ninja + custom prices.
pub struct PriceTableDelegate {
    rows: Vec<PriceTableRow>,
    divine_rate: Option<f64>,
    divine_icon: Option<String>,
    /// The columns in display order; the user may reorder them.
    order: Vec<PriceColumn>,
    columns: Vec<Column>,
    sort: Option<(PriceColumn, bool)>,
    table_width: f32,
    labels: BTreeMap<PriceColumn, SharedString>,
    /// For the trend sparklines' tooltips.
    locale: Arc<Locale>,
}

impl PriceTableDelegate {
    fn new(locale: Arc<Locale>) -> Self {
        let chaos = locale.key(MessageKey::CurrencyChaos);
        let labels = PriceColumn::ALL
            .into_iter()
            .map(|col| {
                let title = Message::new(col.spec().title).arg("unit", chaos.as_str());
                (col, locale.text(&title).into())
            })
            .collect();
        let order = PriceColumn::ALL.to_vec();
        let table_width = 820.0;
        let columns = Self::build_columns(&labels, None, &order, table_width);
        Self {
            rows: Vec::new(),
            divine_rate: None,
            divine_icon: None,
            order,
            columns,
            sort: None,
            table_width,
            labels,
            locale,
        }
    }

    fn build_columns(
        labels: &BTreeMap<PriceColumn, SharedString>,
        sort: Option<(PriceColumn, bool)>,
        order: &[PriceColumn],
        table_width: f32,
    ) -> Vec<Column> {
        let rest = (table_width - ICON_WIDTH).max(640.0);
        let shared = |col: PriceColumn| (rest * col.spec().share).round();
        let width = |col: PriceColumn| match col {
            PriceColumn::Icon => ICON_WIDTH,
            PriceColumn::Trend => rest - PriceColumn::ALL.into_iter().map(shared).sum::<f32>(),
            col => shared(col),
        };
        order
            .iter()
            .map(|&col| {
                let spec = col.spec();
                let column = Column::new(spec.id, labels[&col].clone())
                    .width(ui_px(width(col)))
                    .when(spec.right_aligned, Column::text_right);
                if !spec.sortable {
                    return column;
                }
                column.sort(match sort {
                    Some((sorted, true)) if sorted == col => ColumnSort::Descending,
                    Some((sorted, false)) if sorted == col => ColumnSort::Ascending,
                    _ => ColumnSort::Default,
                })
            })
            .collect()
    }

    fn set_data(
        &mut self,
        rows: Vec<PriceTableRow>,
        divine_rate: Option<f64>,
        divine_icon: Option<String>,
    ) {
        self.rows = rows;
        self.divine_rate = divine_rate;
        self.divine_icon = divine_icon;
        self.resort();
    }

    fn set_table_width(&mut self, width: f32) {
        self.table_width = width;
        self.columns = Self::build_columns(&self.labels, self.sort, &self.order, self.table_width);
    }

    fn resort(&mut self) {
        if let Some((col, desc)) = self.sort {
            sort_price_rows(&mut self.rows, col, desc);
        }
        self.columns = Self::build_columns(&self.labels, self.sort, &self.order, self.table_width);
    }
}

impl TableDelegate for PriceTableDelegate {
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
        let Some(&col) = self.order.get(col_ix).filter(|col| col.spec().sortable) else {
            return;
        };
        self.sort = match sort {
            ColumnSort::Default => None,
            ColumnSort::Ascending => Some((col, false)),
            ColumnSort::Descending => Some((col, true)),
        };
        self.resort();
        cx.notify();
    }

    fn move_column(
        &mut self,
        col_ix: usize,
        to_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        if col_ix < self.order.len() && to_ix < self.order.len() && col_ix != to_ix {
            let col = self.order.remove(col_ix);
            self.order.insert(to_ix, col);
            self.columns =
                Self::build_columns(&self.labels, self.sort, &self.order, self.table_width);
            cx.notify();
        }
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _cx: &App) -> Option<SharedString> {
        let row = self.rows.get(row_ix)?;
        let text = match *self.order.get(col_ix)? {
            PriceColumn::Icon => String::new(),
            PriceColumn::Name => row.key.name.clone(),
            PriceColumn::Price => format!("{:.2}", row.price),
            PriceColumn::Custom => row
                .custom_price
                .map_or_else(String::new, |v| format!("{v:.2}")),
            PriceColumn::Trend => row
                .trend
                .as_ref()
                .map_or_else(String::new, |t| format!("{:+.1}%", t.change)),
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
        let Some(&col) = self.order.get(col_ix) else {
            return div().into_any_element();
        };
        if col == PriceColumn::Icon {
            let (rarity, icon_url) = self
                .rows
                .get(row_ix)
                .map(|r| {
                    (
                        theme::rarity_color(r.key.frame_type.unwrap_or(0)),
                        r.key.icon.clone(),
                    )
                })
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
        if col == PriceColumn::Trend {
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
                            self.divine_rate,
                            self.divine_icon.clone(),
                            &self.locale,
                        );
                        (pts, color, data)
                    },
                );
            let spark_w =
                ((self.table_width - ICON_WIDTH).max(640.0) * 0.28 - 84.0).clamp(96.0, 180.0);
            return h_flex()
                .size_full()
                .items_center()
                .justify_between()
                .gap_2()
                .overflow_hidden()
                .child(sparkline_with_tooltip(
                    ("price-spark-tip", row_ix),
                    0x1_0000_0000_u64 | (row_ix as u64),
                    pts,
                    spark_w,
                    22.0,
                    data,
                ))
                .child(div().text_color(color).child(text))
                .into_any_element();
        }
        let tip_val = match col {
            PriceColumn::Price => self.rows.get(row_ix).map(|r| r.price).filter(|&v| v > 0.0),
            PriceColumn::Custom => self
                .rows
                .get(row_ix)
                .and_then(|r| r.custom_price)
                .filter(|&v| v > 0.0),
            _ => None,
        };
        let cell = div()
            .size_full()
            .flex()
            .items_center()
            .when(col.spec().right_aligned, |el| el.justify_end())
            .overflow_hidden()
            .child(text);
        if let Some(chaos) = tip_val {
            cell.id((
                "price-val-tip",
                row_ix * 2 + usize::from(col == PriceColumn::Custom),
            ))
            .tooltip(currency_tooltip(
                None,
                chaos,
                self.divine_rate,
                self.divine_icon.clone(),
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

/// Custom prices management view.
pub struct PricesView {
    app_state: Entity<AppState>,
    search_input: Entity<InputState>,
    custom_input: Entity<InputState>,
    table_state: Entity<TableState<PriceTableDelegate>>,
    smooth_scroll: SmoothScroll,
    selected_league: String,
    all_rows: Vec<PriceTableRow>,
    custom_only: bool,
    selected_key: Option<PriceKey>,
    pending_custom_text: Option<String>,
    loading: bool,
    saving: bool,
    last_table_width: f32,
    last_ui_scale: u32,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl PricesView {
    /// Creates `PricesView` and loads the active price league table.
    pub fn new(app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (locale, filter_placeholder, custom_placeholder) = {
            let locale = &app_state.read(cx).locale;
            (
                Arc::clone(locale),
                locale.key(MessageKey::CustomPricesFilter),
                locale.key(MessageKey::CustomPriceDialogPlaceholder),
            )
        };
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder(filter_placeholder));
        let custom_input = cx.new(|cx| InputState::new(window, cx).placeholder(custom_placeholder));
        let table_state = cx.new(|cx| {
            TableState::new(PriceTableDelegate::new(locale), window, cx).col_selectable(false)
        });

        let selected_league = default_price_league(app_state.read(cx));

        let sub_state = cx.observe(&app_state, |this, state, cx| {
            if this.selected_league.is_empty() {
                let candidate = default_price_league(state.read(cx));
                if !candidate.is_empty() {
                    this.selected_league = candidate;
                    this.load(cx);
                    return;
                }
            }
            cx.notify();
        });
        let sub_search = cx.subscribe(&search_input, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.sync_table(cx);
                cx.notify();
            }
        });
        let sub_table = cx.subscribe(&table_state, |this, table, ev: &TableEvent, cx| {
            if let TableEvent::SelectRow(ix) = ev
                && let Some(row) = table.read(cx).delegate().rows.get(*ix).cloned()
            {
                let value = row.custom_price.unwrap_or(row.price);
                this.selected_key = Some(row.key);
                this.pending_custom_text = Some(format!("{value:.2}"));
                this.error = None;
                cx.notify();
            }
        });

        let mut view = Self {
            app_state,
            search_input,
            custom_input,
            table_state,
            smooth_scroll: SmoothScroll::default(),
            selected_league,
            all_rows: Vec::new(),
            custom_only: false,
            selected_key: None,
            pending_custom_text: None,
            loading: false,
            saving: false,
            last_table_width: 0.0,
            last_ui_scale: theme::ui_scale_pct(),
            error: None,
            _subscriptions: vec![sub_state, sub_search, sub_table],
        };
        if !view.selected_league.is_empty() {
            view.load(cx);
        }
        view
    }

    fn sync_table(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().to_string();
        let filtered = filter_price_rows(&self.all_rows, &query, self.custom_only);
        let divine_rate = self
            .all_rows
            .iter()
            .find(|r| r.key.name == "Divine Orb")
            .map(|r| r.custom_price.unwrap_or(r.price))
            .or_else(|| self.app_state.read(cx).ui.slices.prices.divine_rate);
        let divine_icon = self
            .all_rows
            .iter()
            .find(|r| r.key.name == "Divine Orb")
            .map(|r| r.key.icon.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| self.app_state.read(cx).ui.slices.prices.divine_icon.clone());
        self.table_state.update(cx, |table, cx| {
            table
                .delegate_mut()
                .set_data(filtered, divine_rate, divine_icon);
            table.refresh(cx);
        });
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if self.selected_league.is_empty() {
            return;
        }
        self.loading = true;
        self.error = None;
        let league = self.selected_league.clone();
        let core = Arc::clone(&self.app_state.read(cx).core);
        let (tx, rx) = tokio::sync::oneshot::channel();
        core.spawn({
            let core = Arc::clone(&core);
            async move {
                let res = prices::price_table(&core, &league).await;
                let _ = tx.send(res);
            }
        });
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Ok(res) = rx.await else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                view.loading = false;
                match res {
                    Ok(rows) => {
                        view.all_rows = rows;
                        view.sync_table(cx);
                    }
                    Err(err) => {
                        view.error = Some(view.app_state.read(cx).locale.text(&err.message()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_custom(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.selected_key.clone() else {
            return;
        };
        let text = self.custom_input.read(cx).value().to_string();
        let value = match parse_custom_price(&text) {
            Ok(v) => v,
            Err(key) => {
                self.error = Some(self.app_state.read(cx).locale.key(key));
                cx.notify();
                return;
            }
        };
        self.saving = true;
        self.error = None;
        let league = self.selected_league.clone();
        let core = Arc::clone(&self.app_state.read(cx).core);
        let (tx, rx) = tokio::sync::oneshot::channel();
        core.spawn({
            let core = Arc::clone(&core);
            async move {
                let res = prices::set_custom_price(&core, &league, key, value).await;
                let _ = tx.send(res);
            }
        });
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Ok(res) = rx.await else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                view.saving = false;
                match res {
                    Ok(()) => view.load(cx),
                    Err(err) => {
                        view.error = Some(view.app_state.read(cx).locale.text(&err.message()));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn clear_custom(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.selected_key.clone() else {
            return;
        };
        self.saving = true;
        self.error = None;
        let league = self.selected_league.clone();
        let core = Arc::clone(&self.app_state.read(cx).core);
        let (tx, rx) = tokio::sync::oneshot::channel();
        core.spawn({
            let core = Arc::clone(&core);
            async move {
                let res = prices::remove_custom_price(&core, &league, key).await;
                let _ = tx.send(res);
            }
        });
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Ok(res) = rx.await else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                view.saving = false;
                match res {
                    Ok(()) => view.load(cx),
                    Err(err) => {
                        view.error = Some(view.app_state.read(cx).locale.text(&err.message()));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
}

fn default_price_league(state: &AppState) -> String {
    state
        .ui
        .slices
        .prices
        .price_league_id
        .clone()
        .or_else(|| state.ui.slices.profiles.price_leagues.first().cloned())
        .unwrap_or_default()
}

impl Render for PricesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(text) = self.pending_custom_text.take() {
            let input = self.custom_input.clone();
            window.defer(cx, move |window, cx| {
                input.update(cx, |state, cx| {
                    state.set_value(text, window, cx);
                });
            });
        }

        let (price_leagues, nav_open) = {
            let guard = self.app_state.read(cx);
            (
                guard.ui.slices.profiles.price_leagues.clone(),
                guard.ui.slices.settings.nav_drawer_open,
            )
        };
        let app_rail_w = if nav_open { 240.0 } else { 57.0 };
        let avail_w =
            (theme::unscaled(window.viewport_size().width) - app_rail_w - 220.0 - 64.0).max(700.0);
        let ui_scale = theme::ui_scale_pct();
        if (avail_w - self.last_table_width).abs() > 8.0 || ui_scale != self.last_ui_scale {
            self.last_table_width = avail_w;
            self.last_ui_scale = ui_scale;
            self.table_state.update(cx, |table, cx| {
                table.delegate_mut().set_table_width(avail_w);
                table.refresh(cx);
            });
        }
        let row_count = self.table_state.read(cx).delegate().rows.len();
        let (entries, refresh, custom_only, set_custom, clear_custom) = {
            let locale = &self.app_state.read(cx).locale;
            (
                locale.text(
                    &Message::new(MessageKey::CustomPricesEntries).arg("count", row_count as u64),
                ),
                locale.key(MessageKey::CustomPricesRefresh),
                locale.key(MessageKey::CustomPricesCustomOnly),
                locale.key(MessageKey::CustomPricesSet),
                locale.key(MessageKey::CustomPricesRemove),
            )
        };

        let mut league_pills = h_flex().gap_2().flex_wrap();
        for (idx, league) in price_leagues.iter().enumerate() {
            let active = self.selected_league == *league;
            let name = league.clone();
            let btn = Button::new(("price-league", idx))
                .small()
                .label(league.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected_league = name.clone();
                    this.selected_key = None;
                    this.load(cx);
                }));
            league_pills = league_pills.child(if active { btn.primary() } else { btn.outline() });
        }

        v_flex()
            .size_full()
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .flex_wrap()
                    .child(league_pills)
                    .child(
                        h_flex()
                            .gap_3()
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(entries),
                            )
                            .child(
                                Button::new("prices-refresh")
                                    .outline()
                                    .small()
                                    .icon(IconName::RefreshCw)
                                    .label(refresh)
                                    .disabled(self.loading || self.selected_league.is_empty())
                                    .loading(self.loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.load(cx);
                                    })),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(
                        div().w(ui_px(320.)).child(
                            Input::new(&self.search_input)
                                .cleanable(true)
                                .border_color(theme::widget_divider())
                                .when_some(theme::input_bg(), |el, bg| el.bg(bg)),
                        ),
                    )
                    .child(
                        Checkbox::new("prices-custom-only")
                            .label(custom_only)
                            .checked(self.custom_only)
                            .on_change(cx.listener(|this, checked, _, cx| {
                                this.custom_only = *checked;
                                this.sync_table(cx);
                                cx.notify();
                            })),
                    ),
            )
            .when_some(self.selected_key.clone(), |col, key| {
                col.child(
                    h_flex()
                        .gap_3()
                        .items_center()
                        .p_3()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().group_box)
                        .child(div().font_semibold().child(key.name))
                        .child(
                            div().w(ui_px(160.)).child(
                                Input::new(&self.custom_input)
                                    .border_color(theme::widget_divider())
                                    .when_some(theme::input_bg(), |el, bg| el.bg(bg)),
                            ),
                        )
                        .child(
                            Button::new("set-custom-price")
                                .primary()
                                .small()
                                .label(set_custom)
                                .disabled(self.saving)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.set_custom(cx);
                                })),
                        )
                        .child(
                            Button::new("clear-custom-price")
                                .outline()
                                .small()
                                .label(clear_custom)
                                .disabled(self.saving)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_custom(cx);
                                })),
                        ),
                )
            })
            .when_some(self.error.clone(), |col, err| {
                col.child(div().text_xs().text_color(cx.theme().danger).child(err))
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(smooth_scroll_layer(
                        self.smooth_scroll.clone(),
                        self.table_state.read(cx).vertical_scroll_handle.clone(),
                    ))
                    .text_sm()
                    .child(
                        DataTable::new(&self.table_state)
                            .with_size(Size::Size(ui_px(32.)))
                            .stripe(true)
                            .bordered(true),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, price: f64, custom: Option<f64>) -> PriceTableRow {
        PriceTableRow {
            key: PriceKey {
                name: name.to_owned(),
                ..PriceKey::default()
            },
            price,
            custom_price: custom,
            trend: None,
            ninja_url: None,
        }
    }

    #[test]
    fn filter_and_parse_custom_price_work() {
        let rows = vec![
            row("Chaos Orb", 1.0, None),
            row("Divine Orb", 150.0, Some(165.0)),
        ];
        assert_eq!(filter_price_rows(&rows, "div", false).len(), 1);
        assert_eq!(filter_price_rows(&rows, "", true).len(), 1);
        assert_eq!(parse_custom_price("42.5"), Ok(42.5));
        assert!(parse_custom_price("-1").is_err());
        assert!(parse_custom_price("NaN").is_err());
    }

    #[test]
    fn price_table_delegate_starts_with_icon_column() {
        let mut delegate = PriceTableDelegate::new(Arc::new(Locale::english()));
        assert_eq!(delegate.columns.len(), 5);
        assert_eq!(delegate.columns[0].key.as_ref(), "icon");
        assert_eq!(delegate.columns[1].key.as_ref(), "name");

        delegate.set_table_width(1100.0);
        let total: f32 = delegate.columns.iter().map(|c| f32::from(c.width)).sum();
        assert!((total - 1100.0).abs() < 0.01);
    }

    #[test]
    fn sort_price_rows_orders_by_column_and_direction() {
        use ipc::slices::PriceTrend;

        let mut rows = vec![
            PriceTableRow {
                trend: Some(PriceTrend {
                    points: vec![],
                    change: -5.0,
                }),
                ..row("Exalted Orb", 10.0, None)
            },
            PriceTableRow {
                trend: Some(PriceTrend {
                    points: vec![],
                    change: 12.5,
                }),
                ..row("Chaos Orb", 1.0, Some(2.0))
            },
            PriceTableRow {
                trend: Some(PriceTrend {
                    points: vec![],
                    change: 3.0,
                }),
                ..row("Divine Orb", 150.0, Some(165.0))
            },
        ];

        sort_price_rows(&mut rows, PriceColumn::Name, false);
        assert_eq!(rows[0].key.name, "Chaos Orb");
        assert_eq!(rows[2].key.name, "Exalted Orb");

        sort_price_rows(&mut rows, PriceColumn::Price, true);
        assert_eq!(rows[0].key.name, "Divine Orb");
        assert_eq!(rows[2].key.name, "Chaos Orb");

        sort_price_rows(&mut rows, PriceColumn::Custom, true);
        assert_eq!(rows[0].key.name, "Divine Orb");
        assert_eq!(rows[1].key.name, "Chaos Orb");
        assert_eq!(rows[2].key.name, "Exalted Orb");

        sort_price_rows(&mut rows, PriceColumn::Trend, false);
        assert_eq!(rows[0].key.name, "Exalted Orb");
        assert_eq!(rows[2].key.name, "Chaos Orb");
    }
}
