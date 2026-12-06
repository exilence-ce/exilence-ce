//! The Settings page (F17): setting ranges and Reset data.

use std::fs;
use std::time::Duration;

use super::block_on;
use exilence_core::db;
use exilence_core::reset::{self, Locations};
use ipc::command::SettingsPatch;
use ipc::slices::{AccentColor, AppTheme, Currency, LoginState, Session, Settings};
use ipc::{Field, IpcError, MessageKey};

use super::fake_backend::{FakeBackend, signed_in};
use super::{Fakes, Harness, settings_slice};

fn patch(harness: &Harness, patch: SettingsPatch) -> Result<(), IpcError> {
    block_on(exilence_core::settings::update(&harness.core, patch))
}

fn out_of_range(field: Field) -> Result<(), IpcError> {
    Err(IpcError::Validation {
        field,
        key: MessageKey::ErrorSettingOutOfRange,
    })
}

/// The settings stored, but the crash marker (F20).
fn stored_keys(harness: &Harness) -> Vec<String> {
    block_on(
        sqlx::query_scalar("SELECT key FROM settings WHERE key != 'clean_exit' ORDER BY key")
            .fetch_all(&harness.pool()),
    )
    .unwrap()
}

#[test]
fn f17_settings_accept_their_bounds_and_refuse_values_outside() {
    let harness = Harness::new();
    let minutes = |m| SettingsPatch {
        auto_snapshot_minutes: Some(m),
        ..SettingsPatch::default()
    };
    let item = |t| SettingsPatch {
        price_threshold: Some(t),
        ..SettingsPatch::default()
    };
    let total = |t| SettingsPatch {
        total_price_threshold: Some(t),
        ..SettingsPatch::default()
    };
    let scale = |s| SettingsPatch {
        ui_scale: Some(s),
        ..SettingsPatch::default()
    };
    let glass = |o| SettingsPatch {
        glass_opacity: Some(o),
        ..SettingsPatch::default()
    };

    for refused in [minutes(4), minutes(1001)] {
        assert_eq!(
            patch(&harness, refused),
            out_of_range(Field::AutoSnapshotMinutes)
        );
    }
    for refused in [item(-0.01), item(100.01)] {
        assert_eq!(
            patch(&harness, refused),
            out_of_range(Field::PriceThreshold)
        );
    }
    for refused in [total(-0.01), total(5000.01)] {
        assert_eq!(
            patch(&harness, refused),
            out_of_range(Field::TotalPriceThreshold)
        );
    }
    for refused in [scale(40), scale(160), scale(55)] {
        assert_eq!(patch(&harness, refused), out_of_range(Field::UiScale));
    }
    for refused in [glass(9), glass(101)] {
        assert_eq!(patch(&harness, refused), out_of_range(Field::GlassOpacity));
    }
    // A refused patch stores nothing, not even its valid settings.
    let mixed = SettingsPatch {
        auto_snapshot: Some(true),
        ui_scale: Some(155),
        ..SettingsPatch::default()
    };
    assert_eq!(patch(&harness, mixed), out_of_range(Field::UiScale));
    assert_eq!(settings_slice(&harness), Settings::default());
    assert!(stored_keys(&harness).is_empty());

    for accepted in [minutes(5), minutes(1000), item(0.0), item(100.0)] {
        patch(&harness, accepted).unwrap();
    }
    for accepted in [total(0.0), total(5000.0), scale(50), scale(150)] {
        patch(&harness, accepted).unwrap();
    }
    for accepted in [glass(10), glass(100)] {
        patch(&harness, accepted).unwrap();
    }
    patch(
        &harness,
        SettingsPatch {
            auto_snapshot: Some(true),
            low_confidence_pricing: Some(true),
            exempt_lifeforce_and_markers: Some(true),
            ..SettingsPatch::default()
        },
    )
    .unwrap();
    let expected = Settings {
        auto_snapshot: true,
        auto_snapshot_minutes: 1000,
        low_confidence_pricing: true,
        price_threshold: 100.0,
        total_price_threshold: 5000.0,
        exempt_lifeforce_and_markers: true,
        ui_scale: 150,
        glass_opacity: 100,
        ..Settings::default()
    };
    assert_eq!(settings_slice(&harness), expected);
    let harness = harness.restart();
    assert_eq!(settings_slice(&harness), expected);
}

