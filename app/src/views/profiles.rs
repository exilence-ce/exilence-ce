//! Centered Create / Edit Profile modal form matching original Exilence CE.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use exilence_core::profiles;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AppContext as _, AsyncApp, Context, Entity, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription,
    WeakEntity, Window, div, px, rgb, rgba,
};
use ipc::MessageKey;
use ipc::command::{NewProfile, ProfileOptions};
use ipc::slices::Profile;

use crate::state::AppState;
use crate::theme::{self, ui_px};

const PREFIXES: &[&str] = &[
    "Divine", "Exalted", "Chaos", "Vaal", "Mirror", "Elder", "Shaper", "Crimson", "Golden",
    "Ancient", "Eternal", "Runic", "Abyssal", "Astral",
];

const SUFFIXES: &[&str] = &[
    "Trader",
    "Exile",
    "Delver",
    "Crafter",
    "Farmer",
    "Mapper",
    "Bosskiller",
    "Hoarder",
    "Alchemist",
    "Raider",
    "Seeker",
    "Runner",
    "Collector",
    "Tracker",
];

/// Generates a random two-word PoE-themed profile name.
pub fn random_profile_name() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos()) as usize;
    let p = PREFIXES[nanos % PREFIXES.len()];
    let s = SUFFIXES[(nanos / PREFIXES.len()) % SUFFIXES.len()];
    format!("{p} {s}")
}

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
) -> Result<NewProfile, MessageKey> {
    let name = name.trim();
    if name.is_empty() {
        return Err(MessageKey::ErrorProfileNameRequired);
    }
    if league_id.trim().is_empty() {
        return Err(MessageKey::ProfileLeagueRequired);
    }
    if price_league_id.trim().is_empty() {
        return Err(MessageKey::ProfilePriceLeagueRequired);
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

/// The price league the form shows: `selected`, else poe.ninja's first.
/// Never a GGG league (D21): without price leagues it stays empty and the
/// form cannot be saved.
fn preselected_price_league(selected: &str, price_leagues: &[String]) -> String {
    if selected.is_empty() {
        price_leagues.first().cloned().unwrap_or_default()
    } else {
        selected.to_owned()
    }
}

fn parse_tab_colour(hex: &str) -> Hsla {
    let clean = hex.trim().trim_start_matches('#');
    u32::from_str_radix(clean, 16)
        .ok()
        .filter(|_| clean.len() == 6)
        .map(|val| rgb(val).into())
        .unwrap_or_else(theme::border_subtle)
}

/// Centered Create / Edit Profile modal form.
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
        let placeholder = app_state
            .read(cx)
            .locale
            .key(MessageKey::ProfileNamePlaceholder);
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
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

    /// Returns whether the Create/Edit Profile modal is currently open.
    pub const fn is_open(&self) -> bool {
        self.creating || self.editing_id.is_some()
    }

    /// Opens the modal in Create Profile mode with a random initial name.
    pub fn open_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.creating = true;
        self.editing_id = None;
        self.selected_league.clear();
        self.selected_price_league = preselected_price_league(
            "",
            &self.app_state.read(cx).ui.slices.profiles.price_leagues,
        );
        self.selected_tabs.clear();
        self.selected_character = None;
        self.include_equipment = false;
        self.include_inventory = false;
        self.error = None;
        let initial_name = random_profile_name();
        self.name_input.update(cx, |input, cx| {
            input.set_value(initial_name, window, cx);
        });
        self.load_options(None, cx);
        cx.notify();
    }

    /// Opens the modal in Edit Profile mode for `profile`.
    pub fn open_edit(&mut self, profile: Profile, window: &mut Window, cx: &mut Context<Self>) {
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

    /// Closes the modal without saving.
    pub fn close(&mut self, cx: &mut Context<Self>) {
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
                let _ = this.update(cx, |view, cx| {
                    view.loading_options = false;
                    cx.notify();
                });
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
                        view.selected_price_league = preselected_price_league(
                            &view.selected_price_league,
                            &view.app_state.read(cx).ui.slices.profiles.price_leagues,
                        );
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
            Err(key) => {
                self.error = Some(self.app_state.read(cx).locale.key(key));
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

    fn render_price_league_field(
        &self,
        price_choices: &[String],
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let label = self
            .app_state
            .read(cx)
            .locale
            .key(MessageKey::ProfilePriceLeague);
        let selected = if self.selected_price_league.is_empty() {
            label.clone()
        } else {
            self.selected_price_league.clone()
        };
        let choices = price_choices.to_vec();
        let current = self.selected_price_league.clone();
        let view = cx.entity();

        field_box(&format!("{label} *")).child(
            Popover::new("prof-price-league-pop")
                .anchor(Anchor::TopCenter)
                .offset(ui_px(14.))
                .shadow_lg()
                .trigger(
                    Button::new("prof-price-league-btn")
                        .ghost()
                        .small()
                        .w_full()
                        .label(selected)
                        .dropdown_caret(true),
                )
                .content(move |_, _, cx| {
                    let popover = cx.entity();
                    let mut list = v_flex().min_w(ui_px(384.)).max_h(ui_px(220.)).gap_1();
                    for (idx, pl) in choices.iter().enumerate() {
                        let active = current == *pl;
                        let pl_val = pl.clone();
                        let view = view.clone();
                        let popover = popover.clone();
                        list = list.child(
                            h_flex()
                                .id(("prof-pl-opt", idx))
                                .w_full()
                                .px_3()
                                .py_1p5()
                                .rounded_sm()
                                .items_center()
                                .justify_start()
                                .cursor_pointer()
                                .when(active, |row| {
                                    row.bg(theme::nav_active_bg())
                                        .border_l_2()
                                        .border_color(theme::primary_light())
                                })
                                .when(!active, |row| row.hover(|s| s.bg(rgba(0xffffff14))))
                                .child(div().text_sm().truncate().child(pl.clone()))
                                .on_click(move |_, window, cx| {
                                    view.update(cx, |this, cx| {
                                        this.selected_price_league = pl_val.clone();
                                        cx.notify();
                                    });
                                    popover.update(cx, |p, cx| p.dismiss(window, cx));
                                }),
                        );
                    }
                    div()
                        .id("prof-pl-scroll")
                        .max_h(ui_px(220.))
                        .pr_2()
                        .child(list)
                        .overflow_y_scrollbar()
                }),
        )
    }

    fn render_league_field(&self, leagues: &[String], cx: &mut Context<Self>) -> gpui_kit::Div {
        let label = self
            .app_state
            .read(cx)
            .locale
            .key(MessageKey::ProfileLeague);
        let selected = if self.selected_league.is_empty() {
            label.clone()
        } else {
            self.selected_league.clone()
        };
        let choices = leagues.to_vec();
        let current = self.selected_league.clone();
        let view = cx.entity();

        field_box(&format!("{label} *")).child(
            Popover::new("prof-league-pop")
                .anchor(Anchor::TopCenter)
                .offset(ui_px(14.))
                .shadow_lg()
                .trigger(
                    Button::new("prof-league-btn")
                        .ghost()
                        .small()
                        .w_full()
                        .label(selected)
                        .dropdown_caret(true),
                )
                .content(move |_, _, cx| {
                    let popover = cx.entity();
                    let mut list = v_flex().min_w(ui_px(384.)).gap_1();
                    for (idx, league) in choices.iter().enumerate() {
                        let active = current == *league;
                        let league_val = league.clone();
                        let view = view.clone();
                        let popover = popover.clone();
                        list = list.child(
                            h_flex()
                                .id(("prof-league-opt", idx))
                                .w_full()
                                .px_3()
                                .py_1p5()
                                .rounded_sm()
                                .items_center()
                                .justify_start()
                                .cursor_pointer()
                                .when(active, |row| {
                                    row.bg(theme::nav_active_bg())
                                        .border_l_2()
                                        .border_color(theme::primary_light())
                                })
                                .when(!active, |row| row.hover(|s| s.bg(rgba(0xffffff14))))
                                .child(div().text_sm().truncate().child(league.clone()))
                                .on_click(move |_, window, cx| {
                                    view.update(cx, |this, cx| {
                                        this.selected_league = league_val.clone();
                                        this.selected_tabs.clear();
                                        this.selected_character = None;
                                        this.include_equipment = false;
                                        this.include_inventory = false;
                                        this.load_options(Some(league_val.clone()), cx);
                                    });
                                    popover.update(cx, |p, cx| p.dismiss(window, cx));
                                }),
                        );
                    }
                    div()
                        .id("prof-league-scroll")
                        .max_h(ui_px(220.))
                        .pr_2()
                        .child(list)
                        .overflow_y_scrollbar()
                }),
        )
    }

    fn render_tabs_field(
        &self,
        tabs: &[ipc::command::StashTab],
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let mut chips = h_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .flex_wrap()
            .items_center();
        for (idx, tab_id) in self.selected_tabs.iter().enumerate() {
            let (name, colour) = tabs
                .iter()
                .find(|t| t.id == *tab_id)
                .map(|t| {
                    (
                        t.name.clone(),
                        parse_tab_colour(t.colour.as_deref().unwrap_or("")),
                    )
                })
                .unwrap_or_else(|| (tab_id.clone(), theme::border_subtle()));
            let remove_id = tab_id.clone();
            chips = chips.child(
                h_flex()
                    .gap_1()
                    .px_2()
                    .py_0p5()
                    .rounded_full()
                    .border_1()
                    .border_color(colour)
                    .bg(theme::widget_bg())
                    .items_center()
                    .child(div().text_xs().child(name))
                    .child(
                        Button::new(("remove-tab-chip", idx))
                            .ghost()
                            .xsmall()
                            .icon(IconName::X)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                toggle_id(&mut this.selected_tabs, &remove_id);
                                cx.notify();
                            })),
                    ),
            );
        }

        let all_tabs = tabs.to_vec();
        let selected_tabs = self.selected_tabs.clone();
        let view = cx.entity();
        let (tabs_label, tabs_placeholder, tabs_none) = {
            let locale = &self.app_state.read(cx).locale;
            (
                locale.key(MessageKey::ProfileStashTabs),
                locale.key(MessageKey::ProfileStashTabsPlaceholder),
                locale.key(MessageKey::ProfileStashTabsNone),
            )
        };

        let picker = Popover::new("prof-tabs-pop")
            .anchor(Anchor::TopCenter)
            .offset(ui_px(14.))
            .shadow_lg()
            .trigger(
                Button::new("prof-tabs-btn")
                    .ghost()
                    .small()
                    .w_full()
                    .label(tabs_placeholder)
                    .dropdown_caret(true),
            )
            .content(move |_, _, _cx| {
                let mut list = v_flex().min_w(ui_px(384.)).gap_1();
                if all_tabs.is_empty() {
                    list = list.child(
                        div()
                            .p_2()
                            .text_xs()
                            .text_color(theme::text_secondary())
                            .child(tabs_none.clone()),
                    );
                } else {
                    for (idx, tab) in all_tabs.iter().enumerate() {
                        let checked = selected_tabs.contains(&tab.id);
                        let colour = parse_tab_colour(tab.colour.as_deref().unwrap_or(""));
                        let tab_id = tab.id.clone();
                        let view = view.clone();
                        list = list.child(
                            h_flex()
                                .id(("prof-tab-opt", idx))
                                .w_full()
                                .px_3()
                                .py_1p5()
                                .rounded_sm()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .cursor_pointer()
                                .when(checked, |row| {
                                    row.bg(theme::nav_active_bg())
                                        .border_l_2()
                                        .border_color(theme::primary_light())
                                })
                                .when(!checked, |row| row.hover(|s| s.bg(rgba(0xffffff14))))
                                .child(
                                    h_flex()
                                        .gap_2p5()
                                        .items_center()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .size(ui_px(12.))
                                                .rounded(px(2.))
                                                .flex_shrink_0()
                                                .bg(colour),
                                        )
                                        .child(div().text_sm().truncate().child(tab.name.clone())),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_secondary())
                                        .flex_shrink_0()
                                        .child(tab.index.to_string()),
                                )
                                .on_click(move |_, _, cx| {
                                    view.update(cx, |this, cx| {
                                        toggle_id(&mut this.selected_tabs, &tab_id);
                                        cx.notify();
                                    });
                                }),
                        );
                    }
                }
                div()
                    .id("prof-tabs-scroll")
                    .max_h(ui_px(280.))
                    .pr_2()
                    .child(list)
                    .overflow_y_scrollbar()
            });

        field_box(&tabs_label).child(
            v_flex()
                .gap_1()
                .when(!self.selected_tabs.is_empty(), |col| col.child(chips))
                .child(picker),
        )
    }

    fn render_character_field(
        &self,
        characters: &[String],
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let (char_label, none_label) = {
            let locale = &self.app_state.read(cx).locale;
            (
                locale.key(MessageKey::ProfileCharacter),
                locale.key(MessageKey::ProfileNoCharacter),
            )
        };
        let selected = self
            .selected_character
            .clone()
            .unwrap_or_else(|| none_label.clone());
        let chars = characters.to_vec();
        let current = self.selected_character.clone();
        let view = cx.entity();

        field_box(&char_label).child(
            Popover::new("prof-char-pop")
                .anchor(Anchor::TopCenter)
                .offset(ui_px(14.))
                .shadow_lg()
                .trigger(
                    Button::new("prof-char-btn")
                        .ghost()
                        .small()
                        .w_full()
                        .label(selected)
                        .dropdown_caret(true),
                )
                .content(move |_, _, cx| {
                    let popover = cx.entity();
                    let pop_none = popover.clone();
                    let view_none = view.clone();
                    let mut list = v_flex().min_w(ui_px(384.)).gap_1().child(
                        h_flex()
                            .id("prof-char-opt-none")
                            .w_full()
                            .px_3()
                            .py_1p5()
                            .rounded_sm()
                            .items_center()
                            .justify_start()
                            .cursor_pointer()
                            .when(current.is_none(), |r| {
                                r.bg(theme::nav_active_bg())
                                    .border_l_2()
                                    .border_color(theme::primary_light())
                            })
                            .when(current.is_some(), |r| r.hover(|s| s.bg(rgba(0xffffff14))))
                            .child(div().text_sm().child(none_label.clone()))
                            .on_click(move |_, window, cx| {
                                view_none.update(cx, |this, cx| {
                                    this.selected_character = None;
                                    this.include_equipment = false;
                                    this.include_inventory = false;
                                    cx.notify();
                                });
                                pop_none.update(cx, |p, cx| p.dismiss(window, cx));
                            }),
                    );
                    for (idx, ch) in chars.iter().enumerate() {
                        let active = current.as_deref() == Some(ch.as_str());
                        let ch_val = ch.clone();
                        let view = view.clone();
                        let popover = popover.clone();
                        list = list.child(
                            h_flex()
                                .id(("prof-char-opt", idx))
                                .w_full()
                                .px_3()
                                .py_1p5()
                                .rounded_sm()
                                .items_center()
                                .justify_start()
                                .cursor_pointer()
                                .when(active, |r| {
                                    r.bg(theme::nav_active_bg())
                                        .border_l_2()
                                        .border_color(theme::primary_light())
                                })
                                .when(!active, |r| r.hover(|s| s.bg(rgba(0xffffff14))))
                                .child(div().text_sm().truncate().child(ch.clone()))
                                .on_click(move |_, window, cx| {
                                    view.update(cx, |this, cx| {
                                        this.selected_character = Some(ch_val.clone());
                                        cx.notify();
                                    });
                                    popover.update(cx, |p, cx| p.dismiss(window, cx));
                                }),
                        );
                    }
                    div()
                        .id("prof-char-scroll")
                        .max_h(ui_px(220.))
                        .pr_2()
                        .child(list)
                        .overflow_y_scrollbar()
                }),
        )
    }
}

