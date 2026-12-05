//! Snapshots view: list stored snapshots for the active profile and remove selected ones.

use std::collections::HashSet;
use std::sync::Arc;

use chrono::{Local, TimeZone as _};
use exilence_core::snapshot_removal;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AsyncApp, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window, div,
};
use ipc::command::SnapshotEntry;
use ipc::{Message, MessageKey};

use crate::state::AppState;
use crate::theme::{self, ui_px};

/// Toggles `id` in `set`.
pub fn toggle_selected(set: &mut HashSet<String>, id: &str) {
    if !set.remove(id) {
        set.insert(id.to_owned());
    }
}

/// Returns selected snapshot IDs in `entries` order.
pub fn selected_in_order(entries: &[SnapshotEntry], set: &HashSet<String>) -> Vec<String> {
    entries
        .iter()
        .filter(|e| set.contains(&e.id))
        .map(|e| e.id.clone())
        .collect()
}

/// Snapshots list and removal view.
pub struct SnapshotsView {
    app_state: Entity<AppState>,
    entries: Vec<SnapshotEntry>,
    selected: HashSet<String>,
    loading: bool,
    removing: bool,
    last_key: (Option<String>, u32),
    _subscription: Subscription,
}

impl SnapshotsView {
    /// Creates `SnapshotsView` and loads the active profile's snapshots.
    pub fn new(app_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let last_key = current_key(app_state.read(cx));
        let _subscription = cx.observe(&app_state, |this, state, cx| {
            let key = current_key(state.read(cx));
            if key != this.last_key {
                this.last_key = key;
                this.reload(cx);
            } else {
                cx.notify();
            }
        });
        let mut view = Self {
            app_state,
            entries: Vec::new(),
            selected: HashSet::new(),
            loading: false,
            removing: false,
            last_key,
            _subscription,
        };
        view.reload(cx);
        view
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        let core = Arc::clone(&self.app_state.read(cx).core);
        let (tx, rx) = tokio::sync::oneshot::channel();
        core.spawn({
            let core = Arc::clone(&core);
            async move {
                let res = snapshot_removal::list(&core).await;
                let _ = tx.send(res);
            }
        });
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Ok(res) = rx.await else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                view.loading = false;
                if let Ok(entries) = res {
                    let valid: HashSet<&str> = entries.iter().map(|e| e.id.as_str()).collect();
                    view.selected.retain(|id| valid.contains(id.as_str()));
                    view.entries = entries;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_selected(&mut self, cx: &mut Context<Self>) {
        let ids = selected_in_order(&self.entries, &self.selected);
        if ids.is_empty() {
            return;
        }
        self.removing = true;
        let core = Arc::clone(&self.app_state.read(cx).core);
        let (tx, rx) = tokio::sync::oneshot::channel();
        core.spawn({
            let core = Arc::clone(&core);
            async move {
                let res = snapshot_removal::remove(&core, ids).await;
                let _ = tx.send(res);
            }
        });
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Ok(res) = rx.await else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                view.removing = false;
                if res.is_ok() {
                    view.selected.clear();
                    view.reload(cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

fn current_key(state: &AppState) -> (Option<String>, u32) {
    (
        state.ui.slices.profiles.active_profile_id.clone(),
        state.ui.slices.net_worth.snapshot_count,
    )
}

impl Render for SnapshotsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.app_state.read(cx).ui.slices.status.operation_running;
        let selected_count = self.selected.len();
        let all_selected = !self.entries.is_empty() && selected_count == self.entries.len();
        let locale = &self.app_state.read(cx).locale;
        let empty_text = locale.key(MessageKey::SnapshotsEmpty);
        let select_label = if all_selected {
            locale.key(MessageKey::SnapshotsClearSelection)
        } else {
            locale.key(MessageKey::SelectAll)
        }
        .to_uppercase();
        let remove_label = locale
            .text(
                &Message::new(MessageKey::SnapshotsRemoveCount).arg("count", selected_count as u64),
            )
            .to_uppercase();

        let mut rows = v_flex().gap_2();
        for (idx, entry) in self.entries.iter().enumerate() {
            let checked = self.selected.contains(&entry.id);
            let id = entry.id.clone();
            let timestamp = Local
                .timestamp_millis_opt(entry.created_at)
                .earliest()
                .map_or_else(
                    || entry.created_at.to_string(),
                    |dt| dt.format("%Y-%m-%d %H:%M:%S").to_string(),
                );
            let value_text = self
                .app_state
                .read(cx)
                .format_currency(entry.total_value, false);

            rows = rows.child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().group_box)
                    .child(
                        h_flex()
                            .gap_3()
                            .items_center()
                            .child(Checkbox::new(("snap-sel", idx)).checked(checked).on_change(
                                cx.listener(move |this, _, _, cx| {
                                    toggle_selected(&mut this.selected, &id);
                                    cx.notify();
                                }),
                            ))
                            .child(div().text_sm().child(timestamp))
                            .when(!entry.item_detail, |row| {
                                row.child(
                                    Icon::new(IconName::TriangleAlert)
                                        .size(ui_px(14.))
                                        .text_color(cx.theme().warning),
                                )
                            }),
                    )
                    .child(div().text_sm().font_semibold().child(value_text)),
            );
        }

        v_flex()
            .size_full()
            .gap_3()
            .child(
                div()
                    .id("snapshots-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(if self.entries.is_empty() && !self.loading {
                        div()
                            .py_8()
                            .text_sm()
                            .text_color(theme::text_secondary())
                            .child(empty_text)
                            .into_any_element()
                    } else {
                        rows.into_any_element()
                    }),
            )
            .child(
                h_flex()
                    .pt_2()
                    .justify_between()
                    .items_center()
                    .child(
                        Button::new("snap-select-all")
                            .ghost()
                            .small()
                            .label(select_label)
                            .disabled(self.entries.is_empty())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if all_selected {
                                    this.selected.clear();
                                } else {
                                    this.selected =
                                        this.entries.iter().map(|e| e.id.clone()).collect();
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("snap-remove")
                            .primary()
                            .small()
                            .label(remove_label)
                            .disabled(selected_count == 0 || busy || self.removing)
                            .loading(self.removing)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.remove_selected(cx);
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_and_order_selection_work() {
        let entries = vec![
            SnapshotEntry {
                id: "s1".to_owned(),
                created_at: 2,
                total_value: 10.0,
                item_detail: true,
            },
            SnapshotEntry {
                id: "s2".to_owned(),
                created_at: 1,
                total_value: 5.0,
                item_detail: false,
            },
        ];
        let mut set = HashSet::new();
        toggle_selected(&mut set, "s2");
        assert_eq!(selected_in_order(&entries, &set), vec!["s2"]);
        toggle_selected(&mut set, "s2");
        assert!(selected_in_order(&entries, &set).is_empty());
    }
}
