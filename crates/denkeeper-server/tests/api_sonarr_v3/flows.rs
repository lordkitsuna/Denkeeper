//! What a client of Sonarr's v3 does, as Ombi does it: the profiles and
//! root folders, a lookup by TVDB id, adding the series, its episodes,
//! searches and the season pass; then the other areas' answers, each
//! checked against the v3 spec and for what v3 has that v5 hasn't.

use axum::Router;
use axum::http::StatusCode;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_test_support::app::TestApp;
use denkeeper_test_support::fixtures::{SHOW, tmdb_client};
use denkeeper_test_support::http::{Caller, Reply};
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{SPEC, served};

/// The show's TVDB id on the fake TMDB.
const TVDB: i64 = 70_001;

/// A two-episode show on the fake TMDB, found by its TVDB id.
fn serve_show(fake: &FakeTmdb) {
    fake.serve(
        &format!("/tv/{SHOW}"),
        json!({
            "id": SHOW, "name": "Possible Agents", "original_name": "Possible Agents",
            "status": "Ended", "first_air_date": "2002-06-07", "last_air_date": "2002-06-14",
            "episode_run_time": [22], "genres": [], "networks": [], "origin_country": ["US"],
            "original_language": "en", "seasons": [{"season_number": 1}],
            "external_ids": {"tvdb_id": TVDB, "imdb_id": "tt0000001"},
            "episode_groups": {"results": []}
        }),
    );
    fake.serve(
        &format!("/tv/{SHOW}/season/1"),
        json!({"season_number": 1, "episodes": [
            {"id": 1101, "season_number": 1, "episode_number": 1, "name": "One",
             "air_date": "2002-06-07", "runtime": 22, "episode_type": "standard"},
            {"id": 1102, "season_number": 1, "episode_number": 2, "name": "Two",
             "air_date": "2002-06-14", "runtime": 22, "episode_type": "standard"}]}),
    );
    fake.serve(
        &format!("/find/{TVDB}"),
        json!({"tv_results": [{"id": SHOW, "name": "Possible Agents", "first_air_date": "2002-06-07"}]}),
    );
}

async fn send(app: &Router, method: &str, path: &str, body: Option<Value>) -> Reply {
    Caller::DEFAULT.send(app, method, &served(path), body).await
}

