//! Series: reads, lookup, adding, editing, moving, bulk edits and covers.

use std::time::Duration;

use axum::http::StatusCode;
use denkeeper_db::commands;
use denkeeper_db::library::{self, ExternalProvider, MetadataProvider, NewSeries, SeriesType};
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::{SHOW, command, tmdb_client};
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{
    app, app_with_folders, app_with_tmdb, episode_flags, first_validation_failure,
    library_with_show, root_folder, send, serve_show, write_file,
};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn series_reads_match_the_spec(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app(pool);

    let all = send(&app, "GET", "/api/v5/series", None).await;
    assert_eq!(all.status, StatusCode::OK);
    spec.check("get", "/api/v5/series", all.status, &all.body);
    let series = &all.body[0];
    assert_eq!(all.body.as_array().map(Vec::len), Some(1));
    assert_eq!(series["id"], show.series);
    assert_eq!(series["title"], "Possible Agents");
    assert_eq!(series["status"], "ended");
    assert_eq!(series["ended"], true);
    assert_eq!(
        (series["tmdbId"].as_i64(), series["tvdbId"].as_i64()),
        (Some(SHOW), Some(70001))
    );
    assert_eq!(series["imdbId"], "tt0000001");
    assert_eq!(series["seasonType"], "official");
    assert_eq!(
        series["remotePoster"],
        "https://image.tmdb.org/t/p/original/poster.jpg"
    );
    assert_eq!(series["folder"], "Possible Agents");
    let seasons: Vec<i64> = series["seasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|season| season["seasonNumber"].as_i64().unwrap())
        .collect();
    assert_eq!(seasons, vec![0, 1, 2]);
    let kinds: Vec<&str> = series["seasonTypes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|kind| kind["type"].as_str().unwrap())
        .collect();
    assert!(
        kinds.contains(&"official") && kinds.contains(&"dvd") && kinds.contains(&"absolute"),
        "{kinds:?}"
    );
    let statistics = &series["statistics"];
    assert_eq!(statistics["seasonCount"], 2, "specials don't count");
    assert_eq!(statistics["totalEpisodeCount"], 6);
    assert_eq!(statistics["episodeFileCount"], 1);
    assert_eq!(statistics["sizeOnDisk"], 1000);
    assert_eq!(statistics["releaseGroups"], json!(["GRP"]));
    let season_one = &series["seasons"][1]["statistics"];
    assert_eq!(season_one["episodeFileCount"], 1);
    assert_eq!(season_one["totalEpisodeCount"], 3);

    let by_tvdb = send(&app, "GET", "/api/v5/series?tvdbId=70001", None).await;
    spec.check("get", "/api/v5/series", by_tvdb.status, &by_tvdb.body);
    assert_eq!(by_tvdb.body.as_array().map(Vec::len), Some(1));
    let other_tvdb = send(&app, "GET", "/api/v5/series?TVDBID=5", None).await;
    assert_eq!(other_tvdb.body, json!([]));

    let one = send(
        &app,
        "GET",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    assert_eq!(one.status, StatusCode::OK);
    spec.check("get", "/api/v5/series/{id}", one.status, &one.body);
    assert_eq!(&one.body, series);
    let missing = send(&app, "GET", "/api/v5/series/999999", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    spec.check("get", "/api/v5/series/{id}", missing.status, &missing.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn lookup_searches_tmdb_and_knows_library_series(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    show.fake.serve(
        "/search/tv",
        json!({"page": 1, "total_pages": 1, "results": [
            {"id": 900_002, "name": "Possible Agents: Next", "first_air_date": "2010-01-01", "poster_path": "/n.jpg"},
            {"id": SHOW, "name": "Possible Agents"}]}),
    );
    let app = app_with_tmdb(pool.clone(), Some(tmdb_client(&show.fake)));

    let found = send(
        &app,
        "GET",
        "/api/v5/series/lookup?term=possible%20agents",
        None,
    )
    .await;
    assert_eq!(found.status, StatusCode::OK, "{}", found.body);
    spec.check("get", "/api/v5/series/lookup", found.status, &found.body);
    let new = &found.body[0];
    assert_eq!(new["id"], 0);
    assert_eq!(new["tmdbId"], 900_002);
    assert_eq!(new["titleSlug"], "possible-agents-next");
    assert_eq!(new["year"], 2010);
    assert_eq!(
        new["remotePoster"],
        "https://image.tmdb.org/t/p/original/n.jpg"
    );
    assert!(
        new.get("path").is_none(),
        "a series not in the library has no path: {new}"
    );
    let known = &found.body[1];
    assert_eq!(
        known["id"], show.series,
        "library series come back as themselves"
    );
    assert_eq!(known["path"], "/tv/Possible Agents");
    assert!(
        show.fake
            .seen()
            .iter()
            .any(|seen| seen.path == "/search/tv" && seen.query.contains("query=possible+agents")),
        "the lookup searches TMDB by the term: {:?}",
        show.fake.seen()
    );

    let by_id = send(
        &app,
        "GET",
        &format!("/api/v5/series/lookup?term=tmdb:{SHOW}"),
        None,
    )
    .await;
    spec.check("get", "/api/v5/series/lookup", by_id.status, &by_id.body);
    assert_eq!(by_id.body[0]["id"], show.series);
    let unknown = send(&app, "GET", "/api/v5/series/lookup?term=tmdb:123", None).await;
    assert_eq!(
        unknown.body,
        json!([]),
        "an id TMDB doesn't know finds nothing"
    );
    let not_an_id = send(&app, "GET", "/api/v5/series/lookup?term=tvdb:abc", None).await;
    assert_eq!(not_an_id.body, json!([]));

    let without_key = send(
        &app_with_tmdb(pool, None),
        "GET",
        "/api/v5/series/lookup?term=x",
        None,
    )
    .await;
    assert_eq!(without_key.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(
        without_key.body["message"]
            .as_str()
            .unwrap()
            .contains("tmdb_api_key"),
        "{}",
        without_key.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn new_series_folders_follow_the_series_folder_format(pool: PgPool) {
    sqlx::query(
        "UPDATE naming_config SET series_folder_format = '{Series Title} [tmdbid-{TmdbId}]'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let app = app_with_tmdb(pool.clone(), Some(tmdb_client(&fake)));
    let (_disk, root) = root_folder(&app).await;
    let added = send(
        &app,
        "POST",
        "/api/v5/series",
        Some(json!({
            "title": "Possible Agents", "tmdbId": SHOW, "rootFolderPath": root,
            "qualityProfileId": 1, "seasonType": "official", "monitored": true,
            "seasonFolder": true, "addOptions": {"monitor": "none"}
        })),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    assert_eq!(
        added.body["path"],
        format!("{root}/Possible Agents [tmdbid-{SHOW}]")
    );
}

/// Upstream's `SeriesFolderController`: the folder the naming settings give
/// a stored series, with the language it is named in.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn series_folder_follows_the_series_folder_format(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let path = format!("/api/v5/series/{}/folder", show.series);
    let plain = send(&app, "GET", &path, None).await;
    assert_eq!(plain.status, StatusCode::OK, "{}", plain.body);
    spec.check(
        "get",
        "/api/v5/series/{id}/folder",
        plain.status,
        &plain.body,
    );
    assert_eq!(
        plain.body,
        json!({"language": {"id": 1, "name": "English"}, "folder": "Possible Agents"}),
        "the default format, in the title's language"
    );

    sqlx::query(
        "UPDATE naming_config SET series_folder_format = '{Series Title} [tmdbid-{TmdbId}]'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let french = send(&app, "GET", &format!("{path}?language=2"), None).await;
    assert_eq!(french.status, StatusCode::OK, "{}", french.body);
    assert_eq!(
        french.body,
        json!({
            "language": {"id": 2, "name": "French"},
            "folder": format!("Possible Agents [tmdbid-{SHOW}]")
        }),
        "no translation kept: the title, in the asked-for language"
    );
    let unknown = send(&app, "GET", &format!("{path}?language=9999"), None).await;
    assert_eq!(
        unknown.body["language"],
        json!({"id": 1, "name": "English"}),
        "an unknown language falls back to the series': {}",
        unknown.body
    );

    let missing = send(&app, "GET", "/api/v5/series/999999/folder", None).await;
    assert_eq!(
        missing.status,
        StatusCode::NOT_FOUND,
        "no such series: {}",
        missing.body
    );
}

/// The add's search choice is queued after the new series' refresh and
/// scan, once (upstream's `SeriesScannedHandler`; D153).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_new_series_is_searched_after_its_first_refresh(pool: PgPool) {
    let server_folders = TestFolders::new();
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let tmdb = tmdb_client(&fake);
    let app = app_with_folders(pool.clone(), Some(tmdb.clone()), &server_folders);
    let (_disk, root) = root_folder(&app).await;
    let added = send(
        &app,
        "POST",
        "/api/v5/series",
        Some(json!({
            "title": "Possible Agents", "tmdbId": SHOW, "rootFolderPath": root,
            "qualityProfileId": 1, "seasonType": "official", "monitored": true,
            "seasonFolder": true, "tags": [],
            "addOptions": {"monitor": "all", "searchForMissingEpisodes": true}
        })),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let id = added.body["id"].as_i64().unwrap();
    let searches = || {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (String, Value)>(
                "SELECT name, body FROM commands WHERE name LIKE '%Search' ORDER BY id",
            )
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };
    assert!(searches().await.is_empty(), "nothing before the refresh");
    let registry = denkeeper_server::commands::registry(
        pool.clone(),
        Some(tmdb),
        None,
        server_folders.cloned(),
    );
    let refresh = || async {
        registry
            .get("RefreshSeries")
            .unwrap()
            .start(command(
                "RefreshSeries",
                json!({"seriesIds": [id], "isNewSeries": true}),
            ))
            .await
            .unwrap()
    };
    refresh().await;
    assert_eq!(
        searches().await,
        vec![("MissingEpisodeSearch".to_owned(), json!({"seriesId": id}))]
    );
    refresh().await;
    assert_eq!(searches().await.len(), 1, "an add searches once");

    // The scheduled refresh of everything skips a series fetched within
    // six hours; a user's fetches it (D156).
    let fetches = || {
        fake.seen()
            .iter()
            .filter(|seen| seen.path == format!("/tv/{SHOW}"))
            .count()
    };
    let before = fetches();
    let mut scheduled = command("RefreshSeries", json!({}));
    scheduled.trigger = denkeeper_db::commands::Trigger::Scheduled;
    registry
        .get("RefreshSeries")
        .unwrap()
        .start(scheduled.clone())
        .await
        .unwrap();
    assert_eq!(fetches(), before, "fresh: skipped");
    sqlx::query("UPDATE series SET last_refreshed = now() - interval '31 days'")
        .execute(&pool)
        .await
        .unwrap();
    registry
        .get("RefreshSeries")
        .unwrap()
        .start(scheduled)
        .await
        .unwrap();
    assert_eq!(fetches(), before + 1, "a month on: fetched");
    registry
        .get("RefreshSeries")
        .unwrap()
        .start(command("RefreshSeries", json!({})))
        .await
        .unwrap();
    assert_eq!(fetches(), before + 2, "a user's refresh fetches all");
}

/// Adds the show with `monitor` over a folder already holding S01E03's
/// file (every order agrees on it; S01E01 and S01E02 swap in the DVD
/// order), runs the queued refresh, and gives every episode's
/// `(season, episode, monitored)`.
async fn monitored_after_adding_over_a_file(pool: &PgPool, monitor: &str) -> Vec<(i64, i64, bool)> {
    let server_folders = TestFolders::new();
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let tmdb = tmdb_client(&fake);
    let app = app_with_folders(pool.clone(), Some(tmdb.clone()), &server_folders);
    let (_disk, root) = root_folder(&app).await;
    let added = send(
        &app,
        "POST",
        "/api/v5/series",
        Some(json!({
            "title": "Possible Agents", "tmdbId": SHOW, "rootFolderPath": root,
            "qualityProfileId": 1, "seasonType": "official", "monitored": true,
            "seasonFolder": true, "tags": [], "addOptions": {"monitor": monitor}
        })),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let id = i32::try_from(added.body["id"].as_i64().unwrap()).unwrap();
    let path = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    write_file(
        &path.join("Season 1/Possible.Agents.S01E03.720p.HDTV.x264-OLD.mkv"),
        1024,
    );
    let registry = denkeeper_server::commands::registry(
        pool.clone(),
        Some(tmdb),
        None,
        server_folders.cloned(),
    );
    registry
        .get("RefreshSeries")
        .unwrap()
        .start(command(
            "RefreshSeries",
            json!({"seriesIds": [id], "isNewSeries": true}),
        ))
        .await
        .unwrap();
    assert!(
        !library::has_pending_add(pool, id).await.unwrap(),
        "the refresh command completes the add"
    );
    episode_flags(&app, id).await
}

/// `monitor: existing` over a folder with a file monitors that episode:
/// the add's choices apply after the first scan, as upstream's
/// `SeriesScannedHandler` (D18).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn adding_existing_episodes_monitors_the_files_already_there(pool: PgPool) {
    assert_eq!(
        monitored_after_adding_over_a_file(&pool, "existing").await,
        vec![
            (0, 1, false),
            (1, 1, false),
            (1, 2, false),
            (1, 3, true),
            (2, 1, false),
            (2, 2, false)
        ],
        "only S01E03, whose file the scan found"
    );
}

/// `monitor: missing` over a folder with a file leaves that episode
/// unmonitored and monitors the rest (D18).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn adding_missing_episodes_leaves_the_files_already_there(pool: PgPool) {
    assert_eq!(
        monitored_after_adding_over_a_file(&pool, "missing").await,
        vec![
            (0, 1, false),
            (1, 1, true),
            (1, 2, true),
            (1, 3, false),
            (2, 1, true),
            (2, 2, true)
        ],
        "every regular episode but S01E03, whose file the scan found"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn add_refresh_and_delete_a_series(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let tmdb = tmdb_client(&fake);
    let app = app_with_tmdb(pool.clone(), Some(tmdb.clone()));
    let (_disk, root) = root_folder(&app).await;
    let request = json!({
        "title": "Whatever the client shows", "tmdbId": SHOW, "rootFolderPath": root,
        "qualityProfileId": 1, "seasonType": "official", "monitored": true, "seasonFolder": true,
        "tags": [], "addOptions": {"monitor": "firstSeason", "searchForMissingEpisodes": true}
    });

    let added = send(&app, "POST", "/api/v5/series", Some(request.clone())).await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    spec.check("post", "/api/v5/series", added.status, &added.body);
    let id = added.body["id"].as_i64().unwrap();
    assert_eq!(
        added.location.as_deref(),
        Some(format!("/api/v5/series/{id}").as_str())
    );
    assert_eq!(added.body["title"], "Possible Agents", "TMDB's title");
    assert_eq!(added.body["path"], format!("{root}/Possible Agents"));
    assert_eq!(added.body["rootFolderPath"], root.as_str());
    assert_eq!(added.body["tmdbId"], SHOW);
    assert_eq!(added.body["monitored"], true);
    assert_eq!(added.body["qualityProfileId"], 1);

    // The refresh is queued with the series, as upstream's SeriesAddedHandler.
    let queued = send(&app, "GET", "/api/v5/command", None).await;
    let refresh = &queued.body[0];
    assert_eq!(refresh["name"], "RefreshSeries");
    assert_eq!(refresh["body"]["seriesIds"], json!([id]));
    assert_eq!(refresh["body"]["isNewSeries"], true);

    // Running it applies "first season" (the refresh, then the add's
    // choices as the command applies them after its scan).
    let series_id = i32::try_from(id).unwrap();
    denkeeper_metadata::refresh_series(&pool, &tmdb, series_id)
        .await
        .unwrap();
    denkeeper_test_support::fixtures::apply_add_choices(&pool, series_id).await;
    let episodes = send(&app, "GET", &format!("/api/v5/episode?seriesId={id}"), None).await;
    let watched: Vec<(i64, bool)> = episodes
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|episode| {
            (
                episode["seasonNumber"].as_i64().unwrap(),
                episode["monitored"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        watched,
        vec![
            (0, false),
            (1, true),
            (1, true),
            (1, true),
            (2, false),
            (2, false)
        ]
    );
    let series = send(&app, "GET", &format!("/api/v5/series/{id}"), None).await;
    let seasons: Vec<bool> = series.body["seasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|season| season["monitored"].as_bool().unwrap())
        .collect();
    assert_eq!(seasons, vec![false, true, false]);

    // Again, by either id: already added.
    let again = send(&app, "POST", "/api/v5/series", Some(request.clone())).await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    let failure = first_validation_failure(spec, &again.body);
    assert_eq!(
        (
            failure["propertyName"].as_str(),
            failure["errorMessage"].as_str()
        ),
        (Some("TmdbId"), Some("This series has already been added"))
    );
    let mut by_tvdb = request.clone();
    by_tvdb["tmdbId"] = json!(0);
    by_tvdb["tvdbId"] = json!(70001);
    let again = send(&app, "POST", "/api/v5/series", Some(by_tvdb.clone())).await;
    assert_eq!(
        first_validation_failure(spec, &again.body)["propertyName"],
        "TvdbId"
    );

    // Delete: an unreadable deleteFiles is refused, never guessed (the
    // folder delete itself is in `series_folders_move_and_are_deleted_on_request`).
    let refused = send(
        &app,
        "DELETE",
        &format!("/api/v5/series/{id}?deleteFiles=maybe"),
        None,
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/series/{id}?deleteFiles=false&addImportListExclusion=true"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    spec.check(
        "delete",
        "/api/v5/series/{id}",
        deleted.status,
        &deleted.body,
    );
    assert_eq!(
        send(&app, "GET", &format!("/api/v5/series/{id}"), None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(&app, "DELETE", &format!("/api/v5/series/{id}"), None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM episodes")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "episodes go with the series");

    // A client that only knows the TVDB id: resolved through TMDB's /find.
    fake.serve(
        "/find/70001",
        json!({"tv_results": [{"id": SHOW, "name": "Possible Agents"}]}),
    );
    let added = send(&app, "POST", "/api/v5/series", Some(by_tvdb)).await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    assert_eq!(added.body["tmdbId"], SHOW);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn adding_a_series_is_validated_as_upstream(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let app = app_with_tmdb(pool.clone(), Some(tmdb_client(&fake)));
    let (disk, root) = root_folder(&app).await;
    let failures = |body: &Value| -> Vec<(String, String)> {
        first_validation_failure(spec, body);
        body.as_array()
            .unwrap()
            .iter()
            .map(|failure| {
                (
                    failure["propertyName"].as_str().unwrap().to_owned(),
                    failure["errorCode"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let pair = |property: &str, code: &str| (property.to_owned(), code.to_owned());

    let empty = send(&app, "POST", "/api/v5/series", Some(json!({}))).await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        failures(&empty.body),
        vec![
            pair("Path", "NotEmptyValidator"),
            pair("RootFolderPath", "NotEmptyValidator"),
            pair("QualityProfileId", "GreaterThanValidator"),
            pair("SeasonType", "NotEmptyValidator"),
            pair("Title", "NotEmptyValidator"),
            pair("TvdbId", "GreaterThanValidator"),
        ]
    );
    assert_eq!(
        empty.body[2]["errorMessage"],
        "'Quality Profile Id' must be greater than '0'."
    );

    let valid = json!({"title": "Possible Agents", "tmdbId": SHOW, "rootFolderPath": root,
                       "qualityProfileId": 1, "seasonType": "official"});
    let with = |field: &str, value: Value| {
        let mut body = valid.clone();
        body[field] = value;
        body
    };
    for (body, expected) in [
        (
            with("rootFolderPath", json!(format!("{root}/elsewhere"))),
            pair("RootFolderPath", "RootFolderExistsValidator"),
        ),
        (
            with("tags", json!([42])),
            pair("Tags", "TagExistsValidator"),
        ),
        (
            with("path", json!(root)),
            pair("Path", "RootFolderValidator"),
        ),
        (
            with("path", json!("/usr/bin/show")),
            pair("Path", "SystemFolderValidator"),
        ),
    ] {
        let reply = send(&app, "POST", "/api/v5/series", Some(body)).await;
        assert_eq!(failures(&reply.body), vec![expected], "{}", reply.body);
    }

    // A root folder named like the series.
    std::fs::create_dir(disk.path().join("Possible Agents")).unwrap();
    let named = format!("{root}/Possible Agents");
    send(
        &app,
        "POST",
        "/api/v5/rootfolder",
        Some(json!({"path": named})),
    )
    .await;
    let reply = send(
        &app,
        "POST",
        "/api/v5/series",
        Some(with("rootFolderPath", json!(named))),
    )
    .await;
    assert_eq!(
        failures(&reply.body),
        vec![pair("RootFolderPath", "SeriesFolderAsRootFolderValidator")]
    );

    // An unknown id at TMDB (its /find answers an empty list).
    fake.serve("/find/5", json!({"tv_results": []}));
    let reply = send(
        &app,
        "POST",
        "/api/v5/series",
        Some(with("tmdbId", json!(123))),
    )
    .await;
    assert_eq!(
        failures(&reply.body),
        vec![pair("TmdbId", "SeriesNotFound")]
    );
    let reply = send(
        &app,
        "POST",
        "/api/v5/series",
        Some(
            with("tvdbId", json!(5))
                .as_object()
                .map(|object| {
                    let mut object = object.clone();
                    object.remove("tmdbId");
                    Value::Object(object)
                })
                .unwrap(),
        ),
    )
    .await;
    assert_eq!(
        failures(&reply.body),
        vec![pair("TvdbId", "SeriesNotFound")]
    );

    // A series inside another's folder makes that folder an ancestor.
    let first = send(
        &app,
        "POST",
        "/api/v5/series",
        Some(with("path", json!(format!("{root}/shows/inner")))),
    )
    .await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.body);
    let reply = send(
        &app,
        "POST",
        "/api/v5/series",
        Some(
            json!({"title": "Other", "tmdbId": 900_002, "path": format!("{root}/shows"),
        "qualityProfileId": 1, "seasonType": "official"}),
        ),
    )
    .await;
    assert_eq!(
        failures(&reply.body),
        vec![pair("Path", "SeriesAncestorValidator")]
    );

    // A valid request without TMDB: 503, nothing added.
    let without = send(
        &app_with_tmdb(pool.clone(), None),
        "POST",
        "/api/v5/series",
        Some(with("tmdbId", json!(900_003))),
    )
    .await;
    assert_eq!(without.status, StatusCode::SERVICE_UNAVAILABLE);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM series")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn editing_a_series_applies_upstream_fields_seasons_and_season_type(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let tag: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ('kids') RETURNING id")
        .fetch_one(&pool)
        .await
        .unwrap();
    let app = app(pool.clone());
    let uri = format!("/api/v5/series/{}", show.series);
    let mut body = send(&app, "GET", &uri, None).await.body;
    body["monitored"] = json!(false);
    body["qualityProfileId"] = json!(2);
    body["seasonFolder"] = json!(false);
    body["monitorNewItems"] = json!("none");
    body["seriesType"] = json!("anime");
    body["tags"] = json!([tag]);
    body["seasons"][1]["monitored"] = json!(false);
    // The DVD order, though S01E01 has a file: files cover episodes, not
    // numbers, so switching is safe (upstream refuses).
    body["seasonType"] = json!("dvd");

    let updated = send(&app, "PUT", &uri, Some(body.clone())).await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    spec.check("put", "/api/v5/series/{id}", updated.status, &updated.body);
    assert_eq!(updated.body["monitored"], false);
    assert_eq!(updated.body["qualityProfileId"], 2);
    assert_eq!(updated.body["seasonFolder"], false);
    assert_eq!(updated.body["monitorNewItems"], "none");
    assert_eq!(updated.body["seriesType"], "anime");
    assert_eq!(updated.body["tags"], json!([tag]));
    assert_eq!(updated.body["seasonType"], "dvd");
    // Season 1 was switched off in the aired order the client saw: its three
    // episodes are off. Shown now in DVD numbers, where 1101 and 1102 swap.
    assert_eq!(
        episode_flags(&app, show.series).await,
        vec![
            (1, 1, false),
            (1, 2, false),
            (1, 3, false),
            (2, 1, true),
            (2, 2, true)
        ]
    );
    let first = send(
        &app,
        "GET",
        &format!("/api/v5/episode/{}", show.first),
        None,
    )
    .await;
    assert_eq!(
        (
            first.body["seasonNumber"].as_i64(),
            first.body["episodeNumber"].as_i64()
        ),
        (Some(1), Some(2))
    );
    assert_eq!(first.body["hasFile"], true, "the file follows the episode");

    // A body without the series type, new-item monitoring and season type
    // keeps the stored ones (D233), where upstream resets them.
    let mut older = updated.body.clone();
    for key in ["seriesType", "monitorNewItems", "seasonType"] {
        older.as_object_mut().unwrap().remove(key);
    }
    let kept = send(&app, "PUT", &uri, Some(older)).await;
    assert_eq!(kept.status, StatusCode::ACCEPTED, "{}", kept.body);
    assert_eq!(
        (
            kept.body["seriesType"].as_str(),
            kept.body["monitorNewItems"].as_str(),
            kept.body["seasonType"].as_str()
        ),
        (Some("anime"), Some("none"), Some("dvd")),
        "left out, kept"
    );

    // Path: unchanged with moveFiles is fine; a new path with moveFiles is
    // refused until files can be moved; without it the path just changes.
    let same = send(
        &app,
        "PUT",
        &format!("{uri}?moveFiles=true"),
        Some(updated.body.clone()),
    )
    .await;
    assert_eq!(same.status, StatusCode::ACCEPTED);
    let mut moved = updated.body.clone();
    moved["path"] = json!("/tv/Elsewhere/");
    // A move is queued (D49): the path waits for it.
    let queued = send(
        &app,
        "PUT",
        &format!("{uri}?moveFiles=true"),
        Some(moved.clone()),
    )
    .await;
    assert_eq!(queued.status, StatusCode::ACCEPTED, "{}", queued.body);
    assert_eq!(queued.body["pendingPath"], "/tv/Elsewhere");
    assert_ne!(queued.body["path"], "/tv/Elsewhere");
    // The old folder doesn't exist here, so the move only sets the path.
    let command: i32 = sqlx::query_scalar("SELECT id FROM commands WHERE name = 'MoveSeries'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let command = commands::get(&pool, command).await.unwrap().unwrap();
    denkeeper_server::import::series_folder::move_series(&pool, &command)
        .await
        .unwrap();
    let changed = send(&app, "PUT", &uri, Some(moved)).await;
    assert_eq!(changed.body["path"], "/tv/Elsewhere");
    assert!(
        changed.body.get("pendingPath").is_none(),
        "{}",
        changed.body
    );

    // Validation, every failing property at once.
    let mut bad = updated.body.clone();
    bad["path"] = json!("");
    bad["qualityProfileId"] = json!(0);
    bad["seasonType"] = json!("nope");
    bad["tags"] = json!([999]);
    let reply = send(&app, "PUT", &uri, Some(bad)).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    first_validation_failure(spec, &reply.body);
    let codes: Vec<&str> = reply
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["errorCode"].as_str().unwrap())
        .collect();
    assert_eq!(
        codes,
        vec![
            "NotEmptyValidator",
            "GreaterThanValidator",
            "SeasonTypeExistsValidator",
            "TagExistsValidator"
        ]
    );
    assert_eq!(
        reply.body[2]["errorMessage"],
        "This series has no 'nope' season type; it has: official, dvd, absolute"
    );
    let mut unknown = updated.body.clone();
    unknown["qualityProfileId"] = json!(999);
    let reply = send(&app, "PUT", &uri, Some(unknown)).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        first_validation_failure(spec, &reply.body)["errorMessage"],
        "Quality Profile does not exist"
    );

    let missing = send(
        &app,
        "PUT",
        "/api/v5/series/999999",
        Some(updated.body.clone()),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    spec.check("put", "/api/v5/series/{id}", missing.status, &missing.body);
}

/// D49: `moveFiles=true` keeps the path, records the new one as pending and
/// queues `MoveSeries`, which moves the folder and sets the path;
/// `deleteFiles=true` deletes the folder after the series.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn series_folders_move_and_are_deleted_on_request(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let (_disk, root) = root_folder(&app).await;
    let old = format!("{root}/Possible Agents");
    let new = format!("{root}/Moved/Possible Agents");
    std::fs::create_dir_all(format!("{old}/Season 1")).unwrap();
    std::fs::write(format!("{old}/Season 1/s01e01.mkv"), b"video").unwrap();
    sqlx::query("UPDATE series SET path = $1 WHERE id = $2")
        .bind(&old)
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    let path = format!("/api/v5/series/{}", show.series);
    let mut series = send(&app, "GET", &path, None).await.body;
    series["path"] = json!(new);
    let moved = send(
        &app,
        "PUT",
        &format!("{path}?moveFiles=true"),
        Some(series.clone()),
    )
    .await;
    assert_eq!(moved.status, StatusCode::ACCEPTED, "{}", moved.body);
    spec.check("put", "/api/v5/series/{id}", moved.status, &moved.body);
    assert_eq!(
        moved.body["path"],
        json!(old),
        "the path changes once moved"
    );
    assert_eq!(moved.body["pendingPath"], json!(new));
    let (command, body): (i32, Value) =
        sqlx::query_as("SELECT id, body FROM commands WHERE name = 'MoveSeries'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        body,
        json!({"seriesId": show.series, "sourcePath": old, "destinationPath": new})
    );

    // A second path change while the move is pending changes nothing.
    series["path"] = json!(format!("{root}/Elsewhere"));
    let waiting = send(&app, "PUT", &path, Some(series.clone())).await;
    assert_eq!(waiting.body["path"], json!(old));

    let command = commands::get(&pool, command).await.unwrap().unwrap();
    let message = denkeeper_server::import::series_folder::move_series(&pool, &command)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(message, format!("Moved to {new}"));
    assert!(
        !std::path::Path::new(&old).exists(),
        "the old folder is gone"
    );
    assert_eq!(
        std::fs::read(format!("{new}/Season 1/s01e01.mkv")).unwrap(),
        b"video"
    );
    let after = send(&app, "GET", &path, None).await.body;
    assert_eq!(after["path"], json!(new));
    assert!(after.get("pendingPath").is_none(), "{after}");

    // A move whose folder is gone fails back to the old path.
    sqlx::query("UPDATE series SET pending_path = $1 WHERE id = $2")
        .bind(format!("{root}/Third"))
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    std::fs::write(format!("{root}/Third"), b"a file, not a folder").unwrap();
    let mut failing = command.clone();
    failing.body = json!({"seriesId": show.series, "sourcePath": new, "destinationPath": format!("{root}/Third/x")});
    let failed = denkeeper_server::import::series_folder::move_series(&pool, &failing).await;
    assert!(failed.is_err(), "the move can't make its folder");
    let after = send(&app, "GET", &path, None).await.body;
    assert_eq!(after["path"], json!(new), "back to where the files are");
    assert!(after.get("pendingPath").is_none(), "{after}");

    // Deleting with deleteFiles removes the folder after the series.
    let deleted = send(&app, "DELETE", &format!("{path}?deleteFiles=true"), None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let mut gone = false;
    for _ in 0..50 {
        if !std::path::Path::new(&new).exists() {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(gone, "the series folder is deleted");
    assert!(
        std::path::Path::new(&root).is_dir(),
        "its root folder stays"
    );
}

/// D52: `/api/v5/series/editor` edits and deletes series in bulk.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn series_are_edited_and_deleted_in_bulk(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let (_old_disk, old_root) = root_folder(&app).await;
    let (_new_disk, new_root) = root_folder(&app).await;
    let mut connection = pool.acquire().await.unwrap();
    let other = library::insert_series(
        &mut connection,
        &NewSeries {
            title: "Other Agents".to_owned(),
            sort_title: "other agents".to_owned(),
            clean_title: "otheragents".to_owned(),
            title_slug: "other-agents".to_owned(),
            path: format!("{old_root}/Other Agents"),
            metadata_provider: MetadataProvider::Tmdb,
            series_type: SeriesType::Standard,
            quality_profile_id: 1,
            monitored: true,
            season_folder: true,
        },
    )
    .await
    .unwrap();
    library::set_series_external_id(&mut connection, other, ExternalProvider::Tmdb, "900002")
        .await
        .unwrap();
    drop(connection);
    sqlx::query("UPDATE series SET path = $1 WHERE id = $2")
        .bind(format!("{old_root}/Possible Agents"))
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    let tags: Vec<i32> =
        sqlx::query_scalar("INSERT INTO tags (label) VALUES ('a'), ('b') RETURNING id")
            .fetch_all(&pool)
            .await
            .unwrap();
    let ids = json!([show.series, other]);
    let edit = |body: Value| {
        let app = app.clone();
        async move { send(&app, "PUT", "/api/v5/series/editor", Some(body)).await }
    };

    let invalid = edit(json!({"seriesIds": ids, "rootFolderPath": "/nowhere", "qualityProfileId": 999, "tags": [999]})).await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    let codes: Vec<&str> = invalid
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorCode"].as_str().unwrap())
        .collect();
    assert_eq!(
        codes,
        [
            "RootFolderExistsValidator",
            "QualityProfileExistsValidator",
            "TagExistsValidator"
        ]
    );

    let changed = edit(
        json!({"seriesIds": ids, "monitored": false, "seriesType": "anime",
                               "tags": [tags[0], tags[1]], "applyTags": "add"}),
    )
    .await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.body);
    spec.check(
        "put",
        "/api/v5/series/editor",
        changed.status,
        &changed.body,
    );
    for series in changed.body.as_array().unwrap() {
        assert_eq!(series["monitored"], false);
        assert_eq!(series["seriesType"], "anime");
        assert_eq!(series["tags"], json!(tags));
        assert_eq!(series["seasonFolder"], true, "untouched");
    }
    let removed =
        edit(json!({"seriesIds": [other], "tags": [tags[0]], "applyTags": "remove"})).await;
    assert_eq!(removed.body[0]["tags"], json!([tags[1]]));
    let replaced =
        edit(json!({"seriesIds": [other], "tags": [tags[0]], "applyTags": "replace"})).await;
    assert_eq!(replaced.body[0]["tags"], json!([tags[0]]));

    // A new root folder: the path only, the folder name kept.
    let rooted = edit(json!({"seriesIds": [other], "rootFolderPath": new_root})).await;
    assert_eq!(rooted.body[0]["path"], format!("{new_root}/Other Agents"));
    // With moveFiles: a move is queued per series, the path waits.
    let moving =
        edit(json!({"seriesIds": [show.series], "rootFolderPath": new_root, "moveFiles": true}))
            .await;
    assert_eq!(moving.status, StatusCode::OK, "{}", moving.body);
    assert_eq!(
        moving.body[0]["path"],
        format!("{old_root}/Possible Agents")
    );
    assert_eq!(
        moving.body[0]["pendingPath"],
        format!("{new_root}/Possible Agents")
    );
    let moves: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'MoveSeries'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        moves,
        [
            json!({"seriesId": show.series, "sourcePath": format!("{old_root}/Possible Agents"),
                "destinationPath": format!("{new_root}/Possible Agents")})
        ]
    );

    let deleted = send(
        &app,
        "DELETE",
        "/api/v5/series/editor",
        Some(json!({"seriesIds": [other, 999], "addImportListExclusion": true})),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
    let left: Vec<i64> = send(&app, "GET", "/api/v5/series", None)
        .await
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|series| series["id"].as_i64().unwrap())
        .collect();
    assert_eq!(left, [i64::from(show.series)]);
    let excluded: Vec<String> = sqlx::query_scalar("SELECT title FROM import_list_exclusions")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(excluded, ["Other Agents"]);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn series_on_disk_are_imported_all_or_none(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let app = app_with_tmdb(pool.clone(), Some(tmdb_client(&fake)));
    let (_disk, root) = root_folder(&app).await;
    let folder = format!("{root}/Possible Agents (2002)");
    std::fs::create_dir_all(&folder).unwrap();
    let series = |path: &str, tmdb: i64| {
        json!({
            "title": "Possible Agents", "tmdbId": tmdb, "path": path,
            "qualityProfileId": 1, "seasonType": "official", "monitored": true,
            "seasonFolder": true, "addOptions": {"monitor": "all"}
        })
    };
    let roots = send(&app, "GET", "/api/v5/rootfolder", None).await;
    assert_eq!(
        roots.body[0]["unmappedFolders"][0]["name"],
        "Possible Agents (2002)"
    );

    // The same series twice: refused, and nothing is added.
    let twice = send(
        &app,
        "POST",
        "/api/v5/series/import",
        Some(json!([
            series(&folder, SHOW),
            series(&format!("{root}/Other"), SHOW)
        ])),
    )
    .await;
    assert_eq!(twice.status, StatusCode::BAD_REQUEST, "{}", twice.body);
    assert_eq!(twice.body[0]["errorCode"], "SeriesExistsValidator");
    let none = send(&app, "GET", "/api/v5/series", None).await;
    assert_eq!(none.body, json!([]));
    // One TMDB doesn't know: refused too.
    let unknown = send(
        &app,
        "POST",
        "/api/v5/series/import",
        Some(json!([
            series(&folder, SHOW),
            series(&format!("{root}/Other"), 424_242)
        ])),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST, "{}", unknown.body);
    assert_eq!(
        send(&app, "GET", "/api/v5/series", None).await.body,
        json!([])
    );

    let imported = send(
        &app,
        "POST",
        "/api/v5/series/import",
        Some(json!([series(&folder, SHOW)])),
    )
    .await;
    assert_eq!(imported.status, StatusCode::OK, "{}", imported.body);
    spec.check(
        "post",
        "/api/v5/series/import",
        imported.status,
        &imported.body,
    );
    assert_eq!(
        imported.body[0]["path"], folder,
        "the folder on disk is kept"
    );
    assert_eq!(imported.body[0]["tmdbId"], SHOW);
    let roots = send(&app, "GET", "/api/v5/rootfolder", None).await;
    assert_eq!(roots.body[0]["unmappedFolders"], json!([]));
    let again = send(
        &app,
        "POST",
        "/api/v5/series/import",
        Some(json!([series(&folder, SHOW)])),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
}

/// A path built from a root folder is known only once the series is
/// resolved: when it is another one's in the same import, nothing is added,
/// and the answer says so.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_import_whose_built_paths_collide_adds_none(pool: PgPool) {
    const NAMESAKE: i64 = 919_191;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    fake.serve(
        &format!("/tv/{NAMESAKE}"),
        json!({
            "id": NAMESAKE, "name": "Possible Agents", "original_name": "Possible Agents",
            "status": "Ended", "first_air_date": "2019-01-04", "origin_country": ["US"],
            "original_language": "en", "seasons": [{"season_number": 1}],
            "external_ids": {"tvdb_id": 70_999}
        }),
    );
    let app = app_with_tmdb(pool.clone(), Some(tmdb_client(&fake)));
    let (_disk, root) = root_folder(&app).await;
    let folder = format!("{root}/Possible Agents");
    std::fs::create_dir_all(&folder).unwrap();

    let refused = send(
        &app,
        "POST",
        "/api/v5/series/import",
        Some(json!([
            {"title": "Possible Agents", "tmdbId": SHOW, "path": folder,
             "qualityProfileId": 1, "seasonType": "official", "monitored": true,
             "seasonFolder": true},
            {"title": "Possible Agents", "tmdbId": NAMESAKE, "rootFolderPath": root,
             "qualityProfileId": 1, "seasonType": "official", "monitored": true,
             "seasonFolder": true}
        ])),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(
        refused.body[0]["errorCode"], "SeriesPathValidator",
        "{}",
        refused.body
    );
    let listed = send(&app, "GET", "/api/v5/series", None).await;
    assert_eq!(
        listed.body,
        json!([]),
        "neither series added, as the answer says"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn series_covers_are_kept_and_served(pool: PgPool) {
    let server_folders = TestFolders::new();
    let root = server_folders.covers().to_path_buf();
    let show = library_with_show(&pool).await;
    let app = app_with_folders(pool.clone(), None, &server_folders);
    for (size, body) in [("original", "full"), ("w342", "mid"), ("w185", "small")] {
        show.fake
            .serve(&format!("/t/p/{size}/poster.jpg"), json!(body));
    }
    let series = send(
        &app,
        "GET",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    let images = series.body["images"].clone();
    assert!(images[0].get("url").is_none(), "nothing kept yet: {images}");
    let tmdb = tmdb_client(&show.fake);
    let written =
        denkeeper_server::media_cover::ensure_covers(&tmdb, &root, show.series, &images).await;
    assert_eq!(written, 3, "the poster at three sizes; no fanart");

    let series = send(
        &app,
        "GET",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    let url = series.body["images"][0]["url"].as_str().unwrap().to_owned();
    assert!(
        url.starts_with(&format!(
            "/MediaCover/{}/poster.jpg?lastWrite=",
            show.series
        )),
        "{url}"
    );
    let listed = send(&app, "GET", "/api/v5/series", None).await;
    assert_eq!(listed.body[0]["images"][0]["url"], url.as_str());
    let small = send(
        &app,
        "GET",
        &format!("/api/v5/mediacover/{}/poster-250.jpg", show.series),
        None,
    )
    .await;
    assert_eq!(small.status, StatusCode::OK);
    assert_eq!(small.body, json!("small"));
    let missing = send(
        &app,
        "GET",
        &format!("/api/v5/mediacover/{}/fanart-360.jpg", show.series),
        None,
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let odd = send(
        &app,
        "GET",
        &format!("/api/v5/mediacover/{}/sources.json", show.series),
        None,
    )
    .await;
    assert_eq!(odd.status, StatusCode::NOT_FOUND);
    // Unchanged on TMDB: nothing fetched again.
    assert_eq!(
        denkeeper_server::media_cover::ensure_covers(&tmdb, &root, show.series, &images).await,
        0
    );

    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert!(
        !root.join(show.series.to_string()).exists(),
        "covers removed"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn xem_names_are_the_series_alternate_titles(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::library::replace_scene_titles(
        &mut connection,
        show.series,
        &[
            denkeeper_db::library::SceneTitle {
                title: "Possible Agents".to_owned(),
                scene_season_number: None,
            },
            denkeeper_db::library::SceneTitle {
                title: "Possible Agents Part Two".to_owned(),
                scene_season_number: Some(2),
            },
        ],
    )
    .await
    .unwrap();
    drop(connection);
    let app = app(pool.clone());
    let series = send(
        &app,
        "GET",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    spec.check("get", "/api/v5/series/{id}", series.status, &series.body);
    assert_eq!(
        series.body["alternateTitles"],
        json!([
            {"title": "Possible Agents", "sceneSeasonNumber": null},
            {"title": "Possible Agents Part Two", "sceneSeasonNumber": 2}
        ])
    );
    // Matching knows the season's name: a release under it is this series.
    let parsed = send(
        &app,
        "GET",
        "/api/v5/parse?title=Possible.Agents.Part.Two.S02E01.720p.HDTV.x264-GRP",
        None,
    )
    .await;
    assert_eq!(parsed.body["series"]["id"], show.series, "{}", parsed.body);
}
