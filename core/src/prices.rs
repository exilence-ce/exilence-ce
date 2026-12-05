//! Prices (F5, client-background-work.md, prices): the price tables of the
//! price leagues, in memory only (`client-schema.sql`), and the custom
//! prices (F6), stored per price league.
//!
//! - The active price league's prices load at session start and when the
//!   active Profile changes to another price league ([`follow_active`]).
//! - A check every minute ([`check`]) refetches them when older than
//!   60 minutes; it skips while a Snapshot runs, and the next tick catches
//!   up. Only the active price league is checked.
//! - Other price leagues load on demand ([`ensure`], the custom-price table
//!   of F6), when missing or older than 60 minutes.
//! - A failure keeps the previous table and fetched-at time.
//! - A load replaces a table in one swap, so a Snapshot prices against the
//!   table in memory when it starts pricing ([`PriceTables::get`]).
//! - A custom-price change pushes `prices`, whose ex/div rates use the
//!   custom prices (F9); a Snapshot reads them with [`custom_prices`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use domain::pricing::{self, CustomPrice, PriceEntry, PriceKey};
use ipc::command::{self, PriceTableRow};
use ipc::slices::{PriceAvailability, PriceTrend, Prices, Profiles, Status, TrendPoint};
use ipc::{Field, IpcError, MessageKey};
use ninja::Overviews;
use sqlx::SqlitePool;

use crate::AppCore;
use crate::scheduler::Deadline;
use crate::session_start::signed_in;
use crate::{internal, items, profiles};

/// Prices older than this are fetched again.
pub const MAX_AGE_MS: i64 = 60 * 60 * 1000;
/// How often the active price league's prices are checked.
pub const CHECK_MS: i64 = 60 * 1000;

/// A price league's prices as last fetched.
struct League {
    table: Arc<Vec<PriceEntry>>,
    fetched_at: i64,
    overviews: Overviews,
}

/// The price tables by price league, managed by the app.
#[derive(Default)]
pub struct PriceTables {
    leagues: Mutex<HashMap<String, League>>,
    /// The price league loading now.
    updating: Mutex<Option<String>>,
    /// One load at a time.
    loading: tokio::sync::Mutex<()>,
}

impl PriceTables {
    fn leagues(&self) -> MutexGuard<'_, HashMap<String, League>> {
        self.leagues.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn updating(&self) -> MutexGuard<'_, Option<String>> {
        self.updating.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The price table of `league` in memory now and when it was fetched;
    /// `None` before it first loaded. Empty: poe.ninja has no prices for it.
    pub fn get(&self, league: &str) -> Option<(Arc<Vec<PriceEntry>>, i64)> {
        self.leagues()
            .get(league)
            .map(|l| (l.table.clone(), l.fetched_at))
    }
}

/// The active Profile's price league.
pub fn active_price_league(core: &AppCore) -> Option<String> {
    core.store.read(|p: &Profiles| {
        let active = p.active_profile_id.as_ref()?;
        p.profiles
            .iter()
            .find(|profile| &profile.id == active)
            .map(|profile| profile.price_league_id.clone())
    })
}

/// Why [`ensure`] loaded no prices; a previous table stays.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error(transparent)]
    Ninja(#[from] ninja::Error),
    /// A refresh of a league that has prices came back empty: taken for a
    /// poe.ninja outage, not for prices that are gone.
    #[error("the refresh came back empty")]
    Empty,
}

