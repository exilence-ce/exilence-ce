//! The Create / Edit Profile dialog as legacy's MUI dialog
//! (`ProfileDialog.tsx`) and the Tauri client drew it.

mod fields;
mod form;

use std::rc::Rc;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use exilence_core::profiles;
use gpui_kit::component::input::{
    Backspace, Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp,
};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Action, Anchor, AnyElement, App, AppContext as _, Context, Entity, EventEmitter,
    Focusable as _, Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, relative, rgb, rgba,
};
use ipc::slices::Profile;
use ipc::{Field, IpcError, MessageKey};

use crate::core_call::CoreCall;
use crate::icons::Material;
use crate::state::AppState;
use crate::theme::{self, ui_px};
use crate::views::widgets::{OpenTrigger, full_width, menu_item, menu_panel, modal_card};
use fields::{
    Choice, FIELD_GROUP, FIELD_WIDTH, Look, caret, checkbox, contained_button, helper_text,
    outlined, select, text_button,
};
use form::ProfileForm;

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

/// A tab's colour from GGG's hex; MUI's grey without one.
fn tab_colour(hex: Option<&str>) -> Hsla {
    hex.map(|hex| hex.trim().trim_start_matches('#'))
        .filter(|hex| hex.len() == 6)
        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
        .map_or_else(|| rgb(0x616161).into(), |val| rgb(val).into())
}

/// What the Profile dialog tells the window it runs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileDialogEvent {
    /// Cancelled, or the Profile saved.
    Closed,
}

/// The Create / Edit Profile dialog. Without a Profile to edit, it creates
/// one.
pub struct ProfilesView {
    app_state: Entity<AppState>,
    form: ProfileForm,
    name_input: Entity<InputState>,
    /// What the user typed into the stash tab picker to filter its list.
    tab_query: Entity<InputState>,
    /// Whether the stash tab list is open.
    tabs_open: bool,
    /// The listed tab the arrow keys point at.
    tab_highlight: Option<usize>,
    tab_scroll: ScrollHandle,
    loading_options: CoreCall,
    saving: CoreCall,
    _subscriptions: [Subscription; 3],
}

impl ProfilesView {
    /// Creates `ProfilesView` subscribed to `app_state`.
    pub fn new(app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (placeholder, tabs_placeholder) = {
            let locale = &app_state.read(cx).locale;
            (
                locale.key(MessageKey::ProfileNamePlaceholder),
                locale.key(MessageKey::ProfileStashTabsPlaceholder),
            )
        };
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let tab_query = cx.new(|cx| InputState::new(window, cx).placeholder(tabs_placeholder));
        let _subscriptions = [
            cx.observe(&app_state, |_, _, cx| cx.notify()),
            cx.subscribe(&name_input, |_, _, event: &InputEvent, cx| {
                // Focus outlines the field.
                if matches!(
                    event,
                    InputEvent::Change | InputEvent::Focus | InputEvent::Blur
                ) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&tab_query, window, |this, input, event, window, cx| {
                match event {
                    // Typing opens the list on the tabs it matches.
                    InputEvent::Change => {
                        this.tab_highlight = None;
                        if !input.read(cx).value().is_empty() {
                            this.tabs_open = true;
                        }
                        cx.notify();
                    }
                    // Leaving the field closes the list and forgets the text.
                    InputEvent::Blur => {
                        this.set_tabs_open(false, cx);
                        this.clear_tab_query(window, cx);
                    }
                    _ => {}
                }
            }),
        ];
        Self {
            app_state,
            form: ProfileForm::default(),
            name_input,
            tab_query,
            tabs_open: false,
            tab_highlight: None,
            tab_scroll: ScrollHandle::new(),
            loading_options: CoreCall::default(),
            saving: CoreCall::default(),
            _subscriptions,
        }
    }

    /// Fills the form to create a Profile with a random initial name.
    pub fn open_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let price_leagues = &self.app_state.read(cx).ui.slices.profiles.price_leagues;
        let form = ProfileForm::create(price_leagues);
        self.reset(form, random_profile_name(), window, cx);
    }

