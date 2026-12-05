//! The `settings` table (`client-schema.sql`): one JSON value per key, read
//! into the `settings` slice. A missing key means its default.

use std::fs;
use std::io;
use std::ops::RangeInclusive;
use std::path::Path;
use std::sync::Arc;

use domain::pricing::PricingOptions;
use ipc::command::SettingsPatch;
use ipc::slices::{ITEM_TABLE_PAGE_SIZES, Settings};
use ipc::{Field, IpcError, MessageKey};
use serde_json::{Map, Value};
use sqlx::SqlitePool;

use crate::AppCore;

/// The stored settings. A stored value that does not fit its setting (written
/// by a newer version, or hand-edited) is logged and leaves the default; keys
/// the slice does not hold are ignored.
pub async fn load(pool: &SqlitePool) -> sqlx::Result<Settings> {
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT key, value FROM settings")
        .fetch_all(pool)
        .await?;
    let mut settings = Settings::default();
    for (key, value) in rows {
        let value = match serde_json::from_str(&value) {
            Ok(value) => value,
            Err(error) => {
                log::warn!("ignoring the stored setting {key}: {error}");
                continue;
            }
        };
        let merged = check(&key, &value).and_then(|()| {
            merge(&mut settings, Map::from_iter([(key.clone(), value)])).map_err(|e| e.to_string())
        });
        if let Err(error) = merged {
            log::warn!("ignoring the stored setting {key}: {error}");
        }
    }
    Ok(settings)
}

/// Whether `value` fits the setting `key`: its type and range ([`validate`]). Keys the slice
/// does not hold fit.
pub fn check(key: &str, value: &Value) -> Result<(), String> {
    let entry = Map::from_iter([(key.to_owned(), value.clone())]);
    let patch = serde_json::from_value::<SettingsPatch>(Value::Object(entry.clone()))
        .map_err(|e| e.to_string())?;
    validate(&patch).map_err(|e| e.to_string())?;
    merge(&mut Settings::default(), entry).map_err(|e| e.to_string())
}

/// The interval of auto-snapshot in minutes (F4).
pub const AUTO_SNAPSHOT_MINUTES: RangeInclusive<u32> = 5..=1000;
/// The per-item price threshold in chaos (F5).
pub const PRICE_THRESHOLD: RangeInclusive<f64> = 0.0..=100.0;
/// The total price threshold in chaos (F5).
pub const TOTAL_PRICE_THRESHOLD: RangeInclusive<f64> = 0.0..=5000.0;
/// The UI scale in percent, in steps of [`UI_SCALE_STEP`] (F17).
pub const UI_SCALE: RangeInclusive<u32> = 50..=150;
pub const UI_SCALE_STEP: u32 = 10;
/// Modern Dark's glass opacity in percent (F17).
pub const GLASS_OPACITY: RangeInclusive<u32> = 10..=100;

/// The pricing options (F5) the settings hold now.
pub fn pricing_options(settings: &Settings) -> PricingOptions {
    PricingOptions {
        low_confidence_pricing: settings.low_confidence_pricing,
        price_threshold: settings.price_threshold,
        total_price_threshold: settings.total_price_threshold,
        exempt_lifeforce_and_markers: settings.exempt_lifeforce_and_markers,
    }
}

/// Checks the ranges of the settings `patch` sets (`client-schema.sql`): the
/// first one outside its range fails as a field validation.
pub fn validate(patch: &SettingsPatch) -> Result<(), IpcError> {
    let out_of_range = |field| IpcError::Validation {
        field,
        key: MessageKey::ErrorSettingOutOfRange,
    };
    if patch
        .auto_snapshot_minutes
        .is_some_and(|m| !AUTO_SNAPSHOT_MINUTES.contains(&m))
    {
        return Err(out_of_range(Field::AutoSnapshotMinutes));
    }
    if patch
        .price_threshold
        .is_some_and(|t| !PRICE_THRESHOLD.contains(&t))
    {
        return Err(out_of_range(Field::PriceThreshold));
    }
    if patch
        .total_price_threshold
        .is_some_and(|t| !TOTAL_PRICE_THRESHOLD.contains(&t))
    {
        return Err(out_of_range(Field::TotalPriceThreshold));
    }
    if patch
        .ui_scale
        .is_some_and(|s| !UI_SCALE.contains(&s) || s % UI_SCALE_STEP != 0)
    {
        return Err(out_of_range(Field::UiScale));
    }
    if patch
        .glass_opacity
        .is_some_and(|o| !GLASS_OPACITY.contains(&o))
    {
        return Err(out_of_range(Field::GlassOpacity));
    }
    if patch
        .item_table_page_size
        .is_some_and(|s| !ITEM_TABLE_PAGE_SIZES.contains(&s))
    {
        return Err(out_of_range(Field::ItemTablePageSize));
    }
    Ok(())
}

