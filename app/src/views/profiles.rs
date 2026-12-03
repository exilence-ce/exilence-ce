//! Profiles view: list, activate, create, edit, and remove tracking profiles.

use std::sync::Arc;

use exilence_core::profiles;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, AsyncApp, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription,
    WeakEntity, Window, div, px,
};
use ipc::command::{NewProfile, ProfileOptions};
use ipc::slices::Profile;

use crate::state::AppState;

/// Toggles `id` membership in `ids`.
pub fn toggle_id(ids: &mut Vec<String>, id: &str) {
    if let Some(pos) = ids.iter().position(|existing| existing == id) {
        ids.remove(pos);
    } else {
        ids.push(id.to_owned());
    }
}

/// Validates and builds a [`NewProfile`] from form fields.
pub fn build_new_profile(
    name: &str,
    league_id: &str,
    price_league_id: &str,
    stash_tab_ids: &[String],
    character_name: Option<String>,
    include_equipment: bool,
    include_inventory: bool,
) -> Result<NewProfile, &'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Profile name cannot be empty.");
    }
    if league_id.trim().is_empty() {
        return Err("Select a league.");
    }
    if price_league_id.trim().is_empty() {
        return Err("Select a price league.");
    }
    Ok(NewProfile {
        name: name.to_owned(),
        league_id: league_id.to_owned(),
        price_league_id: price_league_id.to_owned(),
        stash_tab_ids: stash_tab_ids.to_vec(),
        character_name,
        include_equipment,
        include_inventory,
    })
}

/// Profiles management view.
pub struct ProfilesView {
    app_state: Entity<AppState>,
    editing_id: Option<String>,
    creating: bool,
    name_input: Entity<InputState>,
    options: Option<ProfileOptions>,
    selected_league: String,
    selected_price_league: String,
    selected_tabs: Vec<String>,
    selected_character: Option<String>,
    include_equipment: bool,
    include_inventory: bool,
    loading_options: bool,
    saving: bool,
    error: Option<String>,
    _subscription: Subscription,
}

