//! The TMDB client against a fake TMDB: auth, pacing, retries, errors.
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// in-test allowance doesn't reach helper functions outside `#[test]`.
#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use axum::http::StatusCode;
use denkeeper_db::Secret;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_metadata::tmdb::{TmdbClient, TmdbError};
use serde_json::json;

const V3_KEY: &str = "0123456789abcdef0123456789abcdef";
const V4_TOKEN: &str = "eyJhbGciOiJIUzI1NiJ9.test.token";

fn client(fake: &FakeTmdb, key: &str, spacing: Duration) -> TmdbClient {
    TmdbClient::with_base_url(Secret::new(key.to_owned()), fake.base_url.clone(), spacing).unwrap()
}

#[tokio::test]
async fn v3_keys_go_in_the_query_and_v4_tokens_in_the_header() {
    let fake = FakeTmdb::start().await;
    fake.serve("/tv/1", json!({"id": 1, "name": "One"}));

    client(&fake, V3_KEY, Duration::ZERO)
        .tv_details(1)
        .await
        .unwrap();
    client(&fake, V4_TOKEN, Duration::ZERO)
        .tv_details(1)
        .await
        .unwrap();

    let seen = fake.seen();
    assert!(
        seen[0].query.contains(&format!("api_key={V3_KEY}")),
        "{:?}",
        seen[0]
    );
    assert_eq!(seen[0].authorization, None);
    assert_eq!(
        seen[1].authorization.as_deref(),
        Some(format!("Bearer {V4_TOKEN}").as_str())
    );
    assert!(!seen[1].query.contains("api_key"), "{:?}", seen[1]);
    assert!(
        seen[0]
            .query
            .contains("append_to_response=external_ids%2Cepisode_groups"),
        "details ask for external ids and groups in one request: {:?}",
        seen[0]
    );
}

#[tokio::test]
async fn requests_are_paced() {
    let fake = FakeTmdb::start().await;
    fake.serve("/tv/1", json!({"id": 1}));
    let client = client(&fake, V3_KEY, Duration::from_millis(40));
    let started = Instant::now();
    for _ in 0..5 {
        client.tv_details(1).await.unwrap();
    }
    let took = started.elapsed();
    assert!(
        took >= Duration::from_millis(160),
        "5 requests 40 ms apart took {took:?}"
    );
}

#[tokio::test]
async fn rate_limits_and_server_errors_are_retried() {
    let fake = FakeTmdb::start().await;
    fake.serve("/tv/1", json!({"id": 1, "name": "One"}));
    fake.fail_next(&[StatusCode::TOO_MANY_REQUESTS, StatusCode::BAD_GATEWAY]);
    let details = client(&fake, V3_KEY, Duration::ZERO)
        .tv_details(1)
        .await
        .unwrap();
    assert_eq!(details.name.as_deref(), Some("One"));
    assert_eq!(fake.seen().len(), 3, "two failures, then success");
}

#[tokio::test]
async fn retries_are_bounded() {
    let fake = FakeTmdb::start().await;
    fake.serve("/tv/1", json!({"id": 1}));
    fake.fail_next(&[StatusCode::TOO_MANY_REQUESTS; 10]);
    let error = client(&fake, V3_KEY, Duration::ZERO)
        .tv_details(1)
        .await
        .unwrap_err();
    assert!(
        matches!(error, TmdbError::Status { status: 429, .. }),
        "{error}"
    );
    assert_eq!(fake.seen().len(), 4, "one attempt plus three retries");
}

#[tokio::test]
async fn auth_failures_and_missing_things_are_distinct_and_never_show_the_key() {
    let fake = FakeTmdb::start().await;
    fake.fail_next(&[StatusCode::UNAUTHORIZED]);
    let client = client(&fake, V3_KEY, Duration::ZERO);
    let unauthorized = client.tv_details(1).await.unwrap_err();
    assert!(
        matches!(unauthorized, TmdbError::Unauthorized),
        "{unauthorized}"
    );
    let missing = client.season(1, 9).await.unwrap_err();
    assert!(matches!(missing, TmdbError::NotFound(_)), "{missing}");
    for error in [unauthorized.to_string(), missing.to_string()] {
        assert!(!error.contains(V3_KEY), "the key leaked into: {error}");
    }
}

#[tokio::test]
async fn connection_errors_never_show_the_key() {
    // Nothing listens on port 1: every attempt fails at connect.
    let client = TmdbClient::with_base_url(
        Secret::new(V3_KEY.to_owned()),
        "http://127.0.0.1:1".to_owned(),
        Duration::ZERO,
    )
    .unwrap();
    let error = client.tv_details(1).await.unwrap_err();
    assert!(matches!(error, TmdbError::Request { .. }), "{error}");
    let shown = format!("{error} / {error:?}");
    assert!(!shown.contains(V3_KEY), "the key leaked into: {shown}");
}

#[tokio::test]
async fn search_sends_the_query() {
    let fake = FakeTmdb::start().await;
    fake.serve(
        "/search/tv",
        json!({"page": 1, "total_pages": 1, "results": [{"id": 7, "name": "Found"}]}),
    );
    let results = client(&fake, V3_KEY, Duration::ZERO)
        .search_tv("possible agents", 1)
        .await
        .unwrap();
    assert_eq!(results.results[0].id, 7);
    assert!(
        fake.seen()[0].query.contains("query=possible+agents"),
        "{:?}",
        fake.seen()[0]
    );
}

#[tokio::test]
async fn find_asks_by_external_source_and_keeps_the_id_one_segment() {
    let fake = FakeTmdb::start().await;
    fake.serve(
        "/find/tt0001",
        json!({"movie_results": [], "tv_results": [{"id": 900001, "name": "Found"}]}),
    );
    let client = client(&fake, V3_KEY, Duration::ZERO);
    let found = client.find("tt0001", "imdb_id").await.unwrap();
    assert_eq!(found.tv_results[0].id, 900001);
    assert!(
        fake.seen()[0].query.contains("external_source=imdb_id"),
        "find names its external source: {}",
        fake.seen()[0].query
    );

    // Anything but letters and digits is dropped, so no other path is reachable.
    let err = client.find("../tv/1", "tvdb_id").await.unwrap_err();
    assert!(matches!(err, TmdbError::NotFound(_)), "{err:?}");
    assert_eq!(fake.seen()[1].path, "/find/tv1");
}