    /// Fills the form to edit `profile`.
    pub fn open_edit(&mut self, profile: Profile, window: &mut Window, cx: &mut Context<Self>) {
        let name = profile.name.clone();
        self.reset(ProfileForm::edit(profile), name, window, cx);
    }

    /// Starts over with `form` and `name`, and loads the options of its
    /// league.
    fn reset(
        &mut self,
        form: ProfileForm,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.form = form;
        self.loading_options.clear_error();
        self.saving.clear_error();
        self.name_input.update(cx, |input, cx| {
            input.set_value(name, window, cx);
        });
        self.set_tabs_open(false, cx);
        self.clear_tab_query(window, cx);
        let league = Some(self.form.league().to_owned()).filter(|league| !league.is_empty());
        self.load_options(league, cx);
        cx.notify();
    }

    /// Opens or closes the stash tab list.
    fn set_tabs_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.tabs_open = open;
        self.tab_highlight = None;
        cx.notify();
    }

    fn clear_tab_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_query
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    /// Picks or drops the tab `id` from the list and forgets what was typed,
    /// as legacy's Autocomplete.
    fn toggle_listed_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.form.toggle_tab(id);
        self.clear_tab_query(window, cx);
        cx.notify();
    }

    /// The stash tab picker's keys, as legacy's: the arrows move through the
    /// list (opening it), Enter toggles the tab they point at, Escape closes
    /// the list, Backspace with nothing typed drops the last tab. Whether it
    /// took `key` from the field's input.
    fn tab_key(&mut self, key: PickerKey, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let query = self.tab_query.read(cx).value().to_string();
        match key {
            PickerKey::Down | PickerKey::Up => {
                self.tabs_open = true;
                let count = self.form.shown_tabs(&query).count();
                if count > 0 {
                    let down = key == PickerKey::Down;
                    let at = self
                        .tab_highlight
                        .map_or(if down { 0 } else { count - 1 }, |at| {
                            (at + if down { 1 } else { count - 1 }) % count
                        });
                    self.tab_highlight = Some(at);
                    self.tab_scroll.scroll_to_item(at);
                }
                cx.notify();
                true
            }
            PickerKey::Enter => {
                let tab = self
                    .tab_highlight
                    .filter(|_| self.tabs_open)
                    .and_then(|at| self.form.shown_tabs(&query).nth(at))
                    .map(|tab| tab.id.clone());
                tab.is_some_and(|id| {
                    self.toggle_listed_tab(&id, window, cx);
                    true
                })
            }
            PickerKey::Escape if self.tabs_open => {
                self.set_tabs_open(false, cx);
                true
            }
            PickerKey::Backspace if query.is_empty() => {
                if let Some(last) = self.form.tabs().last().cloned() {
                    self.form.toggle_tab(&last);
                    cx.notify();
                }
                false
            }
            PickerKey::Escape | PickerKey::Backspace => false,
        }
    }

    /// Closes the dialog without saving.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(ProfileDialogEvent::Closed);
    }

    fn load_options(&mut self, league: Option<String>, cx: &mut Context<Self>) {
        let core = Arc::clone(&self.app_state.read(cx).core);
        self.loading_options.start(
            cx,
            &core,
            |view| &mut view.loading_options,
            |core| async move { profiles::options(&core, league).await },
            |view, options, cx| {
                let price_leagues = &view.app_state.read(cx).ui.slices.profiles.price_leagues;
                view.form.options_loaded(options, price_leagues);
            },
        );
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let name = self.name_input.read(cx).value().to_string();
        let Ok(new_profile) = self.form.submission(&name) else {
            return;
        };
        let core = Arc::clone(&self.app_state.read(cx).core);
        let editing_id = self.form.editing_id().map(str::to_owned);
        self.saving.start(
            cx,
            &core,
            |view| &mut view.saving,
            |core| async move {
                match editing_id {
                    Some(id) => profiles::update(&core, new_profile.with_id(id)).await,
                    None => profiles::create(&core, new_profile).await,
                }
            },
            |_, (), cx| cx.emit(ProfileDialogEvent::Closed),
        );
    }

    fn render_price_league_field(
        &self,
        price_choices: &[String],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = self
            .app_state
            .read(cx)
            .locale
            .key(MessageKey::ProfilePriceLeague);
        let view = cx.entity();
        let choices = price_choices
            .iter()
            .map(|league| {
                let view = view.clone();
                let league = league.clone();
                Choice {
                    label: league.clone().into(),
                    active: self.form.price_league() == league,
                    on_pick: Rc::new(move |_, cx| {
                        view.update(cx, |this, cx| {
                            this.form.pick_price_league(league.clone());
                            cx.notify();
                        });
                    }),
                }
            })
            .collect();
        select(
            "prof-price-league",
            required(&label),
            self.form.price_league().to_owned().into(),
            choices,
            false,
            false,
        )
    }

    fn render_league_field(&self, leagues: &[String], cx: &mut Context<Self>) -> gpui_kit::Div {
        let (label, no_characters) = {
            let locale = &self.app_state.read(cx).locale;
            (
                locale.key(MessageKey::ProfileLeague),
                locale.key(MessageKey::ErrorNoCharactersInLeague),
            )
        };
        let view = cx.entity();
        let choices = leagues
            .iter()
            .map(|league| {
                let view = view.clone();
                let league = league.clone();
                Choice {
                    label: league.clone().into(),
                    active: self.form.league() == league,
                    on_pick: Rc::new(move |_, cx| {
                        view.update(cx, |this, cx| {
                            this.form.pick_league(league.clone());
                            this.load_options(Some(league.clone()), cx);
                            cx.notify();
                        });
                    }),
                }
            })
            .collect();
        let no_characters_error = self.form.league_without_characters();
        v_flex()
            .child(select(
                "prof-league",
                required(&label),
                self.form.league().to_owned().into(),
                choices,
                no_characters_error,
                self.loading_options.is_busy(),
            ))
            .when(no_characters_error, |field| {
                field.child(helper_text(no_characters, true))
            })
    }

    /// Legacy's stash tab picker (an MUI Autocomplete): the chosen tabs as
    /// chips bordered in their colour, two of them while the list is closed;
    /// typing filters the league's tabs, a click on one toggles it and the
    /// list stays open.
    fn render_tabs_field(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let (label, none, loading, many_tabs) = {
            let locale = &self.app_state.read(cx).locale;
            (
                locale.key(MessageKey::ProfileStashTabs),
                locale.key(MessageKey::ProfileStashTabsNone),
                locale.key(MessageKey::ProfileOptionsLoading),
                locale.key(MessageKey::ProfileStashTabsWarning),
            )
        };
        let options = self.form.options();
        let chosen: Vec<(String, String, Hsla)> = self
            .form
            .tabs()
            .iter()
            .map(|id| {
                let tab = options.and_then(|o| o.stash_tabs.iter().find(|tab| tab.id == *id));
                (
                    id.clone(),
                    tab.map_or_else(|| id.clone(), |tab| tab.name.clone()),
                    tab_colour(tab.and_then(|tab| tab.colour.as_deref())),
                )
            })
            .collect();
        let shown: Vec<_> = self
            .form
            .shown_tabs(&self.tab_query.read(cx).value())
            .cloned()
            .collect();
        let chosen_ids = self.form.tabs().to_vec();
        let highlight = self.tab_highlight;
        let busy = self.loading_options.is_busy();
        let query = self.tab_query.clone();
        let query_focus = self.tab_query.read(cx).focus_handle(cx);
        let scroll = self.tab_scroll.clone();
        let view = cx.entity();

        let picker = Popover::new("prof-tabs-pop")
            .anchor(Anchor::TopLeft)
            .offset(ui_px(2.))
            .appearance(false)
            .trigger_style(full_width())
            // Opening the list puts the typing in the field.
            .track_focus(&query_focus)
            .open(self.tabs_open)
            .on_open_change({
                let view = view.clone();
                move |open, _, cx| {
                    view.update(cx, |this, cx| this.set_tabs_open(*open, cx));
                }
            })
            .trigger(OpenTrigger::new({
                let view = view.clone();
                move |open| {
                    let limit = if open { chosen.len() } else { CLOSED_CHIPS };
                    let more = chosen.len().saturating_sub(limit);
                    let any = !chosen.is_empty();
                    let look = Look {
                        active: open,
                        ..Look::default()
                    };
                    outlined(label, look)
                        .flex_wrap()
                        .p(ui_px(9.))
                        .pr(ui_px(65.))
                        .cursor_text()
                        // Ahead of the input, which binds these keys too.
                        .capture_action(picker_key::<MoveDown>(&view, PickerKey::Down))
                        .capture_action(picker_key::<MoveUp>(&view, PickerKey::Up))
                        .capture_action(picker_key::<Enter>(&view, PickerKey::Enter))
                        .capture_action(picker_key::<Escape>(&view, PickerKey::Escape))
                        .capture_action(picker_key::<Backspace>(&view, PickerKey::Backspace))
                        .children(chosen.into_iter().take(limit).map(|(id, name, colour)| {
                            let view = view.clone();
                            tab_chip(name, colour).child(
                                div()
                                    .ml(ui_px(-6.))
                                    .mr(ui_px(5.))
                                    .cursor_pointer()
                                    .child(
                                        Icon::new(Material::Cancel)
                                            .size(ui_px(22.))
                                            .text_color(rgba(0xffffff42)),
                                    )
                                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                        cx.stop_propagation();
                                        view.update(cx, |this, cx| {
                                            this.form.toggle_tab(&id);
                                            cx.notify();
                                        });
                                    }),
                            )
                        }))
                        .when(more > 0, |field| {
                            field.child(div().m(ui_px(3.)).child(format!("+{more}")))
                        })
                        .child(
                            Input::new(&query)
                                .appearance(false)
                                .flex_1()
                                .min_w(ui_px(30.))
                                .h(ui_px(38.))
                                .pl(ui_px(5.))
                                .pr(ui_px(4.))
                                .text_base(),
                        )
                        .child(
                            h_flex()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .right(ui_px(10.))
                                .items_center()
                                .when(any, |buttons| {
                                    buttons.child(
                                        div()
                                            .p(ui_px(4.))
                                            .rounded_full()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(rgba(0xffffff14)))
                                            // Shown under the pointer or while open, as MUI's.
                                            .when(!open, |clear| {
                                                clear
                                                    .opacity(0.)
                                                    .group_hover(FIELD_GROUP, |s| s.opacity(1.))
                                            })
                                            .child(Icon::new(Material::Close).size(ui_px(20.)))
                                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                                cx.stop_propagation();
                                                view.update(cx, |this, cx| {
                                                    this.form.clear_tabs();
                                                    cx.notify();
                                                });
                                            }),
                                    )
                                })
                                .child(
                                    div()
                                        .p(ui_px(2.))
                                        .rounded_full()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(rgba(0xffffff14)))
                                        .child(caret(open, false)),
                                ),
                        )
                        .into_any_element()
                }
            }))
            .content(move |_, _, _| {
                let empty = |text: &str| {
                    div()
                        .px_4()
                        .py(ui_px(14.))
                        .text_base()
                        .text_color(rgba(0xffffffb3))
                        .child(text.to_owned())
                };
                let list = div()
                    .id("prof-tabs-scroll")
                    .max_h(ui_px(320.))
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .vertical_scrollbar(&scroll)
                    // A press in the list keeps the typing in the field, as
                    // legacy's.
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default());
                let list = if busy {
                    list.child(empty(&loading))
                } else if shown.is_empty() {
                    list.child(empty(&none))
                } else {
                    list.children(shown.iter().enumerate().map(|(ix, tab)| {
                        let tab_id = tab.id.clone();
                        let click = view.clone();
                        let pointer = view.clone();
                        // The highlight is the hover too, as legacy's.
                        menu_item(("prof-tab-opt", ix), chosen_ids.contains(&tab.id))
                            .relative()
                            // The tab the arrow keys or the pointer point at.
                            .when(highlight == Some(ix), |row| {
                                row.child(div().absolute().inset_0().bg(rgba(0xffffff14)))
                            })
                            .child(
                                div()
                                    .size(ui_px(14.))
                                    .flex_shrink_0()
                                    .rounded(ui_px(3.))
                                    .bg(tab_colour(tab.colour.as_deref())),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(tab.name.clone()))
                            .child(div().opacity(0.6).child(tab.index.to_string()))
                            .on_mouse_move(move |_, _, cx| {
                                pointer.update(cx, |this, cx| {
                                    if this.tab_highlight != Some(ix) {
                                        this.tab_highlight = Some(ix);
                                        cx.notify();
                                    }
                                });
                            })
                            .on_click(move |_, window, cx| {
                                click.update(cx, |this, cx| {
                                    this.toggle_listed_tab(&tab_id, window, cx);
                                });
                            })
                    }))
                };
                menu_panel().w(ui_px(FIELD_WIDTH)).child(list)
            });

        v_flex().child(picker).when(self.form.many_tabs(), |field| {
            // Legacy's MUI warning Alert.
            field.child(
                h_flex()
                    .mt_2()
                    .px_4()
                    .py(ui_px(6.))
                    .gap(ui_px(12.))
                    .rounded(ui_px(4.))
                    .text_sm()
                    .line_height(relative(1.43))
                    .text_color(rgb(0xffe2b7))
                    .bg(rgb(0x191207))
                    .child(
                        Icon::new(Material::Warning)
                            .size(ui_px(22.))
                            .text_color(rgb(0xffa726)),
                    )
                    .child(many_tabs),
            )
        })
    }

    fn render_character_field(&self, characters: &[String], cx: &mut Context<Self>) -> AnyElement {
        let (char_label, none_label) = {
            let locale = &self.app_state.read(cx).locale;
            (
                locale.key(MessageKey::ProfileCharacter),
                locale.key(MessageKey::ProfileNoCharacter),
            )
        };
        let selected = self
            .form
            .character()
            .map_or_else(|| none_label.clone(), str::to_owned);
        let view = cx.entity();
        let none = {
            let view = view.clone();
            Choice {
                label: none_label.into(),
                active: self.form.character().is_none(),
                on_pick: Rc::new(move |_, cx| {
                    view.update(cx, |this, cx| {
                        this.form.pick_character(None);
                        cx.notify();
                    });
                }),
            }
        };
        let choices = std::iter::once(none)
            .chain(characters.iter().map(|character| {
                let view = view.clone();
                let character = character.clone();
                Choice {
                    label: character.clone().into(),
                    active: self.form.character() == Some(character.as_str()),
                    on_pick: Rc::new(move |_, cx| {
                        view.update(cx, |this, cx| {
                            this.form.pick_character(Some(character.clone()));
                            cx.notify();
                        });
                    }),
                }
            }))
            .collect();
        select(
            "prof-char",
            char_label.into(),
            selected.into(),
            choices,
            false,
            false,
        )
    }
}

