//! Import lists, their sync and their exclusions.

use axum::http::StatusCode;
use denkeeper_db::commands;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_server::folders::Folders;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::{SHOW, tmdb_client};
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{app, app_with_folders, library_with_show, root_folder, send};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn import_lists_are_providers_with_series_options(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool.clone());
    let (_disk, root) = root_folder(&app).await;
    let schema = send(&app, "GET", "/api/v5/importlist/schema", None).await;
    spec.check(
        "get",
        "/api/v5/importlist/schema",
        schema.status,
        &schema.body,
    );
    let names: Vec<&str> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|template| template["implementation"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["CustomImport", "PlexRssImport", "SonarrImport"]);
    let sonarr = &schema.body[2];
    assert_eq!(sonarr["listType"], "program");
    assert_eq!(sonarr["minRefreshInterval"], "00:05:00");
    assert_eq!(sonarr["language"]["name"], "English");

    let tag: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ('lists') RETURNING id")
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut list = json!({
        "name": "Plex", "implementation": "PlexRssImport", "configContract": "PlexRssImportSettings",
        "enableAutomaticAdd": true, "searchForMissingEpisodes": true, "shouldMonitor": "firstSeason",
        "monitorNewItems": "none", "rootFolderPath": "/nowhere", "qualityProfileId": 0,
        "seriesType": "anime", "seasonFolder": true, "tagExisting": "sync", "tags": [tag],
        "fields": [{"name": "url", "value": "https://rss.plex.tv/feed"}]
    });
    let invalid = send(
        &app,
        "POST",
        "/api/v5/importlist?skipTesting=true",
        Some(list.clone()),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    let messages: Vec<&str> = invalid
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorMessage"].as_str().unwrap())
        .collect();
    assert!(
        messages.contains(&"Root folder '/nowhere' does not exist")
            && messages.contains(&"'Quality Profile Id' must be greater than '0'."),
        "{messages:?}"
    );
    list["rootFolderPath"] = json!(root);
    list["qualityProfileId"] = json!(1);
    let created = send(
        &app,
        "POST",
        "/api/v5/importlist?skipTesting=true",
        Some(list),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check("post", "/api/v5/importlist", created.status, &created.body);
    assert_eq!(created.body["shouldMonitor"], "firstSeason");
    assert_eq!(created.body["seriesType"], "anime");
    assert_eq!(created.body["tagExisting"], "sync");
    assert_eq!(created.body["listType"], "plex");
    let id = created.body["id"].as_i64().unwrap();
    let detail = send(&app, "GET", &format!("/api/v5/tag/detail/{tag}"), None).await;
    assert_eq!(detail.body["importListIds"], json!([id]));
    let listed = send(&app, "GET", "/api/v5/importlist", None).await;
    spec.check("get", "/api/v5/importlist", listed.status, &listed.body);
    assert_eq!(listed.body.as_array().unwrap().len(), 1);

    // Upstream's `ImportListBulkResourceMapper` applies the language and
    // `tagExisting` too, keeping what isn't sent; each list edited syncs
    // now, as after a single `PUT` (upstream's `ProviderUpdatedEvent` per
    // provider). The add's sync is cleared first: a queued one is reused.
    sqlx::query("DELETE FROM commands WHERE name = 'ImportListSync'")
        .execute(&pool)
        .await
        .unwrap();
    let bulk = send(
        &app,
        "PUT",
        "/api/v5/importlist/bulk",
        Some(json!({"ids": [id], "tagExisting": "add", "language": {"id": 2, "name": "French"}})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    spec.check("put", "/api/v5/importlist/bulk", bulk.status, &bulk.body);
    assert_eq!(bulk.body[0]["tagExisting"], "add", "{}", bulk.body);
    assert_eq!(
        bulk.body[0]["language"],
        json!({"id": 2, "name": "French"}),
        "{}",
        bulk.body
    );
    assert_eq!(
        bulk.body[0]["seriesType"], "anime",
        "unsent fields are kept"
    );
    let synced: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'ImportListSync'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        synced,
        [json!({"definitionId": id})],
        "the edited list syncs now"
    );
    let stored = send(&app, "GET", &format!("/api/v5/importlist/{id}"), None).await;
    assert_eq!(stored.body["tagExisting"], "add", "stored: {}", stored.body);
    assert_eq!(stored.body["language"]["id"], 2, "stored: {}", stored.body);
    let bad = send(
        &app,
        "PUT",
        "/api/v5/importlist/bulk",
        Some(json!({"ids": [id], "tagExisting": "sometimes"})),
    )
    .await;
    assert_eq!(
        bad.status,
        StatusCode::BAD_REQUEST,
        "not a TagExistingType: {}",
        bad.body
    );

    let deleted = send(&app, "DELETE", &format!("/api/v5/importlist/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
}

/// Runs the `ImportListSync` command `id` as the worker would.
async fn run_list_sync(pool: &PgPool, folders: &Folders, fake: &FakeTmdb, id: i64) -> String {
    let command = commands::get(pool, i32::try_from(id).unwrap())
        .await
        .unwrap()
        .unwrap();
    denkeeper_server::import_lists::list_sync::import_list_sync(
        pool,
        Some(&tmdb_client(fake)),
        None,
        folders,
        &command,
    )
    .await
    .unwrap()
    .unwrap()
}

async fn series_tags(pool: &PgPool, series: i32) -> Vec<i32> {
    sqlx::query_scalar("SELECT tag_id FROM series_tags WHERE series_id = $1 ORDER BY tag_id")
        .bind(series)
        .fetch_all(pool)
        .await
        .unwrap()
}

/// D47: a custom list (served by the fake TMDB's server) with a series in
/// the library, a new one, an excluded one and one TMDB doesn't know; then
/// the list loses the library's series and the clean library tags it.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn import_list_sync_adds_tags_excludes_and_cleans(pool: PgPool) {
    let server_folders = TestFolders::new();
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let fake = show.fake;
    let app = app_with_folders(pool.clone(), Some(tmdb_client(&fake)), &server_folders);
    let (_disk, root) = root_folder(&app).await;
    let new_show = 900_002;
    fake.serve(
        &format!("/tv/{new_show}"),
        json!({
            "id": new_show, "name": "Listed Agents", "original_name": "Listed Agents",
            "status": "Continuing", "first_air_date": "2010-01-01", "original_language": "en",
            "seasons": [{"season_number": 1}],
            "external_ids": {"tvdb_id": 70002, "imdb_id": "tt0000002"}
        }),
    );
    fake.serve(
        "/find/70002",
        json!({"tv_results": [{"id": new_show, "name": "Listed Agents"}]}),
    );
    fake.serve("/find/79999", json!({"tv_results": []}));
    let excluded = send(
        &app,
        "POST",
        "/api/v5/importlistexclusion",
        Some(json!({"title": "Excluded Agents", "tmdbId": 900_003})),
    )
    .await;
    assert_eq!(excluded.status, StatusCode::CREATED, "{}", excluded.body);
    let all_items = json!([
        {"title": "Possible Agents", "tvdbId": 70001},
        {"title": "Listed Agents", "tvdbId": 70002},
        {"title": "Excluded Agents", "tmdbId": 900_003},
        {"title": "Unknown Agents", "tvdbId": 79999}
    ]);
    fake.serve("/mylist", all_items);
    let tag: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ('listed') RETURNING id")
        .fetch_one(&pool)
        .await
        .unwrap();
    let gone: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ('gone') RETURNING id")
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut list = json!({
        "name": "Mine", "implementation": "CustomImport", "configContract": "CustomSettings",
        "enableAutomaticAdd": true, "searchForMissingEpisodes": false, "shouldMonitor": "all",
        "monitorNewItems": "all", "rootFolderPath": root, "qualityProfileId": 1,
        "seriesType": "standard", "seasonFolder": true, "tagExisting": "sync", "tags": [tag],
        "fields": [{"name": "baseUrl", "value": format!("{}/mylist", fake.base_url)}]
    });
    let created = send(
        &app,
        "POST",
        "/api/v5/importlist?skipTesting=true",
        Some(list.clone()),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let list_id = created.body["id"].as_i64().unwrap();
    list["id"] = json!(list_id);
    let on_add: Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'ImportListSync' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        on_add,
        json!({"definitionId": list_id}),
        "a new list syncs now"
    );

    // The settings: disabled by default; keepAndTag needs a tag.
    let settings = send(&app, "GET", "/api/v5/settings/importlist", None).await;
    spec.check(
        "get",
        "/api/v5/settings/importlist",
        settings.status,
        &settings.body,
    );
    assert_eq!(
        settings.body,
        json!({"id": 1, "listSyncLevel": "disabled", "listSyncTag": 0})
    );
    let by_id = send(&app, "GET", "/api/v5/settings/importlist/3", None).await;
    spec.check(
        "get",
        "/api/v5/settings/importlist/{id}",
        by_id.status,
        &by_id.body,
    );
    assert_eq!(by_id.body["id"], 3, "upstream answers with the id asked");
    let no_tag = send(
        &app,
        "PUT",
        "/api/v5/settings/importlist/1",
        Some(json!({"id": 1, "listSyncLevel": "keepAndTag", "listSyncTag": 0})),
    )
    .await;
    assert_eq!(no_tag.status, StatusCode::BAD_REQUEST);
    assert_eq!(no_tag.body[0]["propertyName"], "ListSyncTag");
    assert_eq!(no_tag.body[0]["errorMessage"], "Tag must be specified");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/importlist/1",
        Some(json!({"id": 1, "listSyncLevel": "KEEPANDTAG", "listSyncTag": gone})),
    )
    .await;
    spec.check(
        "put",
        "/api/v5/settings/importlist/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    assert_eq!(saved.body["listSyncLevel"], "keepAndTag");
    assert_eq!(saved.body["listSyncTag"], gone);

    // First sync: one series added with the list's options, the library's
    // series tagged, the excluded and unknown ones left.
    let queued = send(
        &app,
        "POST",
        "/api/v5/command",
        Some(json!({"name": "ImportListSync"})),
    )
    .await;
    assert_eq!(queued.status, StatusCode::CREATED, "{}", queued.body);
    let message = run_list_sync(
        &pool,
        &server_folders,
        &fake,
        queued.body["id"].as_i64().unwrap(),
    )
    .await;
    assert_eq!(
        message,
        "Import List Sync Completed. Items found: 4, Series added: 1"
    );
    let added: (i32, String, bool) =
        sqlx::query_as("SELECT id, path, monitored FROM series WHERE title = 'Listed Agents'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        added.1.starts_with(&root),
        "added under the list's root folder: {}",
        added.1
    );
    assert!(added.2, "monitored as the list says");
    assert_eq!(series_tags(&pool, added.0).await, [tag]);
    assert_eq!(series_tags(&pool, show.series).await, [tag]);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM series")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 2, "the excluded and unknown items were not added");
    let refresh: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commands WHERE name = 'RefreshSeries' AND body->'seriesIds' = $1",
    )
    .bind(json!([added.0]))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(refresh, 1, "the added series is refreshed");

    // Within the custom list's six hours, a scheduled sync doesn't fetch it.
    let again = send(
        &app,
        "POST",
        "/api/v5/command",
        Some(json!({"name": "ImportListSync"})),
    )
    .await;
    let message = run_list_sync(
        &pool,
        &server_folders,
        &fake,
        again.body["id"].as_i64().unwrap(),
    )
    .await;
    assert_eq!(
        message,
        "Import List Sync Completed. Items found: 0, Series added: 0"
    );

    // The list drops the library's series; changing the list queues a sync
    // of it alone, now.
    fake.serve(
        "/mylist",
        json!([
            {"title": "Listed Agents", "tvdbId": 70002},
            {"title": "Unknown Agents", "tvdbId": 79999}
        ]),
    );
    list["name"] = json!("Mine, renamed");
    let updated = send(
        &app,
        "PUT",
        &format!("/api/v5/importlist/{list_id}?skipTesting=true"),
        Some(list.clone()),
    )
    .await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    // The change's sync is the one queued when the list was added, still
    // waiting: an identical queued command is reused.
    let queued_id: i32 = sqlx::query_scalar(
        "SELECT id FROM commands WHERE name = 'ImportListSync' AND body = $1 AND status = 'queued'",
    )
    .bind(json!({"definitionId": list_id}))
    .fetch_one(&pool)
    .await
    .unwrap();
    let message = run_list_sync(&pool, &server_folders, &fake, queued_id.into()).await;
    assert_eq!(
        message,
        "Import List Sync Completed. Items found: 2, Series added: 0"
    );
    let unknown_asked = fake
        .seen()
        .iter()
        .filter(|seen| seen.path == "/find/79999")
        .count();
    assert_eq!(unknown_asked, 1, "TMDB's miss is kept with the items");
    assert_eq!(
        series_tags(&pool, show.series).await,
        [gone],
        "the sync tag left and the clean library tagged it"
    );
    assert_eq!(series_tags(&pool, added.0).await, [tag]);
    let pending: bool = sqlx::query_scalar(
        "SELECT has_removed_item_since_last_clean FROM import_list_status WHERE import_list_id = $1",
    )
    .bind(list_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!pending, "the clean marks the lists cleaned");

    // A failing list backs off and keeps its items.
    fake.fail_next(&[StatusCode::INTERNAL_SERVER_ERROR]);
    let message = run_list_sync(&pool, &server_folders, &fake, queued_id.into()).await;
    assert_eq!(
        message,
        "Import List Sync Completed. Items found: 0, Series added: 0"
    );
    let (level, kept): (i32, i64) = sqlx::query_as(
        "SELECT escalation_level, (SELECT count(*) FROM import_list_items WHERE import_list_id = $1)
         FROM import_list_status WHERE import_list_id = $1",
    )
    .bind(list_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((level, kept), (1, 2));
}

/// D47: two lists holding the same series each give their tags, to a
/// series added by the sync and to one already in the library; TMDB is
/// asked once for an item both lists hold.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn import_lists_holding_the_same_series_each_tag_it(pool: PgPool) {
    let server_folders = TestFolders::new();
    let show = library_with_show(&pool).await;
    let fake = show.fake;
    let app = app_with_folders(pool.clone(), Some(tmdb_client(&fake)), &server_folders);
    let (_disk, root) = root_folder(&app).await;
    let new_show = 900_002;
    fake.serve(
        &format!("/tv/{new_show}"),
        json!({
            "id": new_show, "name": "Listed Agents", "original_name": "Listed Agents",
            "status": "Continuing", "first_air_date": "2010-01-01", "original_language": "en",
            "seasons": [{"season_number": 1}],
            "external_ids": {"tvdb_id": 70002}
        }),
    );
    fake.serve(
        "/find/70002",
        json!({"tv_results": [{"id": new_show, "name": "Listed Agents"}]}),
    );
    let both = json!([
        {"title": "Possible Agents", "tvdbId": 70001},
        {"title": "Listed Agents", "tvdbId": 70002}
    ]);
    fake.serve("/one", both.clone());
    fake.serve("/two", both);
    let mut tags = Vec::new();
    for (label, path) in [("one", "/one"), ("two", "/two")] {
        let tag: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ($1) RETURNING id")
            .bind(label)
            .fetch_one(&pool)
            .await
            .unwrap();
        tags.push(tag);
        let created = send(
            &app,
            "POST",
            "/api/v5/importlist?skipTesting=true",
            Some(json!({
                "name": label, "implementation": "CustomImport", "configContract": "CustomSettings",
                "enableAutomaticAdd": true, "shouldMonitor": "all", "monitorNewItems": "all",
                "rootFolderPath": root, "qualityProfileId": 1, "seriesType": "standard",
                "seasonFolder": true, "tagExisting": "add", "tags": [tag],
                "fields": [{"name": "baseUrl", "value": format!("{}{path}", fake.base_url)}]
            })),
        )
        .await;
        assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    }
    let queued = send(
        &app,
        "POST",
        "/api/v5/command",
        Some(json!({"name": "ImportListSync"})),
    )
    .await;
    let message = run_list_sync(
        &pool,
        &server_folders,
        &fake,
        queued.body["id"].as_i64().unwrap(),
    )
    .await;
    assert_eq!(
        message,
        "Import List Sync Completed. Items found: 4, Series added: 1"
    );
    let added: i32 = sqlx::query_scalar("SELECT id FROM series WHERE title = 'Listed Agents'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(series_tags(&pool, added).await, tags);
    assert_eq!(series_tags(&pool, show.series).await, tags);
    let asked = fake
        .seen()
        .iter()
        .filter(|seen| seen.path == "/find/70002")
        .count();
    assert_eq!(asked, 1, "one TMDB lookup for the item both lists hold");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn import_list_exclusions_are_paged_validated_and_added_on_delete(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool.clone());
    let path = "/api/v5/importlistexclusion";
    let empty = send(&app, "POST", path, Some(json!({"title": ""}))).await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
    let messages: Vec<&str> = empty
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorMessage"].as_str().unwrap())
        .collect();
    assert_eq!(
        messages,
        ["'Tvdb Id' must not be empty.", "'Title' must not be empty."]
    );

    let by_tvdb = send(
        &app,
        "POST",
        path,
        Some(json!({"tvdbId": 81189, "title": "Breaking Bad"})),
    )
    .await;
    assert_eq!(by_tvdb.status, StatusCode::CREATED, "{}", by_tvdb.body);
    spec.check("post", path, by_tvdb.status, &by_tvdb.body);
    let by_tmdb = send(
        &app,
        "POST",
        path,
        Some(json!({"tmdbId": 1399, "title": "Game of Thrones"})),
    )
    .await;
    assert_eq!(by_tmdb.status, StatusCode::CREATED);
    assert_eq!(by_tmdb.body["tvdbId"], 0);
    let again = send(
        &app,
        "POST",
        path,
        Some(json!({"tvdbId": 81189, "title": "Again"})),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        again.body[0]["errorMessage"],
        "This exclusion has already been added."
    );

    // Newest first unless asked.
    let page = send(&app, "GET", path, None).await;
    spec.check("get", path, page.status, &page.body);
    assert_eq!(page.body["totalRecords"], 2);
    assert_eq!(page.body["records"][0]["title"], "Game of Thrones");
    let by_title = send(
        &app,
        "GET",
        &format!("{path}?sortKey=title&sortDirection=ascending&pageSize=1"),
        None,
    )
    .await;
    assert_eq!(by_title.body["records"][0]["title"], "Breaking Bad");
    assert_eq!(by_title.body["records"].as_array().unwrap().len(), 1);

    let id = by_tvdb.body["id"].as_i64().unwrap();
    let one = format!("{path}/{id}");
    let updated = send(
        &app,
        "PUT",
        &one,
        Some(json!({"tvdbId": 81189, "tmdbId": 1396, "title": "Breaking Bad (2008)"})),
    )
    .await;
    assert_eq!(updated.status, StatusCode::ACCEPTED);
    spec.check(
        "put",
        "/api/v5/importlistexclusion/{id}",
        updated.status,
        &updated.body,
    );
    let fetched = send(&app, "GET", &one, None).await;
    spec.check(
        "get",
        "/api/v5/importlistexclusion/{id}",
        fetched.status,
        &fetched.body,
    );
    assert_eq!(fetched.body["tmdbId"], 1396);
    assert_eq!(
        send(&app, "GET", &format!("{path}/999"), None).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(&app, "DELETE", &one, None).await.status,
        StatusCode::NO_CONTENT
    );
    let bulk = send(
        &app,
        "DELETE",
        &format!("{path}/bulk"),
        Some(json!({"ids": [by_tmdb.body["id"]]})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::NO_CONTENT);
    assert_eq!(send(&app, "GET", path, None).await.body["totalRecords"], 0);

    // Deleting a series can exclude it, by its ids and title.
    let library = library_with_show(&pool).await;
    let deleted = send(
        &app,
        "DELETE",
        &format!(
            "/api/v5/series/{}?addImportListExclusion=true",
            library.series
        ),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let page = send(&app, "GET", path, None).await;
    assert_eq!(page.body["records"][0]["tmdbId"], SHOW);
    assert_eq!(page.body["records"][0]["title"], "Possible Agents");
}
