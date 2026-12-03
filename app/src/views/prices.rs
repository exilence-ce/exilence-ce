//! Prices view: inspect poe.ninja prices per league and set or clear custom chaos prices.

use std::ops::Range;
use std::sync::Arc;

use exilence_core::prices;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableEvent, TableState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, AsyncApp, Context, Entity, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, WeakEntity, Window, div, px,
};
use ipc::command::{PriceKey, PriceTableRow};

use crate::state::AppState;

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
pub fn parse_custom_price(text: &str) -> Result<f64, &'static str> {
    let value = text
        .trim()
        .parse::<f64>()
        .map_err(|_| "Custom price must be a number.")?;
    if !value.is_finite() || value < 0.0 {
        return Err("Custom price must be 0 or greater.");
    }
    Ok(value)
}

/// Virtualized table delegate for poe.ninja + custom prices.
pub struct PriceTableDelegate {
    rows: Vec<PriceTableRow>,
    columns: [Column; 4],
}

impl Default for PriceTableDelegate {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            columns: [
                Column::new("name", "Name").width(px(300.)),
                Column::new("ninja", "poe.ninja (c)")
                    .width(px(120.))
                    .text_right(),
                Column::new("custom", "Custom (c)")
                    .width(px(120.))
                    .text_right(),
                Column::new("trend", "7d Trend").width(px(100.)).text_right(),
            ],
        }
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

    fn cell_label(&self, row_ix: usize, col_ix: usize, _cx: &App) -> Option<SharedString> {
        let row = self.rows.get(row_ix)?;
        let text = match col_ix {
            0 => row.key.name.clone(),
            1 => format!("{:.2}", row.price),
            2 => row
                .custom_price
                .map_or_else(String::new, |v| format!("{v:.2}")),
            3 => row
                .trend
                .as_ref()
                .map_or_else(String::new, |t| format!("{:+.1}%", t.change)),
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
        let right = col_ix >= 1;
        div()
            .size_full()
            .flex()
            .items_center()
            .when(right, |el| el.justify_end())
            .overflow_hidden()
            .child(text)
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
    selected_league: String,
    all_rows: Vec<PriceTableRow>,
    custom_only: bool,
    selected_key: Option<PriceKey>,
    pending_custom_text: Option<String>,
    loading: bool,
    saving: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl PricesView {
    /// Creates `PricesView` and loads the active price league table.
    pub fn new(app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter items..."));
        let custom_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Custom chaos price"));
        let table_state = cx.new(|cx| {
            TableState::new(PriceTableDelegate::default(), window, cx).col_selectable(false)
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
            selected_league,
            all_rows: Vec::new(),
            custom_only: false,
            selected_key: None,
            pending_custom_text: None,
            loading: false,
            saving: false,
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
        self.table_state.update(cx, |table, cx| {
            table.delegate_mut().rows = filtered;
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
            Err(msg) => {
                self.error = Some(msg.to_owned());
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

        let price_leagues = self.app_state.read(cx).ui.slices.profiles.price_leagues.clone();
        let row_count = self.table_state.read(cx).delegate().rows.len();

        let mut league_pills = h_flex().gap_1().flex_wrap();
        for (idx, league) in price_leagues.iter().enumerate() {
            let active = self.selected_league == *league;
            let name = league.clone();
            let btn = Button::new(("price-league", idx))
                .xsmall()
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
            .p_4()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(div().text_lg().font_semibold().child("Prices"))
                    .child(
                        h_flex()
                            .gap_3()
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!("{row_count} entries")),
                            )
                            .child(
                                Button::new("prices-refresh")
                                    .outline()
                                    .small()
                                    .label("Refresh")
                                    .disabled(self.loading || self.selected_league.is_empty())
                                    .loading(self.loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.load(cx);
                                    })),
                            ),
                    ),
            )
            .child(league_pills)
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
                        Checkbox::new("prices-custom-only")
                            .label("Custom only")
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
                        .child(div().w(px(160.)).child(Input::new(&self.custom_input)))
                        .child(
                            Button::new("set-custom-price")
                                .primary()
                                .small()
                                .label("Set Custom")
                                .disabled(self.saving)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.set_custom(cx);
                                })),
                        )
                        .child(
                            Button::new("clear-custom-price")
                                .outline()
                                .small()
                                .label("Clear")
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
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(DataTable::new(&self.table_state).stripe(true).bordered(true)),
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
}