impl EventEmitter<ProfileDialogEvent> for ProfilesView {}

impl Render for ProfilesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editing = self.form.editing_id().is_some();
        let (
            price_leagues,
            busy,
            title,
            name_label,
            random_name,
            equipment,
            inventory,
            cancel,
            save,
        ) = {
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
                locale.key(MessageKey::ProfileName),
                locale.key(MessageKey::ProfileGenerateName),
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
        let error = self
            .saving
            .error()
            .or(self.loading_options.error())
            .map(|error| self.app_state.read(cx).locale.text(error));
        let options = self.form.options().cloned().unwrap_or_default();
        let name = self.name_input.read(cx).value().to_string();
        let name_error = match self.form.submission(&name) {
            Err(IpcError::Validation {
                field: Field::ProfileName,
                key,
            }) => Some(self.app_state.read(cx).locale.key(key)),
            _ => None,
        };
        let name_look = Look {
            active: self.name_input.read(cx).focus_handle(cx).is_focused(window),
            error: name_error.is_some(),
            disabled: false,
        };
        let can_save = !self.saving.is_busy() && !busy && self.form.can_save(&name);
        let no_character = self.form.character().is_none();

        let name_field = v_flex()
            .child(
                outlined(required(&name_label), name_look)
                    .child(
                        Input::new(&self.name_input)
                            .appearance(false)
                            .flex_1()
                            .h(ui_px(54.))
                            .px(ui_px(14.))
                            .text_base(),
                    )
                    .child(
                        div()
                            .id("prof-random-name")
                            .mr(ui_px(9.))
                            .p(ui_px(5.))
                            .rounded_full()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgba(0xffffff14)))
                            .tooltip(move |window, cx| {
                                Tooltip::new(random_name.clone()).build(window, cx)
                            })
                            .child(Icon::new(Material::Casino).size(ui_px(24.)))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let name = random_profile_name();
                                this.name_input.update(cx, |input, cx| {
                                    input.set_value(name, window, cx);
                                });
                            })),
                    ),
            )
            .when_some(name_error, |field, error| {
                field.child(helper_text(error, true))
            });

        modal_card()
            .w(ui_px(500.))
            .max_h(theme::dialog_height(680., window))
            .pb(ui_px(20.))
            .rounded(ui_px(4.))
            .border_0()
            .child(
                div()
                    .px_6()
                    .py_4()
                    .text_size(ui_px(18.4))
                    .line_height(relative(1.6))
                    .child(title),
            )
            .child(
                // The side padding is inside the scroll, so the checkboxes'
                // round hover areas are not clipped.
                v_flex()
                    .id("prof-fields")
                    .min_h_0()
                    .px_6()
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .pt_4()
                            .gap_6()
                            .child(name_field)
                            .child(self.render_price_league_field(&price_leagues, cx))
                            .child(self.render_league_field(&options.leagues, cx))
                            .child(self.render_tabs_field(cx))
                            .child(self.render_character_field(&options.characters, cx)),
                    )
                    .child(
                        v_flex()
                            .pt_4()
                            .child(checkbox(
                                "prof-include-eq",
                                equipment,
                                self.form.include_equipment(),
                                no_character,
                                cx.listener(|this, checked, _, cx| {
                                    this.form.set_include_equipment(*checked);
                                    cx.notify();
                                }),
                            ))
                            .child(checkbox(
                                "prof-include-inv",
                                inventory,
                                self.form.include_inventory(),
                                no_character,
                                cx.listener(|this, checked, _, cx| {
                                    this.form.set_include_inventory(*checked);
                                    cx.notify();
                                }),
                            )),
                    )
                    .when_some(error, |col, error| col.child(helper_text(error, true))),
            )
            .child(
                h_flex()
                    .px_6()
                    .pt_4()
                    .gap_2()
                    .justify_end()
                    .items_center()
                    .child(text_button("prof-cancel", cancel).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.close(cx);
                        },
                    )))
                    .child(
                        contained_button("prof-save", save, Material::Save, !can_save).when(
                            can_save,
                            |button| {
                                button.on_click(cx.listener(|this, _, _, cx| {
                                    this.save(cx);
                                }))
                            },
                        ),
                    ),
            )
            .into_any_element()
    }
}