#[test]
fn f4_f5_f17_each_page_setting_takes_its_bounds_or_options_and_resets_to_its_default() {
    use exilence_core::settings::{Setting, SettingKind};

    // Turning debug mode on is process-wide.
    let _debug_mode = super::diagnostics::DebugMode::take();
    let harness = Harness::new();
    for setting in Setting::ALL {
        let spec = setting.spec();
        match &spec.kind {
            SettingKind::Switch { get, set } => {
                let flipped = !get(&settings_slice(&harness));
                patch(&harness, set(flipped)).unwrap();
                assert_eq!(get(&settings_slice(&harness)), flipped, "{setting:?}");
            }
            SettingKind::Number(number) => {
                let (start, end) = (*number.range.start(), *number.range.end());
                // A typed value outside the range is brought to its bound.
                for (typed, stored) in [(start - number.step, start), (end + number.step, end)] {
                    patch(&harness, number.patch(typed)).unwrap();
                    assert_eq!(
                        (number.get)(&settings_slice(&harness)),
                        stored,
                        "{setting:?}"
                    );
                }
            }
            SettingKind::Choice { options, get, set } => {
                for &(id, _) in options {
                    patch(&harness, set(id).unwrap()).unwrap();
                    assert_eq!(get(&settings_slice(&harness)), id, "{setting:?}");
                }
                assert!(set("no such option").is_none(), "{setting:?}");
            }
        }
        assert!(!spec.is_default(&settings_slice(&harness)), "{setting:?}");
        patch(&harness, spec.reset()).unwrap();
        assert!(spec.is_default(&settings_slice(&harness)), "{setting:?}");
    }
    assert_eq!(settings_slice(&harness), Settings::default());
}

#[test]
fn f9_the_chosen_currency_is_remembered() {
    let harness = Harness::new();
    assert_eq!(
        settings_slice(&harness).currency,
        Currency::Chaos,
        "default"
    );
    patch(
        &harness,
        SettingsPatch {
            currency: Some(Currency::Divine),
            ..SettingsPatch::default()
        },
    )
    .unwrap();
    assert_eq!(settings_slice(&harness).currency, Currency::Divine);
    let harness = harness.restart();
    assert_eq!(settings_slice(&harness).currency, Currency::Divine);
}

#[test]
fn d33_appearance_settings_have_defaults_and_are_remembered() {
    let harness = Harness::new();
    let settings = settings_slice(&harness);
    assert_eq!(
        (
            settings.theme,
            settings.accent_color,
            settings.glass_opacity,
            settings.smooth_scrolling
        ),
        (AppTheme::ExilenceDark, AccentColor::Pink, 40, true),
        "defaults"
    );
    patch(
        &harness,
        SettingsPatch {
            theme: Some(AppTheme::ModernDark),
            accent_color: Some(AccentColor::Emerald),
            glass_opacity: Some(65),
            smooth_scrolling: Some(false),
            ..SettingsPatch::default()
        },
    )
    .unwrap();
    let expected = Settings {
        theme: AppTheme::ModernDark,
        accent_color: AccentColor::Emerald,
        glass_opacity: 65,
        smooth_scrolling: false,
        ..Settings::default()
    };
    assert_eq!(settings_slice(&harness), expected);
    let harness = harness.restart();
    assert_eq!(settings_slice(&harness), expected);
}

#[test]
fn d33_ui_prefs_json_is_carried_over_once_without_overwriting_settings() {
    let dir = tempfile::tempdir().unwrap();
    block_on(async {
        let pool = db::open(dir.path()).await.unwrap();
        sqlx::query("INSERT INTO settings (key, value) VALUES ('smooth_scrolling', 'true')")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    });
    let prefs = dir.path().join("ui-prefs.json");
    fs::write(
        &prefs,
        r#"{"theme":"ModernDark","accent":"Blue","glass_opacity_pct":70,"smooth_scrolling":false}"#,
    )
    .unwrap();
    let harness = Harness::open(dir, Fakes::default());
    let expected = Settings {
        theme: AppTheme::ModernDark,
        accent_color: AccentColor::Blue,
        glass_opacity: 70,
        ..Settings::default()
    };
    assert_eq!(settings_slice(&harness), expected);
    assert!(!prefs.exists());

    // Carried over once: a later change stays.
    patch(
        &harness,
        SettingsPatch {
            accent_color: Some(AccentColor::Red),
            ..SettingsPatch::default()
        },
    )
    .unwrap();
    let harness = harness.restart();
    assert_eq!(settings_slice(&harness).accent_color, AccentColor::Red);
}

#[test]
fn d33_an_invalid_ui_prefs_json_carries_nothing_over() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("ui-prefs.json"), b"{bad json").unwrap();
    let harness = Harness::open(dir, Fakes::default());
    assert_eq!(settings_slice(&harness), Settings::default());
}

#[test]
fn f17_stored_out_of_range_settings_load_as_their_default() {
    let harness = Harness::new();
    block_on(
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES \
             ('ui_scale', '30'), ('auto_snapshot_minutes', '2000'), ('price_threshold', '7.5'), \
             ('glass_opacity', '101'), ('theme', '\"light\"')",
        )
        .execute(&harness.pool()),
    )
    .unwrap();
    let harness = harness.restart();
    assert_eq!(
        settings_slice(&harness),
        Settings {
            price_threshold: 7.5,
            ..Settings::default()
        }
    );
}