impl ProfilesView {
    /// Creates `ProfilesView` subscribed to `app_state`.
    pub fn new(app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Profile name"));
        let _subscription = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            editing_id: None,
            creating: false,
            name_input,
            options: None,
            selected_league: String::new(),
            selected_price_league: String::new(),
            selected_tabs: Vec::new(),
            selected_character: None,
            include_equipment: false,
            include_inventory: false,
            loading_options: false,
            saving: false,
            error: None,
            _subscription,
        }
    }

    fn start_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.creating = true;
        self.editing_id = None;
        self.selected_league.clear();
        self.selected_price_league = self
            .app_state
            .read(cx)
            .ui
            .slices
            .profiles
            .price_leagues
            .first()
            .cloned()
            .unwrap_or_default();
        self.selected_tabs.clear();
        self.selected_character = None;
        self.include_equipment = false;
        self.include_inventory = false;
        self.error = None;
        self.name_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.load_options(None, cx);
        cx.notify();
    }

    fn start_edit(&mut self, profile: Profile, window: &mut Window, cx: &mut Context<Self>) {
        self.creating = false;
        self.editing_id = Some(profile.id.clone());
        self.selected_league = profile.league_id.clone();
        self.selected_price_league = profile.price_league_id.clone();
        self.selected_tabs = profile.stash_tab_ids.clone();
        self.selected_character = profile.character_name.clone();
        self.include_equipment = profile.include_equipment;
        self.include_inventory = profile.include_inventory;
        self.error = None;
        self.name_input.update(cx, |input, cx| {
            input.set_value(profile.name, window, cx);
        });
        self.load_options(Some(self.selected_league.clone()), cx);
        cx.notify();
    }

    fn close_editor(&mut self, cx: &mut Context<Self>) {
        self.creating = false;
        self.editing_id = None;
        self.error = None;
        cx.notify();
    }

    fn load_options(&mut self, league: Option<String>, cx: &mut Context<Self>) {
        self.loading_options = true;
        self.error = None;
        let core = Arc::clone(&self.app_state.read(cx).core);
        let (tx, rx) = tokio::sync::oneshot::channel();
        core.spawn({
            let core = Arc::clone(&core);
            async move {
                let res = profiles::options(&core, league).await;
                let _ = tx.send(res);
            }
        });
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Ok(res) = rx.await else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                view.loading_options = false;
                match res {
                    Ok(opts) => {
                        if view.selected_league.is_empty()
                            && let Some(league) = &opts.league
                        {
                            view.selected_league = league.clone();
                        }
                        if view.selected_price_league.is_empty() {
                            view.selected_price_league = view
                                .app_state
                                .read(cx)
                                .ui
                                .slices
                                .profiles
                                .price_leagues
                                .first()
                                .cloned()
                                .unwrap_or_else(|| view.selected_league.clone());
                        }
                        view.options = Some(opts);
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

    fn save(&mut self, cx: &mut Context<Self>) {
        let name = self.name_input.read(cx).value().to_string();
        let new_profile = match build_new_profile(
            &name,
            &self.selected_league,
            &self.selected_price_league,
            &self.selected_tabs,
            self.selected_character.clone(),
            self.include_equipment,
            self.include_inventory,
        ) {
            Ok(p) => p,
            Err(msg) => {
                self.error = Some(msg.to_owned());
                cx.notify();
                return;
            }
        };

        self.saving = true;
        self.error = None;
        let core = Arc::clone(&self.app_state.read(cx).core);
        let editing_id = self.editing_id.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        core.spawn({
            let core = Arc::clone(&core);
            async move {
                let res = match editing_id {
                    Some(id) => profiles::update(&core, new_profile.with_id(id)).await,
                    None => profiles::create(&core, new_profile).await,
                };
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
                    Ok(()) => {
                        view.creating = false;
                        view.editing_id = None;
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
}

impl Render for ProfilesView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (profiles_list, active_id, price_leagues, busy) = {
            let state = self.app_state.read(cx);
            (
                state.ui.slices.profiles.profiles.clone(),
                state.ui.slices.profiles.active_profile_id.clone(),
                state.ui.slices.profiles.price_leagues.clone(),
                state.ui.slices.status.operation_running,
            )
        };
        let can_delete = profiles_list.len() > 1 && !busy;

        let mut list_col = v_flex().w(px(360.)).h_full().gap_3();
        list_col = list_col.child(
            h_flex()
                .justify_between()
                .items_center()
                .child(div().text_lg().font_semibold().child("Profiles"))
                .child(
                    Button::new("new-profile")
                        .primary()
                        .small()
                        .label("New Profile")
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.start_create(window, cx);
                        })),
                ),
        );

        let mut cards = v_flex().gap_2();
        for (idx, profile) in profiles_list.iter().enumerate() {
            let is_active = active_id.as_deref() == Some(profile.id.as_str());
            let pid_activate = profile.id.clone();
            let pid_remove = profile.id.clone();
            let profile_for_edit = profile.clone();
            let state_activate = self.app_state.clone();
            let state_remove = self.app_state.clone();

            cards = cards.child(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(if is_active {
                        cx.theme().primary
                    } else {
                        cx.theme().border
                    })
                    .bg(cx.theme().group_box)
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(div().font_semibold().child(profile.name.clone()))
                            .when(is_active, |row| {
                                row.child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().primary)
                                        .child("Active"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "{} · {} · {} tabs",
                                profile.league_id,
                                profile.price_league_id,
                                profile.stash_tab_ids.len()
                            )),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .when(!is_active, |row| {
                                row.child(
                                    Button::new(("activate-profile", idx))
                                        .outline()
                                        .xsmall()
                                        .label("Activate")
                                        .disabled(busy)
                                        .on_click(move |_, _, cx| {
                                            let core = Arc::clone(&state_activate.read(cx).core);
                                            let id = pid_activate.clone();
                                            core.spawn({
                                                let core = Arc::clone(&core);
                                                async move {
                                                    if let Err(err) =
                                                        profiles::set_active(&core, id).await
                                                    {
                                                        log::warn!("set_active failed: {err}");
                                                    }
                                                }
                                            });
                                        }),
                                )
                            })
                            .child(
                                Button::new(("edit-profile", idx))
                                    .ghost()
                                    .xsmall()
                                    .label("Edit")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.start_edit(profile_for_edit.clone(), window, cx);
                                    })),
                            )
                            .child(
                                Button::new(("delete-profile", idx))
                                    .danger()
                                    .xsmall()
                                    .label("Delete")
                                    .disabled(!can_delete)
                                    .on_click(move |_, _, cx| {
                                        let core = Arc::clone(&state_remove.read(cx).core);
                                        let id = pid_remove.clone();
                                        core.spawn({
                                            let core = Arc::clone(&core);
                                            async move {
                                                if let Err(err) = profiles::remove(&core, id).await {
                                                    log::warn!("remove profile failed: {err}");
                                                }
                                            }
                                        });
                                    }),
                            ),
                    ),
            );
        }

        list_col = list_col.child(
            div()
                .id("profiles-list-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(cards),
        );

        let editor = if self.creating || self.editing_id.is_some() {
            let title = if self.editing_id.is_some() {
                "Edit Profile"
            } else {
                "New Profile"
            };
            let leagues = self
                .options
                .as_ref()
                .map(|o| o.leagues.clone())
                .unwrap_or_default();
            let tabs = self
                .options
                .as_ref()
                .map(|o| o.stash_tabs.clone())
                .unwrap_or_default();
            let characters = self
                .options
                .as_ref()
                .map(|o| o.characters.clone())
                .unwrap_or_default();

            let mut league_row = h_flex().gap_1().flex_wrap();
            for (idx, league) in leagues.iter().enumerate() {
                let active = self.selected_league == *league;
                let league_name = league.clone();
                let btn = Button::new(("prof-league", idx))
                    .xsmall()
                    .label(league.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_league = league_name.clone();
                        this.selected_tabs.clear();
                        this.selected_character = None;
                        this.load_options(Some(league_name.clone()), cx);
                    }));
                league_row = league_row.child(if active { btn.primary() } else { btn.outline() });
            }

            let mut price_row = h_flex().gap_1().flex_wrap();
            let price_choices = if price_leagues.is_empty() {
                leagues.clone()
            } else {
                price_leagues
            };
            for (idx, pl) in price_choices.iter().enumerate() {
                let active = self.selected_price_league == *pl;
                let pl_name = pl.clone();
                let btn = Button::new(("prof-price-league", idx))
                    .xsmall()
                    .label(pl.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_price_league = pl_name.clone();
                        cx.notify();
                    }));
                price_row = price_row.child(if active { btn.primary() } else { btn.outline() });
            }

            let mut tab_list = v_flex().gap_1();
            for (idx, tab) in tabs.iter().enumerate() {
                let checked = self.selected_tabs.contains(&tab.id);
                let tab_id = tab.id.clone();
                tab_list = tab_list.child(
                    Checkbox::new(("prof-tab", idx))
                        .label(tab.name.clone())
                        .checked(checked)
                        .on_change(cx.listener(move |this, _, _, cx| {
                            toggle_id(&mut this.selected_tabs, &tab_id);
                            cx.notify();
                        })),
                );
            }

            let mut char_row = h_flex().gap_1().flex_wrap().child(
                Button::new("prof-char-none")
                    .xsmall()
                    .label("None")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selected_character = None;
                        cx.notify();
                    })),
            );
            for (idx, ch) in characters.iter().enumerate() {
                let active = self.selected_character.as_deref() == Some(ch.as_str());
                let ch_name = ch.clone();
                let btn = Button::new(("prof-char", idx))
                    .xsmall()
                    .label(ch.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_character = Some(ch_name.clone());
                        cx.notify();
                    }));
                char_row = char_row.child(if active { btn.primary() } else { btn.outline() });
            }

            div()
                .id("profile-editor-scroll")
                .flex_1()
                .h_full()
                .overflow_y_scroll()
                .p_4()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().group_box)
                .child(
                    v_flex()
                        .gap_3()
                        .child(div().text_base().font_semibold().child(title))
                        .child(Input::new(&self.name_input))
                        .when(self.loading_options, |col| {
                            col.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("Loading leagues and stash tabs..."),
                            )
                        })
                        .child(div().text_xs().text_color(cx.theme().muted_foreground).child("League"))
                        .child(league_row)
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("Price League"),
                        )
                        .child(price_row)
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("Stash Tabs"),
                        )
                        .child(tab_list)
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("Character"),
                        )
                        .child(char_row)
                        .child(
                            h_flex()
                                .gap_4()
                                .child(
                                    Checkbox::new("prof-include-inv")
                                        .label("Include Inventory")
                                        .checked(self.include_inventory)
                                        .on_change(cx.listener(|this, checked, _, cx| {
                                            this.include_inventory = *checked;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Checkbox::new("prof-include-eq")
                                        .label("Include Equipment")
                                        .checked(self.include_equipment)
                                        .on_change(cx.listener(|this, checked, _, cx| {
                                            this.include_equipment = *checked;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .when_some(self.error.clone(), |col, err| {
                            col.child(div().text_xs().text_color(cx.theme().danger).child(err))
                        })
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new("prof-save")
                                        .primary()
                                        .small()
                                        .label("Save")
                                        .disabled(self.saving || busy)
                                        .loading(self.saving)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.save(cx);
                                        })),
                                )
                                .child(
                                    Button::new("prof-cancel")
                                        .ghost()
                                        .small()
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.close_editor(cx);
                                        })),
                                ),
                        ),
                )
                .into_any_element()
        } else {
            div()
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("Select a profile to edit or click New Profile.")
                .into_any_element()
        };

        h_flex().size_full().gap_4().p_4().child(list_col).child(editor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_id_and_validation_work() {
        let mut ids = vec!["t1".to_owned()];
        toggle_id(&mut ids, "t2");
        assert_eq!(ids, vec!["t1", "t2"]);
        toggle_id(&mut ids, "t1");
        assert_eq!(ids, vec!["t2"]);

        assert!(build_new_profile("  ", "Settlers", "Settlers", &[], None, false, false).is_err());
        let ok = build_new_profile("Main", "Settlers", "Settlers", &ids, None, false, true).unwrap();
        assert_eq!(ok.name, "Main");
        assert!(ok.include_inventory);
    }
}
