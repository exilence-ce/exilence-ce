//! Fake servers with realistic data, to run the app signed in without a Path
//! of Exile account (`tools/screenshot.sh`). Not a test: ignored, it runs
//! only on request and serves until killed:
//!
//! ```text
//! EXILENCE_DEMO_DATA_DIR=<app data dir> EXILENCE_DEMO_URL_FILE=<file> \
//!   cargo test -p exilence-core --test core -- --ignored demo_servers --nocapture
//! ```
//!
//! GGG serves the pricing captures' `Standard` stash tabs and character,
//! poe.ninja their overviews (with 7-day trends), GitHub the repository's
//! changelog and credits. The demo seeds `EXILENCE_DEMO_DATA_DIR`, which must
//! not exist yet, as the app lays out its data directory: a stored Login,
//! two Profiles and Snapshots taken against the fakes, the tour done. Then it
//! writes the servers' URLs to `EXILENCE_DEMO_URL_FILE` as the app's
//! `EXILENCE_DEV_*_URL=<url>` lines.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::block_on;
use exilence_core::clock::Clock as _;
use exilence_core::github::{self, REPOSITORY};
use exilence_core::{diagnostics, onboarding, session_start};
use ipc::slices::{PriceAvailability, Prices, Session};
use wiremock::matchers::{any, path, path_regex, query_param};
use wiremock::{Mock, MockServer, Respond, ResponseTemplate};

use super::fake_backend::{FakeBackend, session, signed_in};
use super::fake_ggg::{FakeClock, START};
use super::prices::{CURRENCY, EXCHANGE, ITEM};
use super::snapshot::{Setup, ok};
use super::{Harness, mock_server, poll};

const LEAGUE: &str = "Standard";
const CHARACTER: &str = "Poisonous__Cock";
/// The captured stash tabs the main Profile selects.
const TABS: [&str; 2] = ["8b6791657c", "85c50d0351"];
const MAIN_PROFILE: &str = "01a1cd36-0000-7000-8000-00000000de01";
const UNIQUES_PROFILE: &str = "01a1cd36-0000-7000-8000-00000000de02";
const MINUTE: i64 = 60 * 1000;
const HOUR: i64 = 60 * MINUTE;
/// The share of each captured tab's items the seeded Snapshots hold, oldest
/// first: a net worth that mostly rises.
const SHARES: [f64; 12] = [
    0.6, 0.62, 0.6, 0.66, 0.7, 0.68, 0.76, 0.82, 0.8, 0.88, 0.94, 1.0,
];

/// How long before now Snapshot `i` of [`SHARES`] was taken: one every 10
/// hours, the newest 5 minutes ago. The income still shows 0: it counts
/// only the Snapshots of the app's own run.
fn taken_ago(i: usize) -> i64 {
    5 * MINUTE + (SHARES.len() - 1 - i) as i64 * 10 * HOUR
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/pricing")
}

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn json(path: &Path) -> serde_json::Value {
    serde_json::from_slice(&read(path)).unwrap()
}

/// The main Profile, as the pricing captures' `profile.json`, and one of
/// the Uniques tab alone.
fn profiles() -> Vec<wire::v1::Profile> {
    vec![
        wire::v1::Profile {
            id: MAIN_PROFILE.to_owned(),
            name: "Main".to_owned(),
            league_id: LEAGUE.to_owned(),
            price_league_id: LEAGUE.to_owned(),
            stash_tab_ids: TABS.map(str::to_owned).to_vec(),
            character_name: Some(CHARACTER.to_owned()),
            include_equipment: true,
            include_inventory: true,
        },
        wire::v1::Profile {
            id: UNIQUES_PROFILE.to_owned(),
            name: "Uniques".to_owned(),
            league_id: LEAGUE.to_owned(),
            price_league_id: LEAGUE.to_owned(),
            stash_tab_ids: vec![TABS[1].to_owned()],
            character_name: None,
            include_equipment: false,
            include_inventory: false,
        },
    ]
}

/// A captured stash tab holding the [`SHARES`] entry `step` of its items.
struct Growing {
    tab: serde_json::Value,
    step: Arc<AtomicUsize>,
}

impl Respond for Growing {
    fn respond(&self, _: &wiremock::Request) -> ResponseTemplate {
        let share = SHARES[self.step.load(Ordering::SeqCst)];
        let mut tab = self.tab.clone();
        let items = tab["stash"]["items"].as_array_mut().unwrap();
        items.truncate((items.len() as f64 * share).ceil() as usize);
        ok(tab)
    }
}

/// GGG: characters in three leagues, the captured `Standard` stash tab list,
/// the selected tabs at [`SHARES`] entry `step`, the captured character; no
/// tabs in the other leagues.
fn ggg(step: &Arc<AtomicUsize>) -> MockServer {
    let ggg = fixtures().join(LEAGUE).join("ggg");
    block_on(async {
        let server = mock_server().await;
        let characters = serde_json::json!({ "characters": [
            { "id": "c1", "name": CHARACTER, "class": "Pathfinder", "league": LEAGUE, "level": 83 },
            { "id": "c2", "name": "Hexblaster", "class": "Occultist", "league": "Settlers", "level": 94 },
            { "id": "c3", "name": "SlowAndSteady", "class": "Juggernaut", "league": "Hardcore Settlers", "level": 61 },
        ]});
        let answers = [
            ("/character".to_owned(), ok(characters)),
            (
                format!("/character/{CHARACTER}"),
                ok(json(&ggg.join(format!("character/{CHARACTER}.json")))),
            ),
            (
                format!("/stash/{LEAGUE}"),
                ok(json(&ggg.join("stash.json"))),
            ),
        ];
        for (url, answer) in answers {
            Mock::given(path(url))
                .respond_with(answer)
                .mount(&server)
                .await;
        }
        for tab in TABS {
            Mock::given(path(format!("/stash/{LEAGUE}/{tab}")))
                .respond_with(Growing {
                    tab: json(&ggg.join(format!("stash/{tab}.json"))),
                    step: Arc::clone(step),
                })
                .mount(&server)
                .await;
        }
        Mock::given(path_regex("^/stash/[^/]+$"))
            .respond_with(ok(serde_json::json!({ "stashes": [] })))
            .with_priority(9)
            .mount(&server)
            .await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(404))
            .with_priority(10)
            .mount(&server)
            .await;
        server
    })
}