impl Render for ProfilesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.is_open() {
            return div().into_any_element();
        }

        let editing = self.editing_id.is_some();
        let (price_leagues, busy, title, loading, name_label, equipment, inventory, cancel, save) = {
            let state = self.app_state.read(cx);
            let locale = &state.locale;
            (
                state.ui.slices.profiles.price_leagues.clone(),
                state.ui.slices.status.operation_running,
                locale.key(if editing {
                    MessageKey::ProfileDialogEditTitle
                } else {
                    MessageKey::ProfileDialogCreateTitle
                }),
                locale.key(MessageKey::ProfileOptionsLoading),
                locale.key(MessageKey::ProfileName),
                locale.key(MessageKey::ProfileIncludeEquipment),
                locale.key(MessageKey::ProfileIncludeInventory),
                locale.key(MessageKey::Cancel).to_uppercase(),
                locale
                    .key(if editing {
                        MessageKey::ProfileDialogSave
                    } else {
                        MessageKey::ProfileDialogCreate
                    })
                    .to_uppercase(),
            )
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
        let has_character = self.selected_character.is_some();

        v_flex()
            .w(ui_px(460.))
            .max_h(theme::dialog_height(680., window))
            .p_6()
            .gap_4()
            .rounded_sm()
            .bg(theme::modal_bg())
            .border_1()
            .border_color(theme::widget_divider())
            .shadow_lg()
            .occlude()
            .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(div().text_lg().font_semibold().child(title))
            .child(
                v_flex()
                    .id("prof-fields")
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap_4()
                    .when(self.loading_options, |col| {
                        col.child(
                            h_flex()
                                .gap_2()
                                .px_3()
                                .py_2()
                                .rounded_sm()
                                .items_center()
                                .bg(theme::nav_active_bg())
                                .border_1()
                                .border_color(theme::primary_light())
                                .child(Spinner::new().small().color(theme::primary_light()))
                                .child(div().text_sm().font_medium().child(loading)),
                        )
                    })
                    .child(
                        field_box(&format!("{name_label} *")).child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div().flex_1().child(
                                        Input::new(&self.name_input)
                                            .border_color(theme::widget_divider())
                                            .when_some(theme::input_bg(), |el, bg| el.bg(bg)),
                                    ),
                                )
                                .child(
                                    Button::new("prof-random-name")
                                        .ghost()
                                        .small()
                                        .icon(IconName::Dices)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            let name = random_profile_name();
                                            this.name_input.update(cx, |input, cx| {
                                                input.set_value(name, window, cx);
                                            });
                                        })),
                                ),
                        ),
                    )
                    .child(self.render_price_league_field(&price_leagues, cx))
                    .child(self.render_league_field(&leagues, cx))
                    .child(self.render_tabs_field(&tabs, cx))
                    .child(self.render_character_field(&characters, cx))
                    .child(
                        v_flex()
                            .gap_2()
                            .child(
                                Checkbox::new("prof-include-eq")
                                    .label(equipment)
                                    .checked(self.include_equipment)
                                    .disabled(!has_character)
                                    .on_change(cx.listener(|this, checked, _, cx| {
                                        this.include_equipment = *checked;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Checkbox::new("prof-include-inv")
                                    .label(inventory)
                                    .checked(self.include_inventory)
                                    .disabled(!has_character)
                                    .on_change(cx.listener(|this, checked, _, cx| {
                                        this.include_inventory = *checked;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .when_some(self.error.clone(), |col, err| {
                        col.child(div().text_xs().text_color(theme::negative()).child(err))
                    }),
            )
            .child(
                h_flex()
                    .pt_2()
                    .gap_3()
                    .justify_end()
                    .items_center()
                    .child(
                        Button::new("prof-cancel")
                            .ghost()
                            .small()
                            .label(cancel)
                            .text_color(theme::primary_lighter())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close(cx);
                            })),
                    )
                    .child(
                        Button::new("prof-save")
                            .primary()
                            .small()
                            .icon(IconName::Save)
                            .label(save)
                            .disabled(self.saving || busy)
                            .loading(self.saving)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.save(cx);
                            })),
                    ),
            )
            .into_any_element()
    }
}