/// `method path` answered with `status`, and the answer is the spec's.
async fn checked(
    app: &Router,
    method: &str,
    path: &str,
    route: &str,
    body: Option<Value>,
    status: StatusCode,
) -> Value {
    let spec: &Spec = &SPEC;
    let reply = send(app, method, path, body).await;
    assert_eq!(reply.status, status, "{method} {path}: {}", reply.body);
    spec.check(&method.to_lowercase(), route, reply.status, &reply.body);
    reply.body
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn ombi_adds_a_series_and_searches_it(pool: PgPool) {
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let tmdb = tmdb_client(&fake);
    let app = TestApp::new(pool.clone())
        .with_stub_commands(&[
            "EpisodeSearch",
            "SeasonSearch",
            "SeriesSearch",
            "RefreshSeries",
        ])
        .with_tmdb(Some(tmdb.clone()))
        .router();
    let ok = StatusCode::OK;

    let status = checked(
        &app,
        "GET",
        "/api/v3/system/status",
        "/api/v3/system/status",
        None,
        ok,
    )
    .await;
    assert_eq!(status["appName"], "Sonarr", "Ombi sees a Sonarr");
    assert_eq!(
        status["urlBase"], "/sonarr",
        "Ombi's test wants the base URL it was given"
    );
    let profiles = checked(
        &app,
        "GET",
        "/api/v3/qualityprofile",
        "/api/v3/qualityprofile",
        None,
        ok,
    )
    .await;
    assert!(
        !profiles.as_array().unwrap().is_empty(),
        "quality profiles: {profiles}"
    );
    let languages = checked(
        &app,
        "GET",
        "/api/v3/languageprofile",
        "/api/v3/languageprofile",
        None,
        ok,
    )
    .await;
    assert_eq!(languages[0]["id"], 1, "upstream's one deprecated profile");
    checked(&app, "GET", "/api/v3/tag", "/api/v3/tag", None, ok).await;

    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_string_lossy().into_owned();
    let added_root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": root})),
    )
    .await;
    assert_eq!(
        added_root.status,
        StatusCode::CREATED,
        "{}",
        added_root.body
    );
    assert!(
        added_root
            .location
            .as_deref()
            .is_some_and(|location| location.starts_with("/sonarr/api/v3/rootfolder/")),
        "the new root folder's address is v3's: {:?}",
        added_root.location
    );
    checked(
        &app,
        "GET",
        "/api/v3/rootfolder",
        "/api/v3/rootfolder",
        None,
        ok,
    )
    .await;

    let found = checked(
        &app,
        "GET",
        &format!("/api/v3/series/lookup?term=tvdb:{TVDB}"),
        "/api/v3/series/lookup",
        None,
        ok,
    )
    .await;
    assert_eq!(found[0]["languageProfileId"], 1, "{found}");

    let request = json!({
        "tvdbId": TVDB, "title": "Possible Agents", "qualityProfileId": profiles[0]["id"],
        "languageProfileId": 1, "rootFolderPath": root, "monitored": true, "seasonFolder": true,
        "seriesType": "standard", "seasons": [], "tags": [],
        "addOptions": {"monitor": "all", "searchForMissingEpisodes": false}
    });
    let added = checked(
        &app,
        "POST",
        "/api/v3/series",
        "/api/v3/series",
        Some(request),
        StatusCode::CREATED,
    )
    .await;
    assert_eq!(added["languageProfileId"], 1, "{added}");
    let id = added["id"].as_i64().unwrap();
    let listed = checked(&app, "GET", "/api/v3/series", "/api/v3/series", None, ok).await;
    assert_eq!(listed[0]["id"], id, "{listed}");
    checked(
        &app,
        "GET",
        &format!("/api/v3/series/{id}"),
        "/api/v3/series/{id}",
        None,
        ok,
    )
    .await;

    // The add queued the refresh, as v5's does; it runs here.
    let queued = checked(&app, "GET", "/api/v3/command", "/api/v3/command", None, ok).await;
    assert_eq!(queued[0]["name"], "RefreshSeries", "{queued}");
    let series_id = i32::try_from(id).unwrap();
    denkeeper_metadata::refresh_series(&pool, &tmdb, series_id)
        .await
        .unwrap();
    denkeeper_test_support::fixtures::apply_add_choices(&pool, series_id).await;

    let episodes = checked(
        &app,
        "GET",
        &format!("/api/v3/episode?seriesId={id}"),
        "/api/v3/episode",
        None,
        ok,
    )
    .await;
    assert_eq!(episodes.as_array().unwrap().len(), 2, "{episodes}");
    let mut episode = episodes[0].clone();
    let episode_id = episode["id"].as_i64().unwrap();
    episode["monitored"] = json!(false);
    let changed = checked(
        &app,
        "PUT",
        &format!("/api/v3/episode/{episode_id}"),
        "/api/v3/episode/{id}",
        Some(episode),
        StatusCode::ACCEPTED,
    )
    .await;
    assert_eq!(changed["monitored"], false, "{changed}");

    // Ombi's update: its model has no `monitorNewItems`, and v3 never
    // changes the season type (upstream's `UpdateSeries`); a stored
    // choice survives both (D233).
    let mut series = checked(
        &app,
        "GET",
        &format!("/api/v3/series/{id}"),
        "/api/v3/series/{id}",
        None,
        ok,
    )
    .await;
    let v5 = Caller::DEFAULT
        .send(&app, "GET", &format!("/api/v5/series/{id}"), None)
        .await
        .body;
    let mut choice = v5.clone();
    choice["monitorNewItems"] = json!("none");
    let chosen = Caller::DEFAULT
        .send(&app, "PUT", &format!("/api/v5/series/{id}"), Some(choice))
        .await;
    assert_eq!(chosen.status, StatusCode::ACCEPTED, "{}", chosen.body);
    let object = series.as_object_mut().unwrap();
    object.remove("monitorNewItems");
    object.insert("seasonType".to_owned(), json!("dvd"));
    let updated = send(&app, "PUT", "/api/v3/series/", Some(series)).await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    let after = Caller::DEFAULT
        .send(&app, "GET", &format!("/api/v5/series/{id}"), None)
        .await
        .body;
    assert_eq!(
        (
            after["monitorNewItems"].as_str(),
            after["seasonType"].as_str()
        ),
        (Some("none"), v5["seasonType"].as_str()),
        "Ombi's update keeps both"
    );

    let search = send(
        &app,
        "POST",
        "/api/v3/command",
        Some(json!({"name": "EpisodeSearch", "episodeIds": [episode_id]})),
    )
    .await;
    assert_eq!(search.status, StatusCode::CREATED, "{}", search.body);
    assert!(
        search
            .location
            .as_deref()
            .is_some_and(|location| location.starts_with("/sonarr/api/v3/command/")),
        "{:?}",
        search.location
    );
    SPEC.check("post", "/api/v3/command", search.status, &search.body);

    let pass = send(
        &app,
        "POST",
        "/api/v3/seasonpass",
        Some(json!({"series": [{"id": id, "monitored": true,
                                "seasons": [{"seasonNumber": 1, "monitored": true}]}],
                    "monitoringOptions": {"monitor": "all"}})),
    )
    .await;
    assert!(pass.status.is_success(), "{}: {}", pass.status, pass.body);
}

