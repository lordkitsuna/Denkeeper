//! Query budgets on the synthetic library (PLAN.md step 10, D34).
//!
//! Opt-in and not part of CI's default run: it reads a database seeded by
//! `tools/db-perf/run.sh`, named by `PERF_DATABASE_URL`, and never writes
//! to it. Run:
//!
//! ```text
//! PERF_DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-bench \
//!     --test db_bench --release -- --nocapture
//! ```
//!
//! Each case runs through the real API router (or the `denkeeper-db` call the
//! server makes), once to warm up and then `RUNS` times; the median counts.
//! The test prints every case and fails if any median is over its budget.
#![cfg(feature = "db-bench")]

use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{self, Body};
use axum::http::{Request, StatusCode};
use denkeeper_db::Secret;
use denkeeper_db::commands::Registry;
use denkeeper_server::api::ApiState;
use denkeeper_server::app_state::AppState;
use denkeeper_server::config::Config;
use denkeeper_server::ping::FixedHealth;
use denkeeper_server::ui::ui_state::UiState;
use sqlx::PgPool;
use sqlx::postgres::PgConnectOptions;
use tower::ServiceExt;

const KEY: &str = "0123456789abcdef0123456789abcdef";
const RUNS: usize = 7;

/// Page reads (one request) and the download poll's reads, in milliseconds.
const PAGE_BUDGET: u64 = 50;
const POLL_BUDGET: u64 = 20;
/// The whole library in one response (`GET /api/v5/series`, 11 MB of JSON
/// for 3,000 series): building and serializing it is most of the time.
const LIBRARY_BUDGET: u64 = 200;
/// A page of history older than the archive cutoff: unpacks the year it
/// falls in (migration 24; the owner accepted slower reads there).
const ARCHIVE_BUDGET: u64 = 500;

fn app(pool: PgPool) -> Router {
    let config = Config::from_sources(None, |_| None).expect("default config");
    denkeeper_server::app::router(
        &config.server,
        AppState {
            health: Arc::new(FixedHealth::Healthy),
            ui: UiState::new(pool.clone()),
            api: ApiState {
                api_key: Arc::new(Secret::new(KEY.to_owned())),
                limited_key: Default::default(),
                pool,
                registry: Arc::new(Registry::new()),
                url_base: "".into(),
                tmdb: None,
                musicbrainz: None,
                releases: Arc::default(),
                log_files: None,
                lifecycle: Default::default(),
            },
        },
    )
}

async fn get(app: &Router, uri: &str) -> usize {
    let request = Request::builder()
        .uri(uri)
        .header("X-Api-Key", KEY)
        .body(Body::empty())
        .expect("request");
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = body::to_bytes(response.into_body(), 1 << 30)
        .await
        .expect("body");
    assert_eq!(
        status,
        StatusCode::OK,
        "{uri}: {}",
        String::from_utf8_lossy(&bytes)
    );
    bytes.len()
}

/// Times `run` and returns the median.
async fn median<F, Fut>(mut run: F) -> Duration
where
    F: FnMut() -> Fut,
    Fut: Future<Output = ()>,
{
    run().await;
    let mut times = Vec::with_capacity(RUNS);
    for _ in 0..RUNS {
        let started = Instant::now();
        run().await;
        times.push(started.elapsed());
    }
    times.sort();
    times[RUNS / 2]
}

struct Outcome {
    name: String,
    median: Duration,
    budget: u64,
}

