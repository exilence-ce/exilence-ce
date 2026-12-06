//! The Profile dialog's form (F2): its choices and how picking one changes
//! the others. The name lives in the dialog's text input and is passed in.

use exilence_core::profiles;
use ipc::IpcError;
use ipc::command::{NewProfile, ProfileOptions, StashTab};
use ipc::slices::Profile;

/// From this many stash tabs on, the form warns that Snapshots take longer.
const MANY_TABS: usize = 5;

/// The choices of the Create / Edit Profile form.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileForm {
    /// The Profile edited; `None` creates one.
    editing_id: Option<String>,
    league: String,
    price_league: String,
    tabs: Vec<String>,
    character: Option<String>,
    include_equipment: bool,
    include_inventory: bool,
    /// The league's leagues, tabs and characters, once loaded.
    options: Option<ProfileOptions>,
}

impl ProfileForm {
    /// A form creating a Profile, priced in poe.ninja's first league. Never a
    /// GGG league (D21): without price leagues the price league stays empty
    /// and the form cannot be saved.
    pub fn create(price_leagues: &[String]) -> Self {
        Self {
            price_league: price_leagues.first().cloned().unwrap_or_default(),
            ..Self::default()
        }
    }

    /// A form editing `profile`.
    pub fn edit(profile: Profile) -> Self {
        Self {
            editing_id: Some(profile.id),
            league: profile.league_id,
            price_league: profile.price_league_id,
            tabs: profile.stash_tab_ids,
            character: profile.character_name,
            include_equipment: profile.include_equipment,
            include_inventory: profile.include_inventory,
            options: None,
        }
    }

    pub fn editing_id(&self) -> Option<&str> {
        self.editing_id.as_deref()
    }

    /// The chosen league; empty until one is chosen or the options bring one.
    pub fn league(&self) -> &str {
        &self.league
    }

    pub fn price_league(&self) -> &str {
        &self.price_league
    }

    pub fn tabs(&self) -> &[String] {
        &self.tabs
    }

    pub fn character(&self) -> Option<&str> {
        self.character.as_deref()
    }

    pub const fn include_equipment(&self) -> bool {
        self.include_equipment
    }

    pub const fn include_inventory(&self) -> bool {
        self.include_inventory
    }

    pub const fn options(&self) -> Option<&ProfileOptions> {
        self.options.as_ref()
    }

    /// Takes the options loaded for the league; without a league yet, it
    /// takes theirs, and without a price league poe.ninja's first of
    /// `price_leagues`, which may have arrived since the form opened.
    pub fn options_loaded(&mut self, options: ProfileOptions, price_leagues: &[String]) {
        if self.league.is_empty()
            && let Some(league) = &options.league
        {
            self.league.clone_from(league);
        }
        if self.price_league.is_empty() {
            self.price_league = price_leagues.first().cloned().unwrap_or_default();
        }
        self.options = Some(options);
    }

    pub fn pick_price_league(&mut self, league: String) {
        self.price_league = league;
    }

    /// Picks `league`: its tabs and characters are another league's, so the
    /// tabs, the character and the include options start over until its
    /// options load.
    pub fn pick_league(&mut self, league: String) {
        self.league = league;
        self.tabs.clear();
        self.character = None;
        self.include_equipment = false;
        self.include_inventory = false;
        self.options = None;
    }

    pub fn toggle_tab(&mut self, id: &str) {
        if let Some(pos) = self.tabs.iter().position(|tab| tab == id) {
            self.tabs.remove(pos);
        } else {
            self.tabs.push(id.to_owned());
        }
    }

    pub fn clear_tabs(&mut self) {
        self.tabs.clear();
    }

    /// Picks a character, or none, which turns both include options off.
    pub fn pick_character(&mut self, character: Option<String>) {
        if character.is_none() {
            self.include_equipment = false;
            self.include_inventory = false;
        }
        self.character = character;
    }

    /// Includes the character's equipment; only with a character.
    pub fn set_include_equipment(&mut self, include: bool) {
        self.include_equipment = include && self.character.is_some();
    }

    /// Includes the character's inventory; only with a character.
    pub fn set_include_inventory(&mut self, include: bool) {
        self.include_inventory = include && self.character.is_some();
    }

    /// Whether so many tabs are picked that Snapshots take longer.
    pub fn many_tabs(&self) -> bool {
        self.tabs.len() >= MANY_TABS
    }

    /// Whether the league's options loaded without a character.
    pub fn league_without_characters(&self) -> bool {
        self.options
            .as_ref()
            .is_some_and(|options| options.characters.is_empty())
    }

    /// The league's stash tabs the picker lists for `query`: those whose
    /// legacy option label, `name (id: …)`, contains it, ignoring case.
    pub fn shown_tabs(&self, query: &str) -> Vec<StashTab> {
        let query = query.to_lowercase();
        self.options
            .iter()
            .flat_map(|options| &options.stash_tabs)
            .filter(|tab| {
                format!("{} (id: {})", tab.name, tab.id)
                    .to_lowercase()
                    .contains(&query)
            })
            .cloned()
            .collect()
    }

    /// The Profile to save with `name`, as the core accepts it.
    pub fn submission(&self, name: &str) -> Result<NewProfile, IpcError> {
        let profile = NewProfile {
            name: name.trim().to_owned(),
            league_id: self.league.clone(),
            price_league_id: self.price_league.clone(),
            stash_tab_ids: self.tabs.clone(),
            character_name: self.character.clone(),
            include_equipment: self.include_equipment,
            include_inventory: self.include_inventory,
        };
        profiles::validate(&profile)?;
        Ok(profile)
    }