#[test]
fn d7_a_stored_hardware_acceleration_setting_is_ignored() {
    let harness = Harness::new();
    block_on(
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES \
             ('hardware_acceleration', 'false'), ('ui_scale', '120')",
        )
        .execute(&harness.pool()),
    )
    .unwrap();
    let harness = harness.restart();
    let settings = settings_slice(&harness);
    assert_eq!(
        settings,
        Settings {
            ui_scale: 120,
            ..Settings::default()
        }
    );
    let slice = serde_json::to_value(&settings).unwrap();
    assert!(slice.get("hardware_acceleration").is_none(), "{slice}");
}

#[test]
fn d35_a_stored_item_table_page_size_is_ignored() {
    let harness = Harness::new();
    block_on(
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES \
             ('item_table_page_size', '10'), ('items_open', 'false')",
        )
        .execute(&harness.pool()),
    )
    .unwrap();
    let harness = harness.restart();
    let settings = settings_slice(&harness);
    assert_eq!(
        settings,
        Settings {
            items_open: false,
            ..Settings::default()
        }
    );
    let slice = serde_json::to_value(&settings).unwrap();
    assert!(slice.get("item_table_page_size").is_none(), "{slice}");
}

#[test]
fn f17_reset_data_cancels_the_holder_signs_out_and_deletes_ng_data_but_logs() {
    let backend = FakeBackend::start(signed_in());
    let harness = Harness::with_login().backend(&backend.url).build();
    let dir = harness.dir.path().to_owned();
    let logs = dir.join("logs").join("exilence-ce-ng.log");
    std::fs::create_dir_all(logs.parent().unwrap()).unwrap();
    std::fs::write(&logs, b"line").unwrap();

    // A running Snapshot: holds the slot until asked to cancel.
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let core = harness.core();
    let snapshot = super::spawn(async move {
        let _held = core.slot.hold().await;
        let mut cancellation = core.slot.cancellation();
        held_tx.send(()).unwrap();
        cancellation.wait_for(|c| *c).await.unwrap();
    });
    held_rx.recv_timeout(Duration::from_secs(5)).unwrap();

    block_on(reset::prepare(&harness.core(), &dir)).unwrap();
    block_on(snapshot).unwrap();
    assert_eq!(backend.sign_outs().len(), 1, "SignOut, best effort");
    assert!(dir.join(reset::PENDING_FILE).exists());

    // The restart.
    let Harness { core, dir, .. } = harness;
    drop(core);
    let locations = Locations {
        roots: vec![dir.path().to_owned()],
        keep: vec![dir.path().join("logs")],
    };
    reset::finish_pending(dir.path(), &locations).unwrap();
    assert!(logs.exists());
    let harness = Harness::open(dir, Fakes::default());
    let session = harness.core().store.read(Session::clone);
    assert_eq!(session.login, LoginState::SignedOut);
    assert_eq!(settings_slice(&harness), Settings::default());
}

/// Reset data closes the database before the restart also while background
/// work is in the middle of a query: the query ends first, and once
/// `prepare` returns no file of the data directory is open, so the next
/// start can delete it (Windows refuses to delete an open file).
#[cfg(target_os = "linux")]
#[test]
fn f17_reset_data_leaves_no_data_file_open_while_queries_run() {
    const QUERIES: usize = 2;
    let backend = FakeBackend::start(signed_in());
    let harness = Harness::with_login().backend(&backend.url).build();
    let dir = harness.dir.path().to_owned();
    let pool = harness.pool();
    // Each holds a connection and, once the pool is closing, runs a query
    // that takes a while.
    let (acquired_tx, acquired_rx) = std::sync::mpsc::channel();
    let queries: Vec<_> = (0..QUERIES)
        .map(|_| {
            let pool = pool.clone();
            let acquired = acquired_tx.clone();
            super::spawn(async move {
                let mut connection = pool.acquire().await?;
                let closing = pool.close_event();
                acquired.send(()).unwrap();
                closing.await;
                sqlx::query_scalar::<_, i64>(
                    "WITH RECURSIVE n(i) AS \
                     (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 500000) \
                     SELECT count(*) FROM n",
                )
                .fetch_one(&mut *connection)
                .await
            })
        })
        .collect();
    for _ in 0..QUERIES {
        acquired_rx.recv_timeout(super::WAIT).unwrap();
    }

    block_on(reset::prepare(&harness.core(), &dir)).unwrap();

    let open: Vec<_> = std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|fd| std::fs::read_link(fd.ok()?.path()).ok())
        .filter(|file| file.starts_with(&dir))
        .collect();
    assert_eq!(open, Vec::<std::path::PathBuf>::new());
    for query in queries {
        assert_eq!(block_on(query).unwrap().unwrap(), 500_000);
    }
}