/// Ombi's spellings, which upstream's ASP.NET routing takes: capitals,
/// a trailing slash, and an update with its id in the body only.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn ombi_spellings_reach_the_routes(pool: PgPool) {
    let app = TestApp::new(pool)
        .with_stub_commands(&["EpisodeSearch"])
        .router();
    let tags = send(&app, "GET", "/api/v3/Tag/", None).await;
    assert_eq!(tags.status, StatusCode::OK, "{}", tags.body);
    let made = send(&app, "POST", "/api/v3/tag", Some(json!({"label": "ombi"}))).await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let id = made.body["id"].as_i64().unwrap();
    let renamed = send(
        &app,
        "PUT",
        "/api/v3/tag/",
        Some(json!({"id": id, "label": "requests"})),
    )
    .await;
    assert_eq!(renamed.status, StatusCode::ACCEPTED, "{}", renamed.body);
    let tag = send(&app, "GET", &format!("/api/v3/tag/{id}"), None).await;
    assert_eq!(tag.body["label"], "requests", "the body's id was updated");
    let command = send(
        &app,
        "POST",
        "/api/v3/Command/",
        Some(json!({"name": "EpisodeSearch", "episodeIds": [1]})),
    )
    .await;
    assert_eq!(command.status, StatusCode::CREATED, "{}", command.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_other_areas_answer_as_v3(pool: PgPool) {
    let app = TestApp::new(pool).router();
    let ok = StatusCode::OK;
    for (path, route) in [
        ("/api/v3/queue", "/api/v3/queue"),
        ("/api/v3/queue/status", "/api/v3/queue/status"),
        ("/api/v3/calendar", "/api/v3/calendar"),
        ("/api/v3/wanted/missing", "/api/v3/wanted/missing"),
        ("/api/v3/wanted/cutoff", "/api/v3/wanted/cutoff"),
        ("/api/v3/history", "/api/v3/history"),
        ("/api/v3/blocklist", "/api/v3/blocklist"),
        ("/api/v3/health", "/api/v3/health"),
        ("/api/v3/diskspace", "/api/v3/diskspace"),
        ("/api/v3/system/task", "/api/v3/system/task"),
        ("/api/v3/config/host", "/api/v3/config/host"),
        ("/api/v3/config/naming", "/api/v3/config/naming"),
        (
            "/api/v3/config/mediamanagement",
            "/api/v3/config/mediamanagement",
        ),
        ("/api/v3/config/ui", "/api/v3/config/ui"),
        ("/api/v3/config/indexer", "/api/v3/config/indexer"),
        (
            "/api/v3/config/downloadclient",
            "/api/v3/config/downloadclient",
        ),
        ("/api/v3/config/importlist", "/api/v3/config/importlist"),
        ("/api/v3/notification", "/api/v3/notification"),
        ("/api/v3/notification/schema", "/api/v3/notification/schema"),
        ("/api/v3/indexer/schema", "/api/v3/indexer/schema"),
        (
            "/api/v3/downloadclient/schema",
            "/api/v3/downloadclient/schema",
        ),
        ("/api/v3/customformat", "/api/v3/customformat"),
        ("/api/v3/delayprofile", "/api/v3/delayprofile"),
        ("/api/v3/language", "/api/v3/language"),
        (
            "/api/v3/languageprofile/schema",
            "/api/v3/languageprofile/schema",
        ),
        (
            "/api/v3/qualitydefinition/limits",
            "/api/v3/qualitydefinition/limits",
        ),
    ] {
        checked(&app, "GET", path, route, None, ok).await;
    }

    let definitions = checked(
        &app,
        "GET",
        "/api/v3/qualitydefinition",
        "/api/v3/qualitydefinition",
        None,
        ok,
    )
    .await;
    assert!(
        definitions[0].as_object().unwrap().contains_key("minSize"),
        "v3's size fields: {definitions}"
    );

    let profile = checked(
        &app,
        "POST",
        "/api/v3/releaseprofile",
        "/api/v3/releaseprofile",
        Some(
            json!({"name": "Must", "enabled": true, "required": ["x265"], "ignored": [],
                    "indexerId": 0, "tags": []}),
        ),
        StatusCode::CREATED,
    )
    .await;
    assert_eq!(profile["indexerId"], 0, "v3's one indexer, any: {profile}");

    let page = checked(
        &app,
        "GET",
        "/api/v3/importlistexclusion/paged?page=1&pageSize=5",
        "/api/v3/importlistexclusion/paged",
        None,
        ok,
    )
    .await;
    assert_eq!(
        (page["page"].clone(), page["totalRecords"].clone()),
        (json!(1), json!(0)),
        "{page}"
    );
}