    /// Whether the form can be saved with `name`: the core accepts it and the
    /// league's options show characters.
    pub fn can_save(&self, name: &str) -> bool {
        self.options
            .as_ref()
            .is_some_and(|options| !options.characters.is_empty())
            && self.submission(name).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use ipc::Field;

    use super::*;

    fn options(league: &str, characters: &[&str]) -> ProfileOptions {
        ProfileOptions {
            league: Some(league.to_owned()),
            leagues: vec![league.to_owned(), "Standard".to_owned()],
            stash_tabs: Vec::new(),
            characters: characters.iter().map(|&c| c.to_owned()).collect(),
        }
    }

    fn ninja() -> Vec<String> {
        vec!["Settlers".to_owned(), "Standard".to_owned()]
    }

    /// A form creating a Profile in Settlers with one character picked.
    fn filled() -> ProfileForm {
        let mut form = ProfileForm::create(&ninja());
        form.options_loaded(options("Settlers", &["Exile"]), &ninja());
        form.pick_character(Some("Exile".to_owned()));
        form
    }

    #[test]
    fn f2_d21_a_new_profile_takes_the_first_price_league_and_the_options_league() {
        let mut form = ProfileForm::create(&ninja());
        assert_eq!(form.price_league(), "Settlers");
        assert_eq!(form.league(), "");
        form.options_loaded(options("Settlers", &["Exile"]), &ninja());
        assert_eq!(form.league(), "Settlers");
        assert!(form.can_save("Main"));

        let mut no_ninja_yet = ProfileForm::create(&[]);
        assert_eq!(no_ninja_yet.price_league(), "");
        no_ninja_yet.options_loaded(options("Settlers", &["Exile"]), &[]);
        assert!(!no_ninja_yet.can_save("Main"));
        no_ninja_yet.options_loaded(options("Settlers", &["Exile"]), &ninja());
        assert_eq!(no_ninja_yet.price_league(), "Settlers");
    }

    #[test]
    fn f2_editing_keeps_the_profiles_league_when_its_options_load() {
        let mut form = ProfileForm::edit(Profile {
            id: "p1".to_owned(),
            name: "Main".to_owned(),
            league_id: "Standard".to_owned(),
            price_league_id: "Standard".to_owned(),
            stash_tab_ids: vec!["t1".to_owned()],
            character_name: Some("Exile".to_owned()),
            include_equipment: true,
            include_inventory: false,
        });
        form.options_loaded(options("Settlers", &["Exile"]), &ninja());
        assert_eq!(form.editing_id(), Some("p1"));
        assert_eq!(form.league(), "Standard");
        assert_eq!(form.tabs(), ["t1"]);
        assert!(form.include_equipment());
    }

    #[test]
    fn f2_changing_the_league_resets_tabs_character_and_include_options() {
        let mut form = filled();
        form.toggle_tab("t1");
        form.set_include_equipment(true);
        form.set_include_inventory(true);

        form.pick_league("Standard".to_owned());
        assert_eq!(form.league(), "Standard");
        assert!(form.tabs().is_empty());
        assert_eq!(form.character(), None);
        assert!(!form.include_equipment() && !form.include_inventory());
        assert!(!form.can_save("Main"), "until the league's options load");
    }

    #[test]
    fn f2_the_include_options_need_a_character() {
        let mut form = ProfileForm::create(&ninja());
        form.set_include_equipment(true);
        assert!(!form.include_equipment());

        let mut form = filled();
        form.set_include_equipment(true);
        form.set_include_inventory(true);
        form.pick_character(None);
        assert!(!form.include_equipment() && !form.include_inventory());
    }

    #[test]
    fn f2_save_needs_a_name_both_leagues_and_a_league_with_characters() {
        let form = filled();
        assert!(form.can_save("Main"));
        assert!(!form.can_save("  "));
        assert!(matches!(
            form.submission("  "),
            Err(IpcError::Validation {
                field: Field::ProfileName,
                ..
            })
        ));
        assert_eq!(
            form.submission(" Main ").map(|p| p.name).ok().as_deref(),
            Some("Main")
        );

        let mut empty_league = ProfileForm::create(&ninja());
        empty_league.options_loaded(options("Settlers", &[]), &ninja());
        assert!(empty_league.league_without_characters());
        assert!(!empty_league.can_save("Main"));
    }

    #[test]
    fn f2_five_tabs_or_more_warn_and_a_tab_toggles() {
        let mut form = filled();
        for tab in ["t1", "t2", "t3", "t4"] {
            form.toggle_tab(tab);
        }
        assert!(!form.many_tabs());
        form.toggle_tab("t5");
        assert!(form.many_tabs());
        form.toggle_tab("t1");
        assert_eq!(form.tabs(), ["t2", "t3", "t4", "t5"]);
    }

    #[test]
    fn f2_typing_filters_the_stash_tabs_by_name_or_id_ignoring_case() {
        let tab = |id: &str, name: &str| StashTab {
            id: id.to_owned(),
            name: name.to_owned(),
            index: 0,
            colour: None,
        };
        let mut form = ProfileForm::create(&ninja());
        let mut loaded = options("Settlers", &["Exile"]);
        loaded.stash_tabs = vec![tab("a1", "Currency"), tab("b2", "Maps"), tab("c3", "Dump")];
        form.options_loaded(loaded, &ninja());
        let ids = |query: &str| -> Vec<String> {
            form.shown_tabs(query).into_iter().map(|t| t.id).collect()
        };
        assert_eq!(ids(""), ["a1", "b2", "c3"]);
        assert_eq!(ids("MAP"), ["b2"]);
        assert_eq!(ids("c3"), ["c3"]);
        assert!(ids("Uniques").is_empty());
    }
}
