//! Settings > Import Lists for the three libraries: lists, their sync
//! options and exclusions.

use axum::http::StatusCode;
use denkeeper_db::sqlx::PgPool;
use denkeeper_test_support::html;
use denkeeper_test_support::page::sign_in;
use serde_json::json;

use crate::{api_json, api_post, app, app_with_tmdb, setup, signed_in};

/// A library's tab of Import Lists (D269; one page for all three was
/// D251): `body` is its section's markup.
struct Section {
    body: String,
}

async fn lists_section(app: &axum::Router, cookie: &str, tab: &str, anchor: &str) -> Section {
    let page = signed_in(app, "GET", tab, cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert_eq!(
        crate::settings::current_tab(&page.body).as_deref(),
        Some(tab),
        "{tab} is its own tab: {}",
        page.body
    );
    let body = html::elements(&page.body, "section")
        .into_iter()
        .find(|section| section.attribute("id") == Some(anchor))
        .map(|section| section.inner_html().to_owned());
    assert!(
        body.is_some(),
        "the page has a {anchor} section: {}",
        page.body
    );
    let series = signed_in(app, "GET", "/settings/importlists", cookie, None).await;
    assert!(
        !html::elements(&series.body, "section")
            .iter()
            .any(|section| section.attribute("id") == Some(anchor)),
        "the series tab leaves the {anchor} lists to theirs: {}",
        series.body
    );
    Section {
        body: body.unwrap_or_default(),
    }
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn import_lists_are_added_with_their_series_options(pool: PgPool) {
    setup(&pool).await;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    sqlx::query("INSERT INTO root_folders (path) VALUES ($1)")
        .bind(&root)
        .execute(&pool)
        .await
        .unwrap();
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/importlists", &cookie, None).await;
    assert!(page.body.contains("Plex Watchlist RSS"), "{}", page.body);
    let form = signed_in(
        &app,
        "GET",
        "/settings/importlists/new?implementation=CustomImport",
        &cookie,
        None,
    )
    .await;
    assert!(
        form.body.contains(r#"name="rootFolderPath""#) && form.body.contains(&root),
        "{}",
        form.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/importlists/save",
        &cookie,
        Some(&format!(
            "id=0&implementation=CustomImport&name=Mine&seasonFolder=on&rootFolderPath={}&qualityProfileId=1&shouldMonitor=pilot&monitorNewItems=none&seriesType=daily&tagExisting=add&field.baseUrl=https%3A%2F%2Flist.invalid%2Fshows&intent=save",
            root.replace('/', "%2F")
        )),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/importlists?notice=saved"),
        "{}",
        saved.body
    );
    let (monitor, kind): (String, String) =
        sqlx::query_as("SELECT should_monitor, series_type FROM import_lists")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((monitor.as_str(), kind.as_str()), ("pilot", "daily"));
}

/// D47: the clean library options and Sync Now.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn import_list_sync_options_are_saved_and_sync_now_queues(pool: PgPool) {
    setup(&pool).await;
    let tag: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ('gone') RETURNING id")
        .fetch_one(&pool)
        .await
        .unwrap();
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/importlists", &cookie, None).await;
    assert!(
        page.body.contains("Clean Library Level")
            && html::selected_option(&page.body, "listSyncLevel")
                == Some(("disabled".to_owned(), "Disabled".to_owned()))
            && html::option(&page.body, "listSyncTag", &tag.to_string())
                .is_some_and(|choice| !choice.selected && choice.label == "gone"),
        "{}",
        page.body
    );
    let refused = signed_in(
        &app,
        "POST",
        "/settings/importlists/sync/save",
        &cookie,
        Some("listSyncLevel=keepAndTag&listSyncTag=0"),
    )
    .await;
    assert_eq!(
        refused.location.as_deref(),
        Some("/settings/importlists?notice=synctag")
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/importlists/sync/save",
        &cookie,
        Some(&format!("listSyncLevel=keepAndTag&listSyncTag={tag}")),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/importlists?notice=saved")
    );
    let stored: (String, Option<i32>) =
        sqlx::query_as("SELECT list_sync_level, list_sync_tag FROM import_list_config")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stored, ("keepAndTag".to_owned(), Some(tag)));
    let page = signed_in(&app, "GET", "/settings/importlists", &cookie, None).await;
    assert!(
        html::selected_option(&page.body, "listSyncLevel")
            == Some(("keepAndTag".to_owned(), "Keep and Tag".to_owned()))
            && html::selected_option(&page.body, "listSyncTag")
                == Some((tag.to_string(), "gone".to_owned())),
        "{}",
        page.body
    );
    let synced = signed_in(
        &app,
        "POST",
        "/settings/importlists/sync/run",
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        synced.location.as_deref(),
        Some("/settings/importlists?notice=syncing")
    );
    let queued: i64 =
        sqlx::query_scalar("SELECT count(*) FROM commands WHERE name = 'ImportListSync'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(queued, 1);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn import_list_exclusions_are_listed_added_and_removed(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/importlists", &cookie, None).await;
    assert!(page.body.contains("No exclusions."), "{}", page.body);
    let invalid = signed_in(
        &app,
        "POST",
        "/settings/importlists/exclusion/save",
        &cookie,
        Some("id=0&title=Nothing&tvdbId=&tmdbId="),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    assert!(
        invalid.body.contains("must not be empty"),
        "{}",
        invalid.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/importlists/exclusion/save",
        &cookie,
        Some("id=0&title=Breaking+Bad&tvdbId=&tmdbId=1396"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/importlists?notice=saved"),
        "{}",
        saved.body
    );
    let id: i32 = sqlx::query_scalar("SELECT id FROM import_list_exclusions")
        .fetch_one(&pool)
        .await
        .unwrap();
    let page = signed_in(&app, "GET", "/settings/importlists", &cookie, None).await;
    assert!(
        page.body.contains("Breaking Bad") && page.body.contains("1396"),
        "{}",
        page.body
    );
    let form = signed_in(
        &app,
        "GET",
        &format!("/settings/importlists/exclusion/{id}"),
        &cookie,
        None,
    )
    .await;
    assert!(form.body.contains(r#"value="1396""#), "{}", form.body);
    // A delete the API refuses says so, not "Removed.".
    for statement in [
        "CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN RAISE EXCEPTION 'refused for the test'; END $$",
        "CREATE TRIGGER refuse BEFORE DELETE ON import_list_exclusions \
         FOR EACH ROW EXECUTE FUNCTION refuse()",
    ] {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }
    let refused = signed_in(
        &app,
        "POST",
        &format!("/settings/importlists/exclusion/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(refused.location, None, "not sent on to the notice");
    assert!(
        refused.body.contains("Database error"),
        "the API's message: {}",
        refused.body
    );
    sqlx::query("DROP TRIGGER refuse ON import_list_exclusions")
        .execute(&pool)
        .await
        .unwrap();
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/importlists/exclusion/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/importlists?notice=deleted")
    );
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM import_list_exclusions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

/// Settings > Movies > Import Lists: Radarr's lists, their options and
/// the movie exclusions (D163).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_import_lists_are_managed_through_the_pages(pool: PgPool) {
    setup(&pool).await;
    let app = app_with_tmdb(&pool, "", None);
    let cookie = sign_in(&app, false).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().display().to_string();
    let (status, _) = api_post(&app, "/api/v3/rootfolder", &json!({"path": root})).await;
    assert_eq!(status, StatusCode::CREATED);
    let here = "/settings/movies/importlists";
    let page = lists_section(&app, &cookie, here, "movies").await;
    for text in [
        "<h2>Movies <span class=\"count\">",
        "StevenLu Custom",
        "Remove and Delete",
        "No exclusions.",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    let settings = signed_in(&app, "GET", "/settings/importlists", &cookie, None).await;
    assert!(
        html::has_link(&settings.body, "/settings/import"),
        "the sidebar links Settings > Import: {}",
        settings.body
    );
    assert!(
        html::has_link(&settings.body, "/settings/movies/importlists"),
        "Import Lists has a movies tab: {}",
        settings.body
    );

    let new = signed_in(
        &app,
        "GET",
        &format!("{here}/new?implementation=RSSImport"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(new.status, StatusCode::OK);
    assert_eq!(
        html::selected_option(&new.body, "monitor")
            .map(|(value, _)| value)
            .as_deref(),
        Some("movieOnly"),
        "{}",
        new.body
    );
    assert_eq!(
        html::selected_option(&new.body, "minimumAvailability")
            .map(|(value, _)| value)
            .as_deref(),
        Some("released"),
        "{}",
        new.body
    );
    let saved = signed_in(
        &app,
        "POST",
        &format!("{here}/save"),
        &cookie,
        Some(&format!(
            "implementation=RSSImport&name=Heist+Feed&enableAuto=on&monitor=movieAndCollection\
             &minimumAvailability=inCinemas&qualityProfileId=4&rootFolderPath={}\
             &field.link=https%3A%2F%2Frss.example%2Flist",
            root.replace('/', "%2F")
        )),
    )
    .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/movies/importlists?notice=saved")
    );
    let lists = api_json(&app, "/api/v3/importlist").await;
    let list = &lists[0];
    assert_eq!(
        (
            &list["enabled"],
            &list["enableAuto"],
            &list["monitor"],
            &list["minimumAvailability"]
        ),
        (
            &json!(false),
            &json!(true),
            &json!("movieAndCollection"),
            &json!("inCinemas")
        )
    );
    assert_eq!(list["fields"][0]["value"], "https://rss.example/list");
    let id = list["id"].as_i64().unwrap();
    let edit = signed_in(&app, "GET", &format!("{here}/{id}"), &cookie, None).await;
    assert_eq!(edit.status, StatusCode::OK);
    assert!(
        edit.body.contains("Heist Feed"),
        "the edit form shows the saved list's name: {}",
        edit.body
    );
    let page = signed_in(&app, "GET", "/settings/importlists", &cookie, None).await;
    let shows = html::elements(&page.body, "section")
        .into_iter()
        .find(|section| section.attribute("id") == Some("tv"))
        .map(|section| section.inner_html().to_owned());
    assert!(
        shows
            .as_deref()
            .is_some_and(|tv| !tv.contains("Heist Feed")),
        "the shows' lists are apart, in their own section: {}",
        page.body
    );
    assert!(
        !page.body.contains("Heist Feed"),
        "the movie list is on its own tab (D269): {}",
        page.body
    );
    let tab = signed_in(&app, "GET", here, &cookie, None).await;
    assert!(
        tab.body.contains("Heist Feed"),
        "the movies' tab lists it: {}",
        tab.body
    );

    let level = signed_in(
        &app,
        "POST",
        &format!("{here}/sync/save"),
        &cookie,
        Some("listSyncLevel=keepAndUnmonitor"),
    )
    .await;
    assert_eq!(level.status, StatusCode::SEE_OTHER);
    let config = api_json(&app, "/api/v3/config/importlist").await;
    assert_eq!(config["listSyncLevel"], "keepAndUnmonitor");

    let exclude = |form: &'static str| {
        signed_in(
            &app,
            "POST",
            "/settings/movies/importlists/exclusion/save",
            &cookie,
            Some(form),
        )
    };
    let added = exclude("tmdbId=603&movieTitle=The+Matrix&movieYear=1999").await;
    assert_eq!(
        added.location.as_deref(),
        Some("/settings/movies/importlists?notice=excluded")
    );
    let again = exclude("tmdbId=603&movieTitle=The+Matrix").await;
    assert_eq!(
        again.location.as_deref(),
        Some("/settings/movies/importlists?notice=notexcluded")
    );
    let page = lists_section(&app, &cookie, here, "movies").await;
    assert!(
        page.body.contains("The Matrix"),
        "the exclusions list the excluded movie: {}",
        page.body
    );
    assert!(
        page.body.contains("1999"),
        "the excluded movie shows its year: {}",
        page.body
    );
    let exclusions = api_json(&app, "/api/v3/exclusions").await;
    let exclusion = exclusions[0]["id"].as_i64().unwrap();
    let removed = signed_in(
        &app,
        "POST",
        &format!("{here}/exclusion/{exclusion}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(removed.status, StatusCode::SEE_OTHER);
    assert_eq!(api_json(&app, "/api/v3/exclusions").await, json!([]));

    let deleted = signed_in(
        &app,
        "POST",
        &format!("{here}/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::SEE_OTHER);
    assert_eq!(api_json(&app, "/api/v3/importlist").await, json!([]));
}

/// Settings > Music > Import Lists: Lidarr's lists and the music
/// exclusions (D177).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_import_lists_are_managed_through_the_pages(pool: PgPool) {
    setup(&pool).await;
    let app = app_with_tmdb(&pool, "", None);
    let cookie = sign_in(&app, false).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().display().to_string();
    let metadata = api_json(&app, "/api/v1/metadataprofile").await[0]["id"].clone();
    let quality = api_json(&app, "/api/v1/qualityprofile").await[0]["id"].clone();
    let (status, _) = api_post(
        &app,
        "/api/v1/rootfolder",
        &json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                "defaultQualityProfileId": quality}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let here = "/settings/music/importlists";
    let page = lists_section(&app, &cookie, here, "music").await;
    for text in [
        "<h2>Music <span class=\"count\">",
        "Last.fm User",
        "MusicBrainz Series",
        "No exclusions.",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    let settings = signed_in(&app, "GET", "/settings/importlists", &cookie, None).await;
    assert!(
        html::has_link(&settings.body, "/settings/music/importlists"),
        "Import Lists has a music tab: {}",
        settings.body
    );

    let new = signed_in(
        &app,
        "GET",
        &format!("{here}/new?implementation=LastFmUser"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(new.status, StatusCode::OK);
    assert!(
        html::selected_option(&new.body, "shouldMonitor")
            .is_some_and(|(value, _)| value == "entireArtist")
            && html::selected_option(&new.body, "monitorNewItems")
                .is_some_and(|(value, _)| value == "all"),
        "{}",
        new.body
    );
    for text in ["Monitor existing albums", "Metadata Profile"] {
        assert!(new.body.contains(text), "{text}: {}", new.body);
    }
    // Lidarr tests an enabled list as it saves it: a list served here.
    let list_url = {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let router = axum::Router::new().route(
            "/artists",
            axum::routing::get(|| async {
                axum::Json(json!([{"MusicBrainzId": "11111111-2222-3333-4444-555555555555"}]))
            }),
        );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        format!("http://127.0.0.1:{port}/artists")
    };
    let saved = signed_in(
        &app,
        "POST",
        &format!("{here}/save"),
        &cookie,
        Some(&format!(
            "implementation=CustomImport&name=Friends&enableAutomaticAdd=on&shouldSearch=on\
             &shouldMonitor=specificAlbum&monitorNewItems=new&qualityProfileId={quality}\
             &metadataProfileId={metadata}&rootFolderPath={}&field.baseUrl={}",
            root.replace('/', "%2F"),
            list_url.replace(':', "%3A").replace('/', "%2F")
        )),
    )
    .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/music/importlists?notice=saved")
    );
    let lists = api_json(&app, "/api/v1/importlist").await;
    let list = &lists[0];
    for (key, value) in [
        ("enableAutomaticAdd", json!(true)),
        ("shouldMonitorExisting", json!(false)),
        ("shouldSearch", json!(true)),
        ("shouldMonitor", json!("specificAlbum")),
        ("monitorNewItems", json!("new")),
        ("rootFolderPath", json!(root)),
        ("qualityProfileId", quality.clone()),
        ("metadataProfileId", metadata.clone()),
    ] {
        assert_eq!(list[key], value, "{key}");
    }
    assert_eq!(list["fields"][0]["value"], list_url);
    let id = list["id"].as_i64().unwrap();
    let edit = signed_in(&app, "GET", &format!("{here}/{id}"), &cookie, None).await;
    assert_eq!(edit.status, StatusCode::OK);
    assert!(
        edit.body.contains("Friends"),
        "the edit form shows the saved list's name: {}",
        edit.body
    );
    assert_eq!(
        html::selected_option(&edit.body, "shouldMonitor")
            .map(|(value, _)| value)
            .as_deref(),
        Some("specificAlbum"),
        "{}",
        edit.body
    );
    let movies = lists_section(&app, &cookie, "/settings/movies/importlists", "movies").await;
    assert!(
        !movies.body.contains("Friends"),
        "each library's lists apart"
    );

    let exclude = |form: &'static str| {
        signed_in(
            &app,
            "POST",
            "/settings/music/importlists/exclusion/save",
            &cookie,
            Some(form),
        )
    };
    let added =
        exclude("foreignId=11111111-2222-3333-4444-555555555555&artistName=Made+Up+Band").await;
    assert_eq!(
        added.location.as_deref(),
        Some("/settings/music/importlists?notice=excluded")
    );
    let again =
        exclude("foreignId=11111111-2222-3333-4444-555555555555&artistName=Made+Up+Band").await;
    assert_eq!(
        again.location.as_deref(),
        Some("/settings/music/importlists?notice=notexcludedmusic")
    );
    let page = lists_section(&app, &cookie, here, "music").await;
    assert!(
        page.body.contains("Made Up Band"),
        "the exclusions list the excluded artist: {}",
        page.body
    );
    assert!(
        page.body.contains("11111111-2222-3333-4444-555555555555"),
        "the excluded artist shows its MusicBrainz id: {}",
        page.body
    );
    let exclusions = api_json(&app, "/api/v1/importlistexclusion").await;
    let exclusion = exclusions[0]["id"].as_i64().unwrap();
    let removed = signed_in(
        &app,
        "POST",
        &format!("{here}/exclusion/{exclusion}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(removed.status, StatusCode::SEE_OTHER);
    assert_eq!(
        api_json(&app, "/api/v1/importlistexclusion").await,
        json!([])
    );

    let deleted = signed_in(
        &app,
        "POST",
        &format!("{here}/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::SEE_OTHER);
    assert_eq!(api_json(&app, "/api/v1/importlist").await, json!([]));
}
