//! The command handlers. Names and arguments match `ipc::command`; every
//! handler delegates to `exilence_core` and returns `Result<_, IpcError>`.

use std::sync::Arc;

use exilence_core::AppCore;
use ipc::command::{
    GroupForm, IssueTemplate, LogLevel, NewProfile, PriceKey, PriceTableRow, ProfileOptions,
    SettingsPatch, SnapshotEntry,
};
use ipc::slices::{Notifications, Platform, Profile, Settings};
use ipc::{Event, IpcError, SliceName};
use tauri::{AppHandle, Manager, Runtime, State};

use crate::{
    auth, auto_snapshot, charts, csv_export, diagnostics, github, group, internal, legacy_import,
    links, net_worth, prices, profiles, reset, settings, shell, snapshot, snapshot_removal,
    updater,
};

/// `get_state(slices)`.
#[tauri::command]
pub fn get_state(core: State<'_, Arc<AppCore>>, slices: Vec<SliceName>) -> Result<Vec<Event>, IpcError> {
    Ok(core.store.get(&slices))
}

/// `log(level, message)`: a UI panic or unexpected command failure (F20).
#[tauri::command]
pub fn log(level: LogLevel, message: String) -> Result<(), IpcError> {
    let level = match level {
        LogLevel::Error => log::Level::Error,
        LogLevel::Warn => log::Level::Warn,
        LogLevel::Info => log::Level::Info,
        LogLevel::Debug => log::Level::Debug,
    };
    log::log!(target: "ui", level, "{message}");
    Ok(())
}

/// `mark_notifications_read`: the user opened the notification list (F18).
#[tauri::command]
pub fn mark_notifications_read(core: State<'_, Arc<AppCore>>) -> Result<(), IpcError> {
    core.store.update::<Notifications>(|n| n.unread = 0);
    Ok(())
}

/// `update_settings(patch)`: stores the settings `patch` sets, then pushes
/// the `settings` slice. Debug mode applies at once (F20); a new chart time
/// span pushes the `charts` slice (F10).
#[tauri::command]
pub async fn update_settings<R: Runtime>(
    app: AppHandle<R>,
    core: State<'_, Arc<AppCore>>,
    patch: SettingsPatch,
) -> Result<(), IpcError> {
    let entries = settings::save(&core.pool, &patch).await?;
    let old = core.store.read(Settings::clone);
    let mut merged = Ok(());
    core.store
        .update::<Settings>(|s| merged = settings::merge(s, entries));
    merged.map_err(internal)?;
    auto_snapshot::settings_changed(&core, &old);
    if patch.ui_scale.is_some() {
        shell::apply_ui_scale(&app);
    }
    if let Some(on) = patch.debug_mode {
        diagnostics::set_debug_mode(&core, on);
    }
    if patch.chart_time_span.is_some() {
        charts::push(&core).await;
    }
    Ok(())
}

/// `open_link(target)`: opens `target` in the system browser if its host is
/// allowlisted (F15).
#[tauri::command]
pub fn open_link(target: String) -> Result<(), IpcError> {
    links::open(&target).map_err(internal)
}

/// `open_issue_template(template)`: the client repository's new-issue page
/// with `template`, in the system browser (F19, D11).
#[tauri::command]
pub fn open_issue_template(
    core: State<'_, Arc<AppCore>>,
    template: IssueTemplate,
) -> Result<(), IpcError> {
    let target = github::issue_template_url(github::REPOSITORY, template);
    let url = links::allowed(&target)
        .ok_or_else(|| internal(format!("link not allowlisted: {target}")))?;
    core.desktop.open_url(url.as_str()).map_err(internal)
}

/// `get_changelog`: What's New's markdown from the client repository (F19,
/// D11).
#[tauri::command]
pub async fn get_changelog(core: State<'_, Arc<AppCore>>) -> Result<String, IpcError> {
    core.github.file(github::CHANGELOG).await.map_err(internal)
}

/// `get_credits`: the Credits' markdown from the client repository (F19,
/// D11).
#[tauri::command]
pub async fn get_credits(core: State<'_, Arc<AppCore>>) -> Result<String, IpcError> {
    core.github.file(github::CREDITS).await.map_err(internal)
}

/// `complete_tour`: remembers that the tour ended, then pushes the
/// `settings` slice. Whether What's New opens now: the first time only
/// (F19).
#[tauri::command]
pub async fn complete_tour(core: State<'_, Arc<AppCore>>) -> Result<bool, IpcError> {
    let open_whats_new = !core.store.read(|s: &Settings| s.whats_new_shown);
    let entries = settings::save_tour_completed(&core.pool)
        .await
        .map_err(internal)?;
    let mut merged = Ok(());
    core.store
        .update::<Settings>(|s| merged = settings::merge(s, entries));
    merged.map_err(internal)?;
    Ok(open_whats_new)
}