/// poe.ninja: four price leagues, each with the captured overviews.
fn ninja() -> MockServer {
    let ninja = fixtures().join(LEAGUE).join("ninja");
    block_on(async {
        let server = mock_server().await;
        Mock::given(path("/poe1/api/economy/leagues"))
            .respond_with(ok(serde_json::json!([
                { "name": "Settlers" },
                { "name": "Hardcore Settlers" },
                { "name": LEAGUE },
                { "name": "Hardcore" },
            ])))
            .mount(&server)
            .await;
        for (dir, url) in [
            ("currency", CURRENCY),
            ("item", ITEM),
            ("exchange", EXCHANGE),
        ] {
            for file in std::fs::read_dir(ninja.join(dir)).unwrap() {
                let file = file.unwrap().path();
                let overview_type = file.file_stem().unwrap().to_str().unwrap().to_owned();
                Mock::given(path(url))
                    .and(query_param("type", overview_type))
                    .respond_with(
                        ResponseTemplate::new(200).set_body_raw(read(&file), "application/json"),
                    )
                    .mount(&server)
                    .await;
            }
        }
        Mock::given(any())
            .respond_with(ResponseTemplate::new(404))
            .with_priority(10)
            .mount(&server)
            .await;
        server
    })
}

/// GitHub serving the repository's changelog and credits.
fn github() -> MockServer {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    block_on(async {
        let server = mock_server().await;
        for file in [github::CHANGELOG, github::CREDITS] {
            Mock::given(path(format!("/{REPOSITORY}/{}/{file}", github::BRANCH)))
                .respond_with(
                    ResponseTemplate::new(200).set_body_raw(read(&root.join(file)), "text/plain"),
                )
                .mount(&server)
                .await;
        }
        server
    })
}

fn env_path(var: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("{var} is not set"))
}

#[test]
#[ignore = "serves until killed; for tools/screenshot.sh"]
fn demo_servers() {
    let data_dir = env_path("EXILENCE_DEMO_DATA_DIR");
    let url_file = env_path("EXILENCE_DEMO_URL_FILE");
    assert!(!data_dir.exists(), "{} exists already", data_dir.display());
    let parent = data_dir.parent().unwrap();
    std::fs::create_dir_all(parent).unwrap();

    let step = Arc::new(AtomicUsize::new(0));
    let ggg = ggg(&step);
    let ninja = ninja();
    let github = github();
    let backend = FakeBackend::start(signed_in());
    // The demo's session start and every launch of the app after it.
    backend.script_start_sessions((0..1000).map(|_| session(profiles(), MAIN_PROFILE)));

    let clock = FakeClock::new();
    let now = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    clock.advance(now - taken_ago(0) - START);
    let harness = Harness::with_login()
        .backend(&backend.url)
        .ggg(&ggg.uri())
        .ninja(&ninja.uri())
        .clock(Arc::clone(&clock))
        .profiles(&profiles(), MAIN_PROFILE)
        .build_in(tempfile::tempdir_in(parent).unwrap());
    block_on(onboarding::complete_tour(&harness.core())).unwrap();
    block_on(session_start::run(&harness.core()));
    let setup = Setup {
        harness,
        ggg,
        ninja,
    };
    poll(|| {
        let session = setup.read(Session::clone);
        let prices = setup.read(Prices::clone);
        (session.ready
            && session.league_has_tabs
            && prices.availability == PriceAvailability::Available)
            .then_some(())
    });
    for i in 0..SHARES.len() {
        clock.advance(now - taken_ago(i) - clock.now());
        step.store(i, Ordering::SeqCst);
        setup.take_and_wait();
    }

    let Setup {
        harness: Harness { core, dir, .. },
        ggg,
        ninja,
    } = setup;
    block_on(async {
        diagnostics::mark_clean_exit(&core.pool).await;
        core.pool.close().await;
    });
    drop(core);
    std::fs::rename(dir.keep(), &data_dir).unwrap();

    let urls = format!(
        "EXILENCE_DEV_BACKEND_URL={}\nEXILENCE_DEV_GGG_URL={}\n\
         EXILENCE_DEV_NINJA_URL={}\nEXILENCE_DEV_GITHUB_URL={}\n",
        backend.url,
        ggg.uri(),
        ninja.uri(),
        github.uri(),
    );
    // Written whole before the file appears.
    let partial = url_file.with_extension("partial");
    std::fs::write(&partial, &urls).unwrap();
    std::fs::rename(&partial, &url_file).unwrap();
    print!("seeded {}\n{urls}", data_dir.display());
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}
