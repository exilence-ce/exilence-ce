//! Legacy import banner/panel: select accounts from an Exilence CE offer and import or skip.

use std::collections::HashSet;
use std::sync::Arc;

use exilence_core::legacy_import;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::{
    Context, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
};
use ipc::slices::LegacyImportOffer;
use ipc::{Message, MessageKey};

use crate::state::AppState;
use crate::theme::{self, ui_px};

/// Returns preselected legacy account names from `offer`.
pub fn preselected_accounts(offer: &LegacyImportOffer) -> HashSet<String> {
    offer
        .accounts
        .iter()
        .filter(|a| a.preselected)
        .map(|a| a.name.clone())
        .collect()
}

/// Legacy import offer view.
pub struct LegacyImportView {
    app_state: Entity<AppState>,
    selected: HashSet<String>,
    synced_offer: bool,
    _subscription: Subscription,
}

impl LegacyImportView {
    /// Creates `LegacyImportView` subscribed to `app_state`.
    pub fn new(app_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let _subscription = cx.observe(&app_state, |this, state, cx| {
            let offer = state.read(cx).ui.slices.legacy_import.offer.clone();
            match offer {
                Some(offer) if !this.synced_offer => {
                    this.selected = preselected_accounts(&offer);
                    this.synced_offer = true;
                }
                None => {
                    this.synced_offer = false;
                    this.selected.clear();
                }
                _ => {}
            }
            cx.notify();
        });
        let (synced_offer, selected) = match &app_state.read(cx).ui.slices.legacy_import.offer {
            Some(offer) => (true, preselected_accounts(offer)),
            None => (false, HashSet::new()),
        };
        Self {
            app_state,
            selected,
            synced_offer,
            _subscription,
        }
    }
}

impl Render for LegacyImportView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (offer, running, title, intro, skip, import) = {
            let state = self.app_state.read(cx);
            (
                state.ui.slices.legacy_import.offer.clone(),
                state.ui.slices.legacy_import.running,
                state.locale.key(MessageKey::LegacyImportTitle),
                state.locale.key(MessageKey::LegacyImportIntro),
                state
                    .locale
                    .key(MessageKey::LegacyImportSkip)
                    .to_uppercase(),
                state
                    .locale
                    .key(MessageKey::LegacyImportConfirm)
                    .to_uppercase(),
            )
        };
        let Some(offer) = offer else {
            return div().into_any_element();
        };

        let mut list = v_flex().gap_2();
        for (idx, account) in offer.accounts.iter().enumerate() {
            let checked = self.selected.contains(&account.name);
            let name = account.name.clone();
            let snap_count: u32 = account.profiles.iter().map(|p| p.snapshot_count).sum();
            let label = self.app_state.read(cx).locale.text(
                &Message::new(MessageKey::LegacyImportAccountSummary)
                    .arg("account", account.name.as_str())
                    .arg("profiles", account.profiles.len() as u64)
                    .arg("snapshots", snap_count),
            );
            list = list.child(
                Checkbox::new(("legacy-acc", idx))
                    .label(label)
                    .checked(checked)
                    .disabled(running)
                    .on_change(cx.listener(move |this, _, _, cx| {
                        if !this.selected.remove(&name) {
                            this.selected.insert(name.clone());
                        }
                        cx.notify();
                    })),
            );
        }

        let import_names: Vec<String> = offer
            .accounts
            .iter()
            .filter(|a| self.selected.contains(&a.name))
            .map(|a| a.name.clone())
            .collect();
        let import_state = self.app_state.clone();
        let skip_state = self.app_state.clone();

        v_flex()
            .w(ui_px(500.))
            .max_h(theme::dialog_height(620., window))
            .p_6()
            .gap_4()
            .rounded_sm()
            .border_1()
            .border_color(theme::widget_divider())
            .bg(theme::modal_bg())
            .shadow_lg()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(div().text_lg().font_semibold().child(title))
            .child(
                v_flex()
                    .id("legacy-import-body")
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap_4()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_secondary())
                            .child(intro),
                    )
                    .child(list),
            )
            .child(
                h_flex()
                    .pt_2()
                    .gap_3()
                    .justify_end()
                    .child(
                        Button::new("legacy-import-skip")
                            .ghost()
                            .small()
                            .label(skip)
                            .text_color(theme::primary_lighter())
                            .disabled(running)
                            .on_click(move |_, _, cx| {
                                let core = Arc::clone(&skip_state.read(cx).core);
                                core.spawn({
                                    let core = Arc::clone(&core);
                                    async move {
                                        let _ = legacy_import::skip(&core).await;
                                    }
                                });
                            }),
                    )
                    .child(
                        Button::new("legacy-import-run")
                            .primary()
                            .small()
                            .label(import)
                            .disabled(import_names.is_empty() || running)
                            .loading(running)
                            .on_click(move |_, _, cx| {
                                let core = Arc::clone(&import_state.read(cx).core);
                                let names = import_names.clone();
                                core.spawn({
                                    let core = Arc::clone(&core);
                                    async move {
                                        let _ = legacy_import::run(&core, names).await;
                                    }
                                });
                            }),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use ipc::slices::{LegacyAccount, LegacyProfile};

    use super::*;

    #[test]
    fn preselected_accounts_returns_flagged_names() {
        let offer = LegacyImportOffer {
            accounts: vec![
                LegacyAccount {
                    name: "Exile#1".to_owned(),
                    preselected: true,
                    profiles: vec![LegacyProfile {
                        name: "Main".to_owned(),
                        snapshot_count: 3,
                        first_snapshot_at: None,
                        last_snapshot_at: None,
                    }],
                },
                LegacyAccount {
                    name: "Alt#2".to_owned(),
                    preselected: false,
                    profiles: vec![],
                },
            ],
        };
        let selected = preselected_accounts(&offer);
        assert!(selected.contains("Exile#1"));
        assert!(!selected.contains("Alt#2"));
    }
}