/// `start_login(platform)`: remembers the platform and opens GGG's consent
/// page for a fresh login attempt (F1).
#[tauri::command]
pub async fn start_login(
    core: State<'_, Arc<AppCore>>,
    platform: Platform,
) -> Result<(), IpcError> {
    auth::start_login(&core, platform).await
}

/// `copy_login_link`: puts the login attempt's authorization URL on the
/// clipboard (F1).
#[tauri::command]
pub fn copy_login_link(core: State<'_, Arc<AppCore>>) -> Result<(), IpcError> {
    auth::copy_login_link(&core);
    Ok(())
}

/// `sign_out`: forgets this Login and returns to login (F1, D19); `Busy`
/// while the operation slot is taken.
#[tauri::command]
pub async fn sign_out(core: State<'_, Arc<AppCore>>) -> Result<(), IpcError> {
    auth::sign_out(&core).await
}

/// `reset_data`: deletes all local data except logs, signs out and restarts
/// (F17). Returns only if that fails.
#[tauri::command]
pub async fn reset_data<R: Runtime>(
    app: AppHandle<R>,
    core: State<'_, Arc<AppCore>>,
) -> Result<(), IpcError> {
    let data_dir = app.path().app_data_dir().map_err(internal)?;
    reset::prepare(&core, &data_dir).await?;
    app.restart()
}

/// `install_update`: installs the downloaded update and restarts into it
/// (F16). Returns only if that fails. Async, so it runs off the main thread,
/// which the macOS installer may need while this waits. The exit counts as
/// clean: on Windows the installer ends the process at once (F20).
#[tauri::command]
pub async fn install_update<R: Runtime>(
    app: AppHandle<R>,
    core: State<'_, Arc<AppCore>>,
) -> Result<(), IpcError> {
    diagnostics::mark_clean_exit(&core.pool).await;
    let installed = updater::install(&app).await.map_err(internal);
    // Still running: the next crash must show.
    if let Err(error) = diagnostics::mark_running(&core.pool).await {
        log::warn!("cannot record the running session: {error}");
    }
    installed
}

/// `export_csv`: saves the CSV of the item table rows with these keys
/// where the user chooses (F11).
#[tauri::command(rename_all = "snake_case")]
pub async fn export_csv(
    core: State<'_, Arc<AppCore>>,
    row_keys: Vec<String>,
) -> Result<(), IpcError> {
    csv_export::export(&core, &row_keys).await
}

/// `export_diagnostics`: saves the Diagnostics bundle where the user
/// chooses (F20).
#[tauri::command]
pub async fn export_diagnostics(core: State<'_, Arc<AppCore>>) -> Result<(), IpcError> {
    diagnostics::export(&core).await
}

/// `open_log_folder`: opens the log directory (F20).
#[tauri::command]
pub fn open_log_folder(core: State<'_, Arc<AppCore>>) -> Result<(), IpcError> {
    diagnostics::open_log_folder(&core)
}

/// `open_overlay`: opens the Net worth overlay, or brings it to the front
/// (F14). Async: a window built in a synchronous command deadlocks on
/// Windows.
#[tauri::command]
pub async fn open_overlay<R: Runtime>(app: AppHandle<R>) -> Result<(), IpcError> {
    shell::open_overlay(&app).map_err(internal)
}

/// `close_overlay`: closes the Net worth overlay (F14).
#[tauri::command]
pub fn close_overlay<R: Runtime>(app: AppHandle<R>) -> Result<(), IpcError> {
    shell::close_overlay(&app);
    Ok(())
}

/// `take_snapshot`: starts a Snapshot of the active Profile (F3).
#[tauri::command]
pub async fn take_snapshot(core: State<'_, Arc<AppCore>>) -> Result<(), IpcError> {
    snapshot::start(&core).await
}

/// `cancel_snapshot`: stops the running Snapshot until it is saved (F3).
#[tauri::command]
pub fn cancel_snapshot(core: State<'_, Arc<AppCore>>) -> Result<(), IpcError> {
    snapshot::cancel(&core);
    Ok(())
}

/// `reset_income`: sets the active Profile's income to 0 and starts its
/// window now (F8).
#[tauri::command]
pub async fn reset_income(core: State<'_, Arc<AppCore>>) -> Result<(), IpcError> {
    net_worth::reset_income(&core).await;
    Ok(())
}

/// `list_snapshots`: the active Profile's Snapshots for removal (F12).
#[tauri::command]
pub async fn list_snapshots(core: State<'_, Arc<AppCore>>) -> Result<Vec<SnapshotEntry>, IpcError> {
    snapshot_removal::list(&core).await
}

/// `remove_snapshots(snapshot_ids)` (F12, D5).
#[tauri::command(rename_all = "snake_case")]
pub async fn remove_snapshots(
    core: State<'_, Arc<AppCore>>,
    snapshot_ids: Vec<String>,
) -> Result<(), IpcError> {
    snapshot_removal::remove(&core, snapshot_ids).await
}

