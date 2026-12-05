//! The argument and result types of the core's calls. Every call fails
//! with [`crate::IpcError`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::slices::{
    AccentColor, AppTheme, ColumnPreset, Currency, ExitAction, ItemColumn, ItemTableSort, Platform,
    Profile, ReleaseChannel, TimeSpan,
};

/// The settings to change; `None` keeps a setting. Each field is named as its
/// [`crate::slices::Settings`] field and its key in the `settings` table.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SettingsPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_action: Option<ExitAction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nav_drawer_open: Option<bool>,
    /// Takes effect at the next start (F16).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_channel: Option<ReleaseChannel>,
    /// Set by `start_login` (F1).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform: Option<Platform>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_snapshot: Option<bool>,
    /// 5..=1000 (F4).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_snapshot_minutes: Option<u32>,
    /// Applies from the next Snapshot (F5).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub low_confidence_pricing: Option<bool>,
    /// Chaos, 0..=100; applies from the next Snapshot (F5).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_threshold: Option<f64>,
    /// Chaos, 0..=5000; applies from the next Snapshot (F5).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_price_threshold: Option<f64>,
    /// Exempt Harvest lifeforce and Rogue's Markers from `price_threshold`;
    /// applies from the next Snapshot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exempt_lifeforce_and_markers: Option<bool>,
    /// Percent, 50..=150 in steps of 10; applies at once (F17).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui_scale: Option<u32>,
    /// Applies at once (F17).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<AppTheme>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent_color: Option<AccentColor>,
    /// Percent, 10..=100.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub glass_opacity: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub smooth_scrolling: Option<bool>,
    /// Applies at once (F20).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub debug_mode: Option<bool>,
    /// The currency values are shown in (F9).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub currency: Option<Currency>,
    /// The item table's layout (F11), remembered as the user changes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_table_sort: Option<ItemTableSort>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_table_column_widths: Option<BTreeMap<ItemColumn, u32>>,
    /// One of [`crate::slices::ITEM_TABLE_PAGE_SIZES`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_table_page_size: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_table_presets: Option<Vec<ColumnPreset>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_table_active_preset: Option<String>,
    /// The net worth chart's time span; the `charts` slice follows (F10).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chart_time_span: Option<TimeSpan>,
    /// The net worth chart section is open (F10).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub net_worth_chart_open: Option<bool>,
    /// The per-tab chart section is open (F10).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab_chart_open: Option<bool>,
    /// The item table section is open (F10).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items_open: Option<bool>,
}

/// An issue template of the client's repository; the bug report asks for
/// the Diagnostics bundle (F19, F20).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueTemplate {
    FeatureRequest,
    BugReport,
}

/// One Snapshot of the removal list (F12).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SnapshotEntry {
    pub id: String,
    /// Unix ms.
    pub created_at: i64,
    /// Chaos.
    pub total_value: f64,
    /// Whether its items are kept: false once retention dropped them, and
    /// for imported Snapshots, which never had them (F12, F21).
    pub item_detail: bool,
}

/// The Profile dialog's choices for one league.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileOptions {
    /// The league the tabs and characters belong to; `None` without
    /// characters.
    pub league: Option<String>,
    /// The leagues of the account's characters, in character order.
    pub leagues: Vec<String>,
    /// The league's stash tabs in GGG's order, folder tabs replaced by their
    /// child tabs (F3).
    pub stash_tabs: Vec<StashTab>,
    /// Names of the league's characters.
    pub characters: Vec<String>,
}

/// A stash tab in the tab picker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StashTab {
    pub id: String,
    pub name: String,
    /// GGG's position of the tab.
    pub index: u32,
    /// RGB hex without `#`, e.g. `7c5436`.
    pub colour: Option<String>,
}

/// A Profile before it exists: every field but the id, which the core mints.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewProfile {
    pub name: String,
    pub league_id: String,
    pub price_league_id: String,
    pub stash_tab_ids: Vec<String>,
    pub character_name: Option<String>,
    pub include_equipment: bool,
    pub include_inventory: bool,
}

impl NewProfile {
    /// The Profile with id `id`.
    pub fn with_id(self, id: String) -> Profile {
        Profile {
            id,
            name: self.name,
            league_id: self.league_id,
            price_league_id: self.price_league_id,
            stash_tab_ids: self.stash_tab_ids,
            character_name: self.character_name,
            include_equipment: self.include_equipment,
            include_inventory: self.include_inventory,
        }
    }
}

/// One poe.ninja price of the price table (F6).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PriceTableRow {
    pub key: PriceKey,
    /// poe.ninja's price in chaos.
    pub price: f64,
    /// The custom price in chaos, if set.
    pub custom_price: Option<f64>,
    /// "Price last 7 days" (D3); `None` shows N/A.
    pub trend: Option<crate::slices::PriceTrend>,
    /// The entry's poe.ninja page (D3).
    pub ninja_url: Option<String>,
}

/// The fields that identify a poe.ninja price entry (legacy `findPrice`),
/// as `domain::pricing::PriceKey`. `None` is a field the entry lacks.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PriceKey {
    pub name: String,
    pub icon: String,
    pub frame_type: Option<u32>,
    pub variant: Option<String>,
    pub links: Option<u32>,
    pub quality: Option<u32>,
    pub level: Option<u32>,
    pub ilvl: Option<u32>,
    pub tier: Option<u32>,
    pub corrupted: Option<bool>,
    pub elder: Option<bool>,
    pub shaper: Option<bool>,
}

/// A Group's name and its password, empty for none (F13).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupForm {
    pub name: String,
    pub password: String,
}