#[tokio::test(flavor = "multi_thread")]
async fn hot_paths_stay_within_budget() {
    let url = std::env::var("PERF_DATABASE_URL")
        .expect("PERF_DATABASE_URL names a database seeded by tools/db-perf/run.sh");
    // The server's connection settings, so plans match production.
    let options = PgConnectOptions::from_str(&url)
        .expect("PERF_DATABASE_URL")
        .options(denkeeper_db::SESSION_SETTINGS);
    let pool = PgPool::connect_with(options).await.expect("connect");
    let app = app(pool.clone());

    // A mid-sized series and the busiest one, so per-series reads see both.
    let series: Vec<(i32,)> = sqlx::query_as(
        "(SELECT series_id FROM episodes GROUP BY series_id ORDER BY count(*) DESC LIMIT 1)
         UNION ALL SELECT 1500",
    )
    .fetch_all(&pool)
    .await
    .expect("series ids");
    let big = series[0].0;
    let episode: (i32,) = sqlx::query_as("SELECT min(id) FROM episodes WHERE series_id = $1")
        .bind(big)
        .fetch_one(&pool)
        .await
        .expect("episode id");
    let today = chrono::Utc::now().date_naive();
    let week = today + chrono::Days::new(7);

    // Past the recent rows: unpacks the archive, if the library has one.
    let archived_pages = [
        "/api/v5/history?page=10000&pageSize=20",
        "/api/v5/history?page=1&pageSize=20&sortDirection=ascending",
    ];
    let pages = [
        "/api/v5/series".to_owned(),
        format!("/api/v5/series/{big}"),
        format!("/api/v5/episode?seriesId={big}"),
        format!("/api/v5/episode?seriesId={big}&seasonNumber=1"),
        format!("/api/v5/episode/{}", episode.0),
        "/api/v5/wanted/missing?page=1&pageSize=20".to_owned(),
        "/api/v5/wanted/missing?page=1&pageSize=20&monitored=false".to_owned(),
        "/api/v5/wanted/cutoff?page=1&pageSize=20".to_owned(),
        format!("/api/v5/calendar?start={today}&end={week}"),
        "/api/v5/history?page=1&pageSize=20".to_owned(),
        "/api/v5/history?page=2000&pageSize=20".to_owned(),
        "/api/v5/history?page=1&pageSize=20&eventType=4".to_owned(),
        archived_pages[0].to_owned(),
        archived_pages[1].to_owned(),
        format!("/api/v5/history/series?seriesId={big}"),
        "/api/v5/blocklist?page=1&pageSize=20".to_owned(),
        "/api/v5/blocklist?page=1&pageSize=20&sortKey=series.sortTitle".to_owned(),
        "/api/v5/queue?page=1&pageSize=20".to_owned(),
        "/api/v5/queue/status".to_owned(),
        "/api/v5/command".to_owned(),
        "/api/v5/system/task".to_owned(),
    ];

    let mut outcomes = Vec::new();
    for uri in &pages {
        let size = get(&app, uri).await;
        let time = median(|| async {
            get(&app, uri).await;
        })
        .await;
        outcomes.push(Outcome {
            name: format!("GET {uri} ({size} bytes)"),
            median: time,
            budget: if uri == "/api/v5/series" {
                LIBRARY_BUDGET
            } else if archived_pages.contains(&uri.as_str()) {
                ARCHIVE_BUDGET
            } else {
                PAGE_BUDGET
            },
        });
    }

    // What the download poll and RSS sync read on every run.
    let time = median(|| async {
        denkeeper_db::library::series_identities(&pool)
            .await
            .expect("series identities");
    })
    .await;
    outcomes.push(Outcome {
        name: "series_identities (RSS sync, poll matching)".into(),
        median: time,
        budget: POLL_BUDGET,
    });
    let time = median(|| async {
        denkeeper_db::library::series_library(&pool, big)
            .await
            .expect("series library");
    })
    .await;
    outcomes.push(Outcome {
        name: format!("series_library({big}) (episode matching)"),
        median: time,
        budget: POLL_BUDGET,
    });
    let time = median(|| async {
        denkeeper_db::downloads::tracked_downloads_of_client(&pool, 1)
            .await
            .expect("tracked downloads");
    })
    .await;
    outcomes.push(Outcome {
        name: "tracked_downloads_of_client (poll)".into(),
        median: time,
        budget: POLL_BUDGET,
    });

    println!("\n{:>9}  {:>6}  case", "median", "budget");
    let mut over = Vec::new();
    for outcome in &outcomes {
        let millis = outcome.median.as_secs_f64() * 1000.0;
        let mark = if outcome.median > Duration::from_millis(outcome.budget) {
            over.push(outcome.name.clone());
            " OVER"
        } else {
            ""
        };
        println!(
            "{millis:>7.1}ms  {:>4}ms  {}{mark}",
            outcome.budget, outcome.name
        );
    }
    assert!(over.is_empty(), "over budget: {over:#?}");
}