/// The price table of `league`, fetched first when missing or older than
/// [`MAX_AGE_MS`]. A failure keeps the previous table and fetched-at time,
/// as does a refresh finding no prices for a league that has some. A
/// refresh with the same prices keeps the held table, so nothing built from
/// it is rebuilt. Pushes `prices`, and `items` after a load, whose trends
/// come from the table (D3).
pub async fn ensure(core: &Arc<AppCore>, league: &str) -> Result<Arc<Vec<PriceEntry>>, LoadError> {
    let tables = &core.price_tables;
    let _loading = tables.loading.lock().await;
    let previous = tables.get(league);
    if let Some((table, fetched_at)) = &previous
        && core.scheduler.now() - fetched_at < MAX_AGE_MS
    {
        return Ok(table.clone());
    }
    *tables.updating() = Some(league.to_owned());
    push(core).await;
    let mut overviews = tables
        .leagues()
        .get(league)
        .map(|l| l.overviews.clone())
        .unwrap_or_default();
    let fetched = core.ninja.price_table(league, &mut overviews).await;
    let result = match fetched {
        // No prices (e.g. 404 everywhere): right for a league that never had
        // any, but a refresh must not swap a table for nothing.
        Ok(entries)
            if entries.is_empty()
                && previous
                    .as_ref()
                    .is_some_and(|(table, _)| !table.is_empty()) =>
        {
            let error = LoadError::Empty;
            log::warn!("prices of {league} did not refresh, kept the previous ones: {error}");
            Err(error)
        }
        Ok(entries) => {
            log::info!("loaded {} prices of {league}", entries.len());
            let table = match previous {
                Some((held, _)) if *held == entries => held,
                _ => Arc::new(entries),
            };
            tables.leagues().insert(
                league.to_owned(),
                League {
                    table: table.clone(),
                    fetched_at: core.scheduler.now(),
                    overviews,
                },
            );
            Ok(table)
        }
        Err(error) => {
            log::warn!("prices of {league} did not load: {error}");
            Err(error.into())
        }
    };
    *tables.updating() = None;
    push(core).await;
    if result.is_ok() {
        items::push(core).await;
    }
    result
}

/// The active price league's prices, loaded when missing or old; a failure
/// is only logged, the minute check retries.
pub async fn ensure_active(core: &Arc<AppCore>) {
    if let Some(league) = active_price_league(core) {
        // Logged by `ensure`.
        let _ = ensure(core, &league).await;
    }
}

/// After the `profiles` slice changed: when the active price league is
/// another than `prices` shows, shows it and loads its prices in the
/// background.
pub async fn follow_active(core: &Arc<AppCore>) {
    let league = active_price_league(core);
    let shown = core.store.read(|p: &Prices| p.price_league_id.clone());
    if league == shown {
        return;
    }
    push(core).await;
    if league.is_some() && signed_in(core) {
        core.spawn({
            let core = Arc::clone(core);
            async move { ensure_active(&core).await }
        });
    }
}

/// The minute check: sets the next one, then, unless a Snapshot runs,
/// loads the active price league's prices when older than 60 minutes. Stops
/// once signed out.
pub fn check(core: &Arc<AppCore>) {
    if !signed_in(core) {
        return;
    }
    core.scheduler.set_in(Deadline::PriceCheck, CHECK_MS);
    if core.store.read(|s: &Status| s.snapshot_running) {
        log::debug!("price check skipped: a Snapshot runs");
        return;
    }
    core.spawn({
        let core = Arc::clone(core);
        async move { ensure_active(&core).await }
    });
}

/// Pushes `prices` for the active price league. The slice is computed and
/// pushed under one lock, so a push never overwrites a newer one.
pub async fn push(core: &AppCore) {
    let tables = &core.price_tables;
    // Read before the state the slice is computed from, so a later push
    // sees custom prices at least as new.
    let custom_league = active_price_league(core);
    let custom = match &custom_league {
        Some(league) => custom_prices(&core.pool, league)
            .await
            .unwrap_or_else(|error| {
                log::error!("cannot load the custom prices: {error}");
                Vec::new()
            }),
        None => Vec::new(),
    };
    let _pushing = core.pushing_prices.lock().await;
    let league = active_price_league(core);
    let custom: &[CustomPrice] = if league == custom_league {
        &custom
    } else {
        &[]
    };
    let loaded = league.as_deref().and_then(|l| tables.get(l));
    let updating = league.is_some() && *tables.updating() == league;
    let availability = match &loaded {
        _ if updating => PriceAvailability::Loading,
        None => PriceAvailability::NotLoaded,
        Some((table, _)) if table.is_empty() => PriceAvailability::Unavailable,
        Some(_) => PriceAvailability::Available,
    };
    let rate = |name| {
        loaded
            .as_ref()
            .and_then(|(table, _)| pricing::currency_rate(table, custom, name))
    };
    let icon = |name: &str| {
        loaded
            .as_ref()
            .and_then(|(table, _)| table.iter().find(|e| e.key.name == name))
            .map(|e| e.key.icon.clone())
            .filter(|s| !s.is_empty())
    };
    let prices = Prices {
        fetched_at: loaded.as_ref().map(|(_, at)| *at),
        availability,
        exalted_rate: rate("Exalted Orb"),
        divine_rate: rate("Divine Orb"),
        mirror_rate: rate("Mirror of Kalandra"),
        divine_icon: icon("Divine Orb"),
        mirror_icon: icon("Mirror of Kalandra"),
        price_league_id: league,
    };
    core.store.update::<Prices>(|p| *p = prices);
}