/// Stores every setting `patch` sets, in one transaction, and returns them as
/// key → value. Out-of-range values are refused ([`validate`]); nothing is
/// stored then.
pub async fn save(
    pool: &SqlitePool,
    patch: &SettingsPatch,
) -> Result<Map<String, Value>, IpcError> {
    validate(patch)?;
    let entries = entries(patch);
    store(pool, &entries).await.map_err(crate::internal)?;
    Ok(entries)
}

/// Stores the settings `patch` sets and pushes the `settings` slice; the
/// auto-snapshot timer, the log level and the charts follow (F4, F5, F9–F11,
/// F14, F15, F17, F20).
pub async fn update(core: &Arc<AppCore>, patch: SettingsPatch) -> Result<(), IpcError> {
    let entries = save(&core.pool, &patch).await?;
    let old = core.store.read(Settings::clone);
    let mut merged = Ok(());
    core.store
        .update::<Settings>(|s| merged = merge(s, entries));
    merged.map_err(crate::internal)?;
    crate::auto_snapshot::settings_changed(core, &old);
    if let Some(on) = patch.debug_mode {
        crate::diagnostics::set_debug_mode(core, on);
    }
    if patch.chart_time_span.is_some() {
        crate::charts::push(core).await;
    }
    Ok(())
}

/// Stores that the tour ended and What's New opened by itself (F19), and
/// returns them as key → value. Not part of [`SettingsPatch`]: only
/// `complete_tour` sets them.
pub async fn save_tour_completed(pool: &SqlitePool) -> sqlx::Result<Map<String, Value>> {
    let entries = Map::from_iter(
        ["tour_completed", "whats_new_shown"].map(|key| (key.to_owned(), Value::Bool(true))),
    );
    store(pool, &entries).await?;
    Ok(entries)
}

async fn store(pool: &SqlitePool, entries: &Map<String, Value>) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    for (key, value) in entries {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) \
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .bind(value.to_string())
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// The file where earlier builds kept the appearance settings, in the app
/// data directory, with each old key and the setting it becomes.
const UI_PREFS_FILE: &str = "ui-prefs.json";
const UI_PREFS_KEYS: [(&str, &str); 4] = [
    ("theme", "theme"),
    ("accent", "accent_color"),
    ("glass_opacity_pct", "glass_opacity"),
    ("smooth_scrolling", "smooth_scrolling"),
];

/// Carries the appearance settings an earlier build kept in `ui-prefs.json`
/// in `data_dir` over into the settings, once: each value that fits its
/// setting is stored unless the settings hold that key already, then the file
/// is deleted. A file that is not a JSON object carries nothing over.
/// Failures are logged: the start goes on with what the settings hold.
pub async fn carry_over_ui_prefs(pool: &SqlitePool, data_dir: &Path) {
    let path = data_dir.join(UI_PREFS_FILE);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(error) => {
            log::warn!("cannot read {}: {error}", path.display());
            return;
        }
    };
    let mut entries = Map::new();
    match serde_json::from_slice(&bytes) {
        Ok(Value::Object(prefs)) => {
            for (old, key) in UI_PREFS_KEYS {
                let Some(value) = prefs.get(old) else {
                    continue;
                };
                // Earlier builds wrote the variant names (`ModernDark`).
                let value = match value {
                    Value::String(name) => Value::String(snake_case(name)),
                    value => value.clone(),
                };
                match check(key, &value) {
                    Ok(()) => {
                        entries.insert(key.to_owned(), value);
                    }
                    Err(error) => log::warn!("not carrying over {old} {value}: {error}"),
                }
            }
        }
        _ => log::warn!("{UI_PREFS_FILE} is not a JSON object; carrying nothing over"),
    }
    if let Err(error) = store_missing(pool, &entries).await {
        log::warn!("cannot carry over {UI_PREFS_FILE}: {error}");
        return;
    }
    if let Err(error) = fs::remove_file(&path) {
        log::warn!("cannot delete {}: {error}", path.display());
    }
}

/// `ModernDark` as `modern_dark`.
fn snake_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (i, c) in name.char_indices() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// Stores the settings in `entries` whose keys the settings do not hold yet.
async fn store_missing(pool: &SqlitePool, entries: &Map<String, Value>) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    for (key, value) in entries {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO NOTHING",
        )
        .bind(key)
        .bind(value.to_string())
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// The settings `patch` sets, as key → value.
fn entries(patch: &SettingsPatch) -> Map<String, Value> {
    match serde_json::to_value(patch) {
        Ok(Value::Object(entries)) => entries,
        _ => unreachable!("a SettingsPatch serializes to an object"),
    }
}

/// Sets the settings in `entries` (key → value) on `settings`; keys
/// `settings` does not hold are ignored. On error `settings` is unchanged.
pub fn merge(settings: &mut Settings, entries: Map<String, Value>) -> serde_json::Result<()> {
    let Value::Object(mut merged) = serde_json::to_value(&*settings)? else {
        unreachable!("Settings serializes to an object");
    };
    for (key, value) in entries {
        if let Some(slot) = merged.get_mut(&key) {
            *slot = value;
        }
    }
    *settings = serde_json::from_value(Value::Object(merged))?;
    Ok(())
}