fn field_box(label: &str) -> gpui_kit::Div {
    v_flex()
        .gap_1()
        .px_3()
        .py_2()
        .rounded_sm()
        .bg(theme::modal_field_bg())
        .border_1()
        .border_color(theme::widget_divider())
        .child(
            div()
                .text_xs()
                .text_color(theme::text_secondary())
                .child(label.to_owned()),
        )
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
        let ok =
            build_new_profile("Main", "Settlers", "Settlers", &ids, None, false, true).unwrap();
        assert_eq!(ok.name, "Main");
        assert!(ok.include_inventory);
    }

    #[test]
    fn random_profile_name_generates_two_words() {
        let name = random_profile_name();
        assert_eq!(name.split_whitespace().count(), 2);
    }

    #[test]
    fn d21_without_price_leagues_no_price_league_is_preselected_and_saving_fails() {
        let ninja = ["Settlers".to_owned(), "Standard".to_owned()];
        assert_eq!(preselected_price_league("", &ninja), "Settlers");
        assert_eq!(preselected_price_league("Standard", &ninja), "Standard");

        let none = preselected_price_league("", &[]);
        assert_eq!(none, "");
        assert_eq!(
            build_new_profile("Main", "Settlers", &none, &[], None, false, false).unwrap_err(),
            MessageKey::ProfilePriceLeagueRequired
        );
    }
}