type CustomPriceRow = (
    String,
    String,
    Option<i64>,
    Option<String>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    f64,
);

/// The custom prices of `league` (F6), as `domain::pricing::PriceTable::new`
/// takes them: a Snapshot reads them when it starts pricing.
pub async fn custom_prices(pool: &SqlitePool, league: &str) -> sqlx::Result<Vec<CustomPrice>> {
    let rows: Vec<CustomPriceRow> = sqlx::query_as(
        "SELECT name, icon, frame_type, variant, links, quality, level, ilvl, tier, \
         corrupted, elder, shaper, value FROM custom_prices WHERE price_league_id = ?1",
    )
    .bind(league)
    .fetch_all(pool)
    .await?;
    let number = |v: Option<i64>| v.and_then(|v| u32::try_from(v).ok());
    Ok(rows
        .into_iter()
        .map(
            |(
                name,
                icon,
                frame_type,
                variant,
                links,
                quality,
                level,
                ilvl,
                tier,
                corrupted,
                elder,
                shaper,
                value,
            )| {
                CustomPrice {
                    key: PriceKey {
                        name,
                        icon,
                        frame_type: number(frame_type),
                        variant,
                        links: number(links),
                        quality: number(quality),
                        level: number(level),
                        ilvl: number(ilvl),
                        tier: number(tier),
                        corrupted,
                        elder,
                        shaper,
                    },
                    value,
                }
            },
        )
        .collect())
}

/// `get_price_table(price_league)`: the prices of `league` with their custom
/// prices, loaded first when missing or old; older map generations are left
/// out (F6). When the load fails the previous table serves, if any. Loads
/// the price leagues for the league selector when the `profiles` slice has
/// none (D21).
pub async fn price_table(
    core: &Arc<AppCore>,
    league: &str,
) -> Result<Vec<PriceTableRow>, IpcError> {
    if let Err(error) = profiles::price_leagues(core).await {
        log::warn!("the price leagues did not load: {error}");
    }
    let table = match ensure(core, league).await {
        Ok(table) => table,
        // Logged by `ensure`.
        Err(error) => match core.price_tables.get(league) {
            Some((table, _)) => table,
            None if matches!(error, LoadError::Ninja(ref e) if e.is_rate_limited()) => {
                return Err(IpcError::NinjaRateLimited);
            }
            None => return Err(internal(error)),
        },
    };
    let custom = custom_prices(&core.pool, league).await.map_err(internal)?;
    let custom: HashMap<&PriceKey, f64> = custom.iter().map(|c| (&c.key, c.value)).collect();
    Ok(pricing::newest_map_generation(table.iter())
        .into_iter()
        .map(|entry| PriceTableRow {
            key: ipc_key(&entry.key),
            price: entry.calculated,
            custom_price: custom.get(&entry.key).copied(),
            trend: trend(entry, entry.calculated),
            ninja_url: entry
                .details_page
                .as_deref()
                .map(|page| pricing::ninja::details_url(league, page)),
        })
        .collect())
}

/// The "Price last 7 days" of `entry`, if poe.ninja has one (D3), with each
/// day's price in chaos (F11): `price` on the newest day with data, the
/// other days moved from it by their change against the first day.
pub fn trend(entry: &PriceEntry, price: f64) -> Option<PriceTrend> {
    let sparkline = entry.sparkline.as_ref().filter(|s| !s.data.is_empty())?;
    let newest = sparkline.data.iter().rev().find_map(|p| *p).unwrap_or(0.0);
    let factor = 1.0 + newest / 100.0;
    let first_day = if factor > 0.01 { price / factor } else { price };
    Some(PriceTrend {
        points: sparkline
            .data
            .iter()
            .map(|p| {
                p.map(|percent| TrendPoint {
                    percent,
                    chaos: (first_day * (1.0 + percent / 100.0)).max(0.0),
                })
            })
            .collect(),
        change: sparkline.total_change,
    })
}