/// `get_profile_options(league)`: the Profile dialog's leagues, and the
/// stash tabs and characters of `league` (F2).
#[tauri::command]
pub async fn get_profile_options(
    core: State<'_, Arc<AppCore>>,
    league: Option<String>,
) -> Result<ProfileOptions, IpcError> {
    profiles::options(&core, league).await
}

/// `create_profile(profile)` (F2).
#[tauri::command]
pub async fn create_profile(
    core: State<'_, Arc<AppCore>>,
    profile: NewProfile,
) -> Result<(), IpcError> {
    profiles::create(&core, profile).await
}

/// `update_profile(profile)` (F2).
#[tauri::command]
pub async fn update_profile(
    core: State<'_, Arc<AppCore>>,
    profile: Profile,
) -> Result<(), IpcError> {
    profiles::update(&core, profile).await
}

/// `set_active_profile(profile_id)` (F2). Arguments in snake case, as
/// `ipc::command` serializes them.
#[tauri::command(rename_all = "snake_case")]
pub async fn set_active_profile(
    core: State<'_, Arc<AppCore>>,
    profile_id: String,
) -> Result<(), IpcError> {
    profiles::set_active(&core, profile_id).await
}

/// `remove_profile(profile_id)` (F2).
#[tauri::command(rename_all = "snake_case")]
pub async fn remove_profile(
    core: State<'_, Arc<AppCore>>,
    profile_id: String,
) -> Result<(), IpcError> {
    profiles::remove(&core, profile_id).await
}

/// `get_price_table(price_league)` (F6).
#[tauri::command(rename_all = "snake_case")]
pub async fn get_price_table(
    core: State<'_, Arc<AppCore>>,
    price_league: String,
) -> Result<Vec<PriceTableRow>, IpcError> {
    prices::price_table(&core, &price_league).await
}

/// `set_custom_price(price_league, key, value)` (F6).
#[tauri::command(rename_all = "snake_case")]
pub async fn set_custom_price(
    core: State<'_, Arc<AppCore>>,
    price_league: String,
    key: PriceKey,
    value: f64,
) -> Result<(), IpcError> {
    prices::set_custom_price(&core, &price_league, key, value).await
}

/// `remove_custom_price(price_league, key)` (F6).
#[tauri::command(rename_all = "snake_case")]
pub async fn remove_custom_price(
    core: State<'_, Arc<AppCore>>,
    price_league: String,
    key: PriceKey,
) -> Result<(), IpcError> {
    prices::remove_custom_price(&core, &price_league, key).await
}

/// `scan_legacy_import`: Settings → Advanced → Import from Exilence CE
/// (F21).
#[tauri::command]
pub async fn scan_legacy_import(core: State<'_, Arc<AppCore>>) -> Result<(), IpcError> {
    legacy_import::scan_command(&core).await
}

/// `run_legacy_import(account_names)` (F21).
#[tauri::command(rename_all = "snake_case")]
pub async fn run_legacy_import(
    core: State<'_, Arc<AppCore>>,
    account_names: Vec<String>,
) -> Result<(), IpcError> {
    legacy_import::run(&core, account_names).await
}

/// `skip_legacy_import` (F21).
#[tauri::command]
pub async fn skip_legacy_import(core: State<'_, Arc<AppCore>>) -> Result<(), IpcError> {
    legacy_import::skip(&core).await
}

/// `check_group_name(name)` (F13).
#[tauri::command]
pub async fn check_group_name(
    core: State<'_, Arc<AppCore>>,
    name: String,
) -> Result<bool, IpcError> {
    group::check_name(&core, name).await
}

/// `create_group(group)` (F13).
#[tauri::command]
pub async fn create_group(
    core: State<'_, Arc<AppCore>>,
    group: GroupForm,
) -> Result<(), IpcError> {
    group::enter(&core, group::Entry::Create, group).await
}

/// `join_group(group)` (F13).
#[tauri::command]
pub async fn join_group(
    core: State<'_, Arc<AppCore>>,
    group: GroupForm,
) -> Result<(), IpcError> {
    group::enter(&core, group::Entry::Join, group).await
}

/// `leave_group` (F13).
#[tauri::command]
pub async fn leave_group(core: State<'_, Arc<AppCore>>) -> Result<(), IpcError> {
    group::leave(&core).await
}

/// `set_player_selected(account_id, selected)` (F13).
#[tauri::command(rename_all = "snake_case")]
pub async fn set_player_selected(
    core: State<'_, Arc<AppCore>>,
    account_id: String,
    selected: bool,
) -> Result<(), IpcError> {
    group::set_player_selected(&core, &account_id, selected).await;
    Ok(())
}