/// Chips the stash tab picker shows while its list is closed (legacy
/// `limitTags`).
const CLOSED_CHIPS: usize = 2;

/// A key the stash tab picker takes from its field's input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PickerKey {
    Down,
    Up,
    Enter,
    Escape,
    Backspace,
}

/// Hands the input's action `A` to the picker as `key`, and keeps it from
/// the input when the picker took it.
fn picker_key<A: Action>(
    view: &Entity<ProfilesView>,
    key: PickerKey,
) -> impl Fn(&A, &mut Window, &mut App) + 'static {
    let view = view.clone();
    move |_, window, cx| {
        if view.update(cx, |this, cx| this.tab_key(key, window, cx)) {
            cx.stop_propagation();
        }
    }
}

/// A required field's label: legacy's thin space and asterisk after it.
fn required(label: &str) -> SharedString {
    format!("{label}\u{2009}*").into()
}

/// A chosen tab's MUI chip, bordered in its colour; its delete icon goes
/// in as a child.
fn tab_chip(name: String, colour: Hsla) -> gpui_kit::Div {
    h_flex()
        .max_w_full()
        .h(ui_px(32.))
        .m(ui_px(4.))
        .text_size(ui_px(13.))
        .bg(rgb(0x1e1e1e))
        .border_2()
        .border_color(colour)
        .rounded(ui_px(16.))
        .child(div().min_w_0().px(ui_px(11.)).truncate().child(name))
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use ipc::command::{ProfileOptions, StashTab};

    use super::*;
    use crate::test_support::{app_state, test_core};

    #[test]
    fn random_profile_name_generates_two_words() {
        let name = random_profile_name();
        assert_eq!(name.split_whitespace().count(), 2);
    }

    #[gpui::test]
    fn f2_typing_and_keys_drive_the_stash_tab_picker(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let test = test_core();
        let state = app_state(cx, &test.core);
        let (view, cx) = cx.add_window_view(|window, cx| ProfilesView::new(state, window, cx));
        let tab = |id: &str, name: &str| StashTab {
            id: id.to_owned(),
            name: name.to_owned(),
            index: 0,
            colour: None,
        };
        view.update_in(cx, |view, window, cx| {
            let ninja = ["Settlers".to_owned()];
            view.form = ProfileForm::create(&ninja);
            view.form.options_loaded(
                ProfileOptions {
                    league: Some("Settlers".to_owned()),
                    leagues: vec!["Settlers".to_owned()],
                    stash_tabs: vec![tab("a1", "Currency"), tab("b2", "Maps"), tab("c3", "Dump")],
                    characters: vec!["Exile".to_owned()],
                },
                &ninja,
            );
            view.tab_query.read(cx).focus_handle(cx).focus(window, cx);
        });
        cx.run_until_parked();
        let picker = |cx: &mut gpui::VisualTestContext| {
            view.read_with(cx, |view, cx| {
                (
                    view.tabs_open,
                    view.tab_query.read(cx).value().to_string(),
                    view.form.tabs().to_vec(),
                )
            })
        };

        cx.simulate_input("map");
        assert_eq!(
            picker(cx),
            (true, "map".to_owned(), vec![]),
            "typing opens the list"
        );

        cx.simulate_keystrokes("down enter");
        assert_eq!(
            picker(cx),
            (true, String::new(), vec!["b2".to_owned()]),
            "Enter picks the tab the arrow points at and clears the typing"
        );

        cx.simulate_keystrokes("up enter");
        assert_eq!(
            picker(cx).2,
            ["b2", "c3"],
            "Up from the first tab wraps to the last one"
        );

        cx.simulate_keystrokes("backspace");
        assert_eq!(
            picker(cx).2,
            ["b2"],
            "Backspace with nothing typed drops the last tab"
        );

        cx.simulate_input("du");
        cx.simulate_keystrokes("escape");
        assert_eq!(
            picker(cx),
            (false, "du".to_owned(), vec!["b2".to_owned()]),
            "Escape closes the list and keeps the typing"
        );

        // Focus listeners compare the focus of two drawn frames.
        let draw = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        };
        // Only an active window reports focus changes.
        cx.update(|window, _| window.activate_window());
        draw(cx);
        view.update_in(cx, |view, window, cx| {
            view.name_input.read(cx).focus_handle(cx).focus(window, cx);
        });
        draw(cx);
        assert_eq!(picker(cx).1, "", "leaving the field forgets the typing");
    }
}