/// `set_custom_price(price_league, key, value)`: stores `value` as the
/// custom price of the entry `key` in `league`, replacing any (F6); then
/// pushes `prices`, whose ex/div rates may change (F9).
pub async fn set_custom_price(
    core: &AppCore,
    league: &str,
    key: command::PriceKey,
    value: f64,
) -> Result<(), IpcError> {
    if !(value.is_finite() && value >= 0.0) {
        return Err(IpcError::Validation {
            field: Field::CustomPrice,
            key: MessageKey::ErrorCustomPriceInvalid,
        });
    }
    // The unique index `custom_prices_entry` makes this replace the entry's
    // custom price.
    sqlx::query(
        "INSERT OR REPLACE INTO custom_prices (price_league_id, name, icon, frame_type, \
         variant, links, quality, level, ilvl, tier, corrupted, elder, shaper, value) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
    )
    .bind(league)
    .bind(key.name)
    .bind(key.icon)
    .bind(key.frame_type)
    .bind(key.variant)
    .bind(key.links)
    .bind(key.quality)
    .bind(key.level)
    .bind(key.ilvl)
    .bind(key.tier)
    .bind(key.corrupted)
    .bind(key.elder)
    .bind(key.shaper)
    .bind(value)
    .execute(&core.pool)
    .await
    .map_err(internal)?;
    push(core).await;
    Ok(())
}

/// `remove_custom_price(price_league, key)`: removes the custom price of the
/// entry `key` in `league`, if any (F6); then pushes `prices` (F9).
pub async fn remove_custom_price(
    core: &AppCore,
    league: &str,
    key: command::PriceKey,
) -> Result<(), IpcError> {
    // `IS`: an absent field matches only another absent field.
    sqlx::query(
        "DELETE FROM custom_prices WHERE price_league_id = ?1 AND name = ?2 AND icon = ?3 \
         AND frame_type IS ?4 AND variant IS ?5 AND links IS ?6 AND quality IS ?7 \
         AND level IS ?8 AND ilvl IS ?9 AND tier IS ?10 AND corrupted IS ?11 \
         AND elder IS ?12 AND shaper IS ?13",
    )
    .bind(league)
    .bind(key.name)
    .bind(key.icon)
    .bind(key.frame_type)
    .bind(key.variant)
    .bind(key.links)
    .bind(key.quality)
    .bind(key.level)
    .bind(key.ilvl)
    .bind(key.tier)
    .bind(key.corrupted)
    .bind(key.elder)
    .bind(key.shaper)
    .execute(&core.pool)
    .await
    .map_err(internal)?;
    push(core).await;
    Ok(())
}

fn ipc_key(key: &PriceKey) -> command::PriceKey {
    command::PriceKey {
        name: key.name.clone(),
        icon: key.icon.clone(),
        frame_type: key.frame_type,
        variant: key.variant.clone(),
        links: key.links,
        quality: key.quality,
        level: key.level,
        ilvl: key.ilvl,
        tier: key.tier,
        corrupted: key.corrupted,
        elder: key.elder,
        shaper: key.shaper,
    }
}

#[cfg(test)]
mod tests {
    use domain::pricing::Sparkline;

    use super::*;

    fn entry(data: Vec<Option<f64>>, total_change: f64) -> PriceEntry {
        PriceEntry {
            sparkline: Some(Sparkline { data, total_change }),
            ..PriceEntry::default()
        }
    }

    /// Each day's chaos price of `entry`'s trend at today's `price`.
    fn chaos(entry: &PriceEntry, price: f64) -> Vec<Option<f64>> {
        let trend = trend(entry, price).unwrap();
        trend.points.iter().map(|p| p.map(|p| p.chaos)).collect()
    }

    #[test]
    fn f11_a_trend_prices_each_day_from_todays_price_and_its_change() {
        // +50 % since the first day, 150 chaos today: 100 chaos then.
        let rising = entry(vec![Some(0.0), None, Some(25.0), Some(50.0)], 50.0);
        assert_eq!(
            chaos(&rising, 150.0),
            [Some(100.0), None, Some(125.0), Some(150.0)]
        );
        let rising = trend(&rising, 150.0).unwrap();
        assert_eq!(rising.points[2].map(|p| p.percent), Some(25.0));
        assert_eq!(rising.change, 50.0);

        // Today has no data: the newest day with data holds today's price.
        let falling = entry(vec![Some(0.0), Some(-50.0), None], -50.0);
        assert_eq!(chaos(&falling, 10.0), [Some(20.0), Some(10.0), None]);

        assert_eq!(trend(&entry(Vec::new(), 0.0), 10.0), None);
        assert_eq!(trend(&PriceEntry::default(), 10.0), None);
    }
}
