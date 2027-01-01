//! The movie pages: a movie added, viewed, edited and deleted,
//! discovery, the calendar and wanted pages, collections, and a movie's
//! file.

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use denkeeper_db::sqlx::PgPool;
use denkeeper_fakes::indexer::FakeIndexer;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_server::ui::ui_state::UiState;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::{MOVIE, command, tmdb_client};
use denkeeper_test_support::html;
use denkeeper_test_support::page::sign_in;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::{api_json, api_post, app_with_tmdb, setup, signed_in, test_app};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_is_added_viewed_edited_and_deleted_through_the_pages(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    fake.serve(
        &format!("/movie/{MOVIE}"),
        json!({"id": MOVIE, "imdb_id": "tt9100010", "title": "Possible Heist",
               "release_date": "2021-03-05", "runtime": 118, "overview": "One last job.",
               "poster_path": "/poster.jpg", "genres": [{"id": 80, "name": "Crime"}],
               "release_dates": {"results": [{"iso_3166_1": "US", "release_dates": [
                   {"type": 3, "release_date": "2021-03-05T00:00:00.000Z", "certification": "PG-13"}]}]}}),
    );
    fake.serve(
        "/search/movie",
        json!({"results": [{"id": MOVIE, "title": "Possible Heist", "release_date": "2021-03-05",
                            "poster_path": "/poster.jpg"}]}),
    );
    let app = app_with_tmdb(&pool, "", Some(tmdb_client(&fake)));
    let cookie = sign_in(&app, false).await;

    // Movies sits under Series in the sidebar.
    let index = signed_in(&app, "GET", "/movies", &cookie, None).await;
    assert_eq!(index.status, StatusCode::OK, "{}", index.body);
    assert!(index.body.contains("No movies yet"), "{}", index.body);
    let series_at = index.body.find(r#"href="/series""#).unwrap();
    let movies_at = index.body.find(r#"href="/movies""#).unwrap();
    let calendar_at = index.body.find(r#"href="/calendar""#).unwrap();
    assert!(
        series_at < movies_at && movies_at < calendar_at,
        "Series, Movies, Calendar"
    );

    // Media Management's Movies tab holds the movie root folders (D269).
    let settings = signed_in(&app, "GET", "/settings/mediamanagement", &cookie, None).await;
    assert!(
        html::has_link(&settings.body, "/settings/movies"),
        "{}",
        settings.body
    );
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    let added_root = signed_in(
        &app,
        "POST",
        "/settings/movies/rootfolder",
        &cookie,
        Some(&format!("path={}", root.replace('/', "%2F"))),
    )
    .await;
    assert_eq!(
        added_root.location.as_deref(),
        Some("/settings/movies?notice=added")
    );
    let settings = signed_in(&app, "GET", "/settings/movies", &cookie, None).await;
    assert!(settings.body.contains(&root), "{}", settings.body);
    let profiles = signed_in(&app, "GET", "/settings/movies/profiles", &cookie, None).await;
    assert!(profiles.body.contains("HD-1080p"), "the movie profiles");
    let shows = signed_in(
        &app,
        "GET",
        "/settings/mediamanagement/series",
        &cookie,
        None,
    )
    .await;
    assert!(!shows.body.contains(&root), "not a series root folder");

    // Look up, then add.
    let page = signed_in(
        &app,
        "GET",
        "/movies/add?term=possible+heist",
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("Possible Heist"), "{}", page.body);
    assert!(
        html::selected_option(&page.body, "qualityProfileId")
            .is_some_and(|(_, label)| label == "HD-1080p"),
        "Radarr's starting profile"
    );
    let form = format!(
        "term=possible&tmdbId={MOVIE}&title=Possible+Heist&rootFolderPath={}&qualityProfileId=4&minimumAvailability=released&monitored=on",
        root.replace('/', "%2F")
    );
    let added = signed_in(&app, "POST", "/movies/add", &cookie, Some(&form)).await;
    assert_eq!(added.status, StatusCode::SEE_OTHER, "{}", added.body);
    let slug = format!("possible-heist-{MOVIE}");
    assert_eq!(added.location, Some(format!("/movies/{slug}?notice=added")));
    let twice = signed_in(&app, "POST", "/movies/add", &cookie, Some(&form)).await;
    assert_eq!(twice.status, StatusCode::BAD_REQUEST);
    assert!(
        twice.body.contains("Already in your library"),
        "the result now links to the library: {}",
        twice.body
    );

    let details = signed_in(
        &app,
        "GET",
        &format!("/movies/{slug}?notice=added"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(details.status, StatusCode::OK);
    assert!(
        details.body.contains("Movie added."),
        "the details page confirms the add: {}",
        details.body
    );
    assert!(
        details.body.contains("PG-13"),
        "the details page shows the certification from TMDB: {}",
        details.body
    );
    assert!(
        details
            .body
            .contains(&format!("{root}/Possible Heist (2021)")),
        "the details page shows the movie folder under the root: {}",
        details.body
    );
    let index = signed_in(&app, "GET", "/movies", &cookie, None).await;
    assert!(
        index.body.contains("Possible Heist"),
        "the movie list shows the added movie: {}",
        index.body
    );
    assert!(
        index.body.contains("HD-1080p"),
        "the movie list shows the movie's quality profile: {}",
        index.body
    );
    assert!(
        index.body.contains(r#"class="episode-state "#)
            && !index.body.contains(r#"episode-state downloaded"#),
        "the index shows the movie has no file: {}",
        index.body
    );

    // Monitoring, refresh, edit.
    let toggled = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/monitor"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(toggled.status, StatusCode::SEE_OTHER, "{}", toggled.body);
    assert_eq!(api_json(&app, "/api/v3/movie").await[0]["monitored"], false);
    let refreshed = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/command"),
        &cookie,
        Some("name=RefreshMovie"),
    )
    .await;
    assert_eq!(
        refreshed.location,
        Some(format!("/movies/{slug}?notice=RefreshMovie"))
    );
    // The page's simple buttons act in place (D250): the monitor toggle
    // swaps the header, the commands only the messages.
    let page = signed_in(&app, "GET", &format!("/movies/{slug}"), &cookie, None).await;
    let header = crate::inline_region(&page.body, "section", "movie-header")
        .unwrap_or_else(|| panic!("the header is a region: {}", page.body));
    assert_eq!(
        crate::inline_of(header, "Monitor movie").as_deref(),
        Some("")
    );
    for label in ["Refresh", "Rescan", "Search", "Rename"] {
        assert_eq!(
            crate::inline_of(&page.body, label).as_deref(),
            Some("messages"),
            "{label}: {}",
            page.body
        );
    }
    assert!(
        page.body.contains("<div data-inline-messages>"),
        "the messages swapped with the header: {}",
        page.body
    );
    let edit = signed_in(&app, "GET", &format!("/movies/{slug}/edit"), &cookie, None).await;
    assert!(
        edit.body.contains("Minimum Availability"),
        "the edit form offers minimum availability: {}",
        edit.body
    );
    let saved = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/edit"),
        &cookie,
        Some(&format!(
            "monitored=on&minimumAvailability=announced&qualityProfileId=5&path={}",
            format!("{root}/Possible Heist (2021)")
                .replace('/', "%2F")
                .replace(' ', "+")
        )),
    )
    .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    let movie = api_json(&app, "/api/v3/movie").await;
    assert_eq!(movie[0]["minimumAvailability"], "announced");
    assert_eq!(movie[0]["qualityProfileId"], 5);
    assert_eq!(movie[0]["monitored"], true);

    // The title it goes by, chosen among its others (D191).
    assert!(
        !edit.body.contains(r#"name="title""#),
        "only TMDB's title yet"
    );
    sqlx::query(
        "INSERT INTO movie_alternative_titles (movie_id, title, clean_title) \
         SELECT id, 'Le Casse Possible', 'lecassepossible' FROM movies",
    )
    .execute(&pool)
    .await
    .unwrap();
    let edit = signed_in(&app, "GET", &format!("/movies/{slug}/edit"), &cookie, None).await;
    assert!(
        html::option(&edit.body, "title", "Le Casse Possible")
            .is_some_and(|choice| !choice.selected)
            && edit.body.contains("Possible Heist (TMDB)"),
        "{}",
        edit.body
    );
    let form = |title: &str| {
        format!(
            "title={title}&monitored=on&minimumAvailability=announced&qualityProfileId=5&path={}",
            format!("{root}/Possible Heist (2021)")
                .replace('/', "%2F")
                .replace(' ', "+")
        )
    };
    let refused = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/edit"),
        &cookie,
        Some(&form("Nope")),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused.body.contains("one of this movie&#39;s titles"),
        "{}",
        refused.body
    );
    // A refused title refuses the whole form: the other fields stay too.
    let refused = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/edit"),
        &cookie,
        Some(&format!(
            "title=Nope&minimumAvailability=inCinemas&qualityProfileId=5&path={}",
            format!("{root}/Possible Heist (2021)")
                .replace('/', "%2F")
                .replace(' ', "+")
        )),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    let movie = api_json(&app, "/api/v3/movie").await;
    assert_eq!(
        (&movie[0]["minimumAvailability"], &movie[0]["monitored"]),
        (&json!("announced"), &json!(true)),
        "nothing of the refused edit saved: {movie}"
    );
    let chosen = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/edit"),
        &cookie,
        Some(&form("Le+Casse+Possible")),
    )
    .await;
    assert_eq!(chosen.status, StatusCode::SEE_OTHER, "{}", chosen.body);
    assert_eq!(
        api_json(&app, "/api/v3/movie").await[0]["title"],
        "Le Casse Possible"
    );
    let edit = signed_in(&app, "GET", &format!("/movies/{slug}/edit"), &cookie, None).await;
    assert_eq!(
        html::selected_option(&edit.body, "title")
            .map(|(value, _)| value)
            .as_deref(),
        Some("Le Casse Possible"),
        "{}",
        edit.body
    );
    let cleared = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/edit"),
        &cookie,
        Some(&form("")),
    )
    .await;
    assert_eq!(cleared.status, StatusCode::SEE_OTHER, "{}", cleared.body);
    assert_eq!(
        api_json(&app, "/api/v3/movie").await[0]["title"],
        "Possible Heist"
    );

    // Interactive search, with no movie indexers to ask.
    let search = signed_in(
        &app,
        "GET",
        &format!("/movies/{slug}/search?run=1"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(search.status, StatusCode::OK, "{}", search.body);
    assert!(
        search.body.contains("Interactive Search: Possible Heist"),
        "the search page names the movie it searches for: {}",
        search.body
    );
    assert!(
        search.body.contains("Possible Heist (2021)"),
        "the search page shows the movie's title and year: {}",
        search.body
    );
    assert!(
        search.body.contains("No indexers to search"),
        "with no indexers the search page says so: {}",
        search.body
    );
    assert!(
        search.body.contains("Back to Movie"),
        "the search page links back to the movie: {}",
        search.body
    );
    let stale = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/search/grab"),
        &cookie,
        Some("guid=gone&indexerId=1"),
    )
    .await;
    assert_eq!(stale.status, StatusCode::BAD_REQUEST);
    assert!(stale.body.contains("try searching again"), "{}", stale.body);

    // A release blocklisted from the results (D191).
    let indexer = FakeIndexer::start().await;
    indexer.with(|state| {
        state.feed = format!(
            r#"<rss version="2.0" xmlns:torznab="http://torznab.com/schemas/2015/feed"><channel><item><title>Possible.Heist.2021.1080p.WEB-DL-GRP</title><guid>heist</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="{}/download/heist.torrent" length="1073741824" type="application/x-bittorrent"/>
<torznab:attr name="seeders" value="9"/><torznab:attr name="tmdbid" value="{MOVIE}"/></item></channel></rss>"#,
            indexer.base_url()
        );
    });
    let (status, created) = api_post(
        &app,
        "/api/v3/indexer?skipTesting=true",
        &json!({
            "name": "Fake movie tracker", "implementation": "Torznab", "configContract": "TorznabSettings",
            "enableRss": true, "enableAutomaticSearch": true, "enableInteractiveSearch": true,
            "priority": 25, "downloadClientId": 0, "tags": [],
            "fields": [{"name": "baseUrl", "value": indexer.base_url()}, {"name": "apiPath", "value": "/api"},
                       {"name": "apiKey", "value": "key"}, {"name": "categories", "value": [2000]}]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let search = signed_in(
        &app,
        "GET",
        &format!("/movies/{slug}/search?results=1"),
        &cookie,
        None,
    )
    .await;
    assert!(
        search.body.contains("Possible.Heist.2021.1080p.WEB-DL-GRP")
            && search
                .body
                .contains(&format!("/movies/{slug}/search/blocklist")),
        "{}",
        search.body
    );
    let blocked = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/search/blocklist"),
        &cookie,
        Some(&format!("guid=heist&indexerId={}", created["id"])),
    )
    .await;
    assert_eq!(
        blocked.location.as_deref(),
        Some(format!("/movies/{slug}?notice=blocklisted").as_str()),
        "{}",
        blocked.body
    );
    let blocklist = api_json(&app, "/api/v3/blocklist?page=1&pageSize=10").await;
    assert_eq!(
        blocklist["records"][0]["sourceTitle"], "Possible.Heist.2021.1080p.WEB-DL-GRP",
        "{blocklist}"
    );
    assert_eq!(blocklist["records"][0]["indexer"], "Fake movie tracker");
    let search = signed_in(
        &app,
        "GET",
        &format!("/movies/{slug}/search?results=1"),
        &cookie,
        None,
    )
    .await;
    assert!(
        search.body.contains("Release is blocklisted"),
        "{}",
        search.body
    );
    let shown = signed_in(
        &app,
        "GET",
        &format!("/movies/{slug}?notice=blocklisted"),
        &cookie,
        None,
    )
    .await;
    assert!(shown.body.contains("Release blocklisted"), "{}", shown.body);
    // The rest of the test searches with no indexer.
    let request = Request::delete(format!("/api/v3/indexer/{}", created["id"]))
        .header("X-Api-Key", "k".repeat(32))
        .body(Body::empty())
        .unwrap();
    let removed = app.clone().oneshot(request).await.unwrap();
    assert_eq!(removed.status(), StatusCode::OK);

    // Versions (D186): added, refused when the name is taken or bad,
    // changed and removed; the Radarr API never shows them.
    let profile = api_json(&app, "/api/v3/qualityprofile").await[0]["id"].clone();
    let add_version = |form: String| {
        let (app, cookie, slug) = (app.clone(), cookie.clone(), slug.clone());
        async move {
            signed_in(
                &app,
                "POST",
                &format!("/movies/{slug}/versions"),
                &cookie,
                Some(&form),
            )
            .await
        }
    };
    let added = add_version(format!(
        "name=2160p&qualityProfileId={profile}&monitored=on"
    ))
    .await;
    assert_eq!(
        added.location.as_deref(),
        Some(format!("/movies/{slug}?notice=versionAdded").as_str())
    );
    let taken = add_version(format!("name=2160P&qualityProfileId={profile}")).await;
    assert_eq!(taken.status, StatusCode::BAD_REQUEST);
    assert!(
        taken.body.contains("already has a version"),
        "{}",
        taken.body
    );
    let bad = add_version(format!("name=a%2Fb&qualityProfileId={profile}")).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert!(bad.body.contains("1 to 32 letters"), "{}", bad.body);
    // D192: a quality's title could end a main file's name, as a
    // series version's.
    let quality_named = add_version(format!("name=webdl-1080p&qualityProfileId={profile}")).await;
    assert_eq!(quality_named.status, StatusCode::BAD_REQUEST);
    assert!(
        quality_named.body.contains("named as a quality"),
        "{}",
        quality_named.body
    );
    let page = signed_in(&app, "GET", &format!("/movies/{slug}"), &cookie, None).await;
    assert!(
        html::has_cell(&page.body, "2160p")
            && html::has_text(&page.body, "span", "episode-state missing", "Missing"),
        "{}",
        page.body
    );
    let version: i32 = denkeeper_db::sqlx::query_scalar("SELECT id FROM movie_versions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        page.body
            .contains(&format!("/movies/{slug}/versions/{version}/delete")),
        "the movie page offers to delete the version: {}",
        page.body
    );
    let renamed_as_quality = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/versions/{version}"),
        &cookie,
        Some(&format!("name=Remux-2160p&qualityProfileId={profile}")),
    )
    .await;
    assert_eq!(renamed_as_quality.status, StatusCode::BAD_REQUEST);
    assert!(
        renamed_as_quality.body.contains("named as a quality"),
        "{}",
        renamed_as_quality.body
    );
    let saved = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/versions/{version}"),
        &cookie,
        Some(&format!("name=4K+HDR&qualityProfileId={profile}")),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some(format!("/movies/{slug}?notice=versionSaved").as_str())
    );
    let page = signed_in(&app, "GET", &format!("/movies/{slug}"), &cookie, None).await;
    assert!(
        page.body.contains("4K HDR") && page.body.contains("Unmonitored"),
        "{}",
        page.body
    );
    let listed = api_json(&app, "/api/v3/movie").await;
    assert!(!listed.to_string().contains("4K HDR"), "{listed}");
    // The version's file: shown, and deleted to the recycle bin.
    let movie_id: i32 = listed[0]["id"].as_i64().unwrap().try_into().unwrap();
    let movie_folder = std::path::PathBuf::from(listed[0]["path"].as_str().unwrap());
    std::fs::create_dir_all(&movie_folder).unwrap();
    let version_file = movie_folder.join("Possible Heist (2021) - 4K HDR.mkv");
    std::fs::write(&version_file, vec![1_u8; 4096]).unwrap();
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::movies::insert_movie_version_file(
        &mut connection,
        version,
        &denkeeper_db::movies::NewMovieFile {
            movie_id,
            relative_path: "Possible Heist (2021) - 4K HDR.mkv".to_owned(),
            size: 4096,
            scene_name: None,
            release_group: None,
            edition: None,
            original_file_path: None,
            indexer_flags: 0,
            indexer: None,
            quality_id: 19,
            revision_version: 1,
            revision_real: 0,
            revision_is_repack: false,
            languages: vec![1],
            media_info: None,
        },
    )
    .await
    .unwrap();
    drop(connection);
    let page = signed_in(&app, "GET", &format!("/movies/{slug}"), &cookie, None).await;
    assert!(
        page.body.contains("Possible Heist (2021) - 4K HDR.mkv")
            && page.body.contains("4 KiB")
            && page
                .body
                .contains(&format!("/versions/{version}/file/delete")),
        "{}",
        page.body
    );
    // A new name renames the version's file with it (D192), and back.
    for (name, form) in [("4K DV", "4K+DV"), ("4K HDR", "4K+HDR")] {
        let renamed = signed_in(
            &app,
            "POST",
            &format!("/movies/{slug}/versions/{version}"),
            &cookie,
            Some(&format!("name={form}&qualityProfileId={profile}")),
        )
        .await;
        assert_eq!(
            renamed.location.as_deref(),
            Some(format!("/movies/{slug}?notice=versionSaved").as_str()),
            "{}",
            renamed.body
        );
        let relative = format!("Possible Heist (2021) - {name}.mkv");
        assert!(movie_folder.join(&relative).exists(), "{relative}");
        let recorded = denkeeper_db::movies::movie_version_files(&pool, &[movie_id])
            .await
            .unwrap();
        assert_eq!(recorded[0].file.relative_path, relative);
    }
    assert!(
        !movie_folder
            .join("Possible Heist (2021) - 4K DV.mkv")
            .exists(),
        "renaming back leaves no file under the old name"
    );
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/versions/{version}/file/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some(format!("/movies/{slug}?notice=fileDeleted").as_str()),
        "{}",
        deleted.body
    );
    assert!(
        !version_file.exists(),
        "deleting the version's file removes it from disk"
    );
    assert!(
        denkeeper_db::movies::movie_version_files(&pool, &[movie_id])
            .await
            .unwrap()
            .is_empty(),
        "deleting the version's file removes its record"
    );
    let search = signed_in(
        &app,
        "GET",
        &format!("/movies/{slug}/versions/{version}/search?run=1"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(search.status, StatusCode::OK, "{}", search.body);
    assert!(
        search.body.contains("version 4K HDR") && search.body.contains("No indexers to search"),
        "{}",
        search.body
    );
    let stale = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/versions/{version}/search/grab"),
        &cookie,
        Some("guid=gone&indexerId=1"),
    )
    .await;
    assert_eq!(stale.status, StatusCode::BAD_REQUEST);
    assert!(stale.body.contains("try searching again"), "{}", stale.body);
    let automatic = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/versions/{version}/search"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        automatic.location.as_deref(),
        Some(format!("/movies/{slug}?notice=MoviesSearch").as_str()),
        "{}",
        automatic.body
    );
    let queued: serde_json::Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'MovieVersionsSearch' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(queued["versionIds"], serde_json::json!([version]));
    let unknown = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/versions/{}/search", version + 1),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    let missing = signed_in(
        &app,
        "GET",
        &format!("/movies/{slug}/versions/{}/search", version + 1),
        &cookie,
        None,
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let removed = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/versions/{version}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some(format!("/movies/{slug}?notice=versionDeleted").as_str())
    );
    let left: i64 = denkeeper_db::sqlx::query_scalar("SELECT count(*) FROM movie_versions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);

    // The list's filter, sorting and select mode.
    let id = api_json(&app, "/api/v3/movie").await[0]["id"].clone();
    let downloaded = signed_in(&app, "GET", "/movies?filter=downloaded", &cookie, None).await;
    assert!(
        downloaded.body.contains("No movies match the filter")
            && downloaded.body.contains("Filter: Downloaded")
            && !downloaded.body.contains(r#"href="/movies/possible-heist"#),
        "{}",
        downloaded.body
    );
    // Custom filters with OR (D189), the movies' own.
    let filters = signed_in(&app, "GET", "/movies/filters", &cookie, None).await;
    assert!(
        filters.body.contains("No custom filters yet") && filters.body.contains("Back to Movies"),
        "{}",
        filters.body
    );
    let form = signed_in(&app, "GET", "/movies/filters/new", &cookie, None).await;
    assert!(
        html::option(&form.body, "key_0", "imdbRating")
            .is_some_and(|choice| !choice.selected && choice.label == "IMDb Rating"),
        "Radarr's fields: {}",
        form.body
    );
    let nope = signed_in(
        &app,
        "POST",
        "/movies/filters/save",
        &cookie,
        Some("id=0&label=Nope&key_0=title&type_0=contains&value_0=zzz&action=save"),
    )
    .await;
    let nope_page = nope.location.clone().unwrap();
    let shown = signed_in(&app, "GET", &nope_page, &cookie, None).await;
    assert!(
        shown.body.contains("Filter: Nope") && shown.body.contains("No movies match the filter"),
        "{}",
        shown.body
    );
    let either = signed_in(
        &app,
        "POST",
        "/movies/filters/save",
        &cookie,
        Some(
            "id=0&label=Either&key_0=title&type_0=contains&value_0=zzz\
             &join_1=or&key_1=year&type_1=greaterThan&value_1=1900&action=save",
        ),
    )
    .await;
    let shown = signed_in(&app, "GET", &either.location.unwrap(), &cookie, None).await;
    assert!(
        shown.body.contains("Filter: Either")
            && shown.body.contains(r#"href="/movies/possible-heist"#),
        "either group: {}",
        shown.body
    );
    assert!(shown.body.contains(">Nope</a>"), "saved ones in the menu");
    let saved = api_json(&app, "/api/v3/customfilter").await;
    assert_eq!(saved[1]["type"], "movieIndex");
    assert_eq!(saved[1]["filters"][1]["group"], 1);
    let series_filters = signed_in(&app, "GET", "/series/filters", &cookie, None).await;
    assert!(
        series_filters.body.contains("No custom filters yet"),
        "the series' list keeps its own"
    );

    let sorted = signed_in(&app, "GET", "/movies?sort=year&dir=desc", &cookie, None).await;
    assert!(
        sorted.body.contains("Possible Heist")
            && sorted
                .body
                .contains(r#"href="/movies?sort=year">Year <span aria-hidden="true">"#),
        "the year heading sorts the other way next: {}",
        sorted.body
    );
    // The Posters view (D252): picked from the View menu, it is kept for
    // the next visit, the page's links keep it, and Table goes back.
    let table = signed_in(&app, "GET", "/movies", &cookie, None).await;
    assert!(
        html::has_link(&table.body, "/movies?view=posters")
            && table.body.contains("movie-table")
            && !table.body.contains("poster-card"),
        "the table is the default, with a Posters choice: {}",
        table.body
    );
    let posters = signed_in(&app, "GET", "/movies?view=posters", &cookie, None).await;
    assert!(
        posters.body.contains("poster-card")
            && posters.body.contains("Possible Heist")
            && !posters.body.contains("movie-table"),
        "the movies as posters: {}",
        posters.body
    );
    let kept = posters
        .set_cookie
        .iter()
        .find(|value| value.starts_with("denkeeper-movie-index-view="))
        .and_then(|value| value.split(';').next())
        .map(str::to_owned);
    assert_eq!(
        kept.as_deref(),
        Some("denkeeper-movie-index-view=posters"),
        "the choice is kept"
    );
    let kept = kept.unwrap_or_default();
    let again = signed_in(&app, "GET", "/movies", &format!("{cookie}; {kept}"), None).await;
    assert!(
        again.body.contains("poster-card")
            && html::has_link(&again.body, "/movies?sort=year&view=posters")
            && html::has_link(&again.body, "/movies?view=table"),
        "the kept view, its links keeping it, and the way back: {}",
        again.body
    );
    assert!(again.set_cookie.is_empty(), "nothing new to keep");
    let back = signed_in(
        &app,
        "GET",
        "/movies?view=table",
        &format!("{cookie}; {kept}"),
        None,
    )
    .await;
    assert!(
        back.body.contains("movie-table") && !back.body.contains("poster-card"),
        "Table goes back over the kept view: {}",
        back.body
    );
    let selecting = signed_in(&app, "GET", "/movies?select=1", &cookie, None).await;
    assert!(
        html::elements(&selecting.body, "input")
            .iter()
            .any(|input| {
                input.attribute("name") == Some("ids")
                    && input.attribute("value") == Some(id.to_string().as_str())
                    && input.attribute("form") == Some("movie-select")
            }),
        "{}",
        selecting.body
    );
    let none = signed_in(&app, "POST", "/movies/select", &cookie, Some("action=edit")).await;
    assert_eq!(
        none.location.as_deref(),
        Some("/movies?select=1&notice=noneSelected")
    );
    let searched = signed_in(
        &app,
        "POST",
        "/movies/select",
        &cookie,
        Some(&format!("action=search&ids={id}")),
    )
    .await;
    assert_eq!(
        searched.location.as_deref(),
        Some("/movies?select=1&notice=searching")
    );
    let commands = api_json(&app, "/api/v3/command").await;
    let search = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "MoviesSearch")
        .expect("MoviesSearch queued");
    assert_eq!(search["body"]["movieIds"], json!([id]));
    let options = signed_in(
        &app,
        "POST",
        "/movies/select",
        &cookie,
        Some(&format!("action=edit&ids={id}")),
    )
    .await;
    assert!(
        options.body.contains("Edit Selected Movies") && options.body.contains("Possible Heist"),
        "{}",
        options.body
    );
    let edited = signed_in(
        &app,
        "POST",
        "/movies/select/apply",
        &cookie,
        Some(&format!(
            "action=edit&ids={id}&monitored=false&qualityProfileId=&minimumAvailability=inCinemas&rootFolderPath="
        )),
    )
    .await;
    assert_eq!(
        edited.location.as_deref(),
        Some("/movies?select=1&notice=edited")
    );
    let movie = api_json(&app, "/api/v3/movie").await;
    assert_eq!(movie[0]["monitored"], false);
    assert_eq!(movie[0]["minimumAvailability"], "inCinemas");
    let reloaded = signed_in(&app, "GET", "/movies/select/apply", &cookie, None).await;
    assert_eq!(reloaded.location.as_deref(), Some("/movies?select=1"));

    // Rename Files previews each file's new name first (D191).
    let movie_id: i32 = id.as_i64().unwrap().try_into().unwrap();
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::movies::NewMovieFile {
        movie_id,
        relative_path: "odd name.mkv".to_owned(),
        size: 4096,
        scene_name: None,
        release_group: None,
        edition: None,
        original_file_path: None,
        indexer_flags: 0,
        indexer: None,
        quality_id: 7,
        revision_version: 1,
        revision_real: 0,
        revision_is_repack: false,
        languages: vec![1],
        media_info: None,
    }
    .insert(&mut connection)
    .await
    .unwrap();
    drop(connection);
    let mut naming = api_json(&app, "/api/v3/config/naming").await;
    naming["renameMovies"] = json!(true);
    let request = Request::put("/api/v3/config/naming/1")
        .header("X-Api-Key", "k".repeat(32))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(naming.to_string()))
        .unwrap();
    let saved = app.clone().oneshot(request).await.unwrap();
    assert_eq!(saved.status(), StatusCode::ACCEPTED);
    let preview = signed_in(
        &app,
        "POST",
        "/movies/select",
        &cookie,
        Some(&format!("action=rename&ids={id}")),
    )
    .await;
    assert!(
        preview.body.contains("Rename Files")
            && html::has_cell(&preview.body, "odd name.mkv")
            && preview.body.contains("Possible Heist (2021)"),
        "{}",
        preview.body
    );
    let renamed = signed_in(
        &app,
        "POST",
        "/movies/select/apply",
        &cookie,
        Some(&format!("action=rename&ids={id}")),
    )
    .await;
    assert_eq!(
        renamed.location.as_deref(),
        Some("/movies?select=1&notice=renaming")
    );
    let commands = api_json(&app, "/api/v3/command").await;
    let rename = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "RenameMovie")
        .expect("RenameMovie queued");
    assert_eq!(rename["body"]["movieIds"], json!([id]));

    // Delete.
    let confirm = signed_in(
        &app,
        "GET",
        &format!("/movies/{slug}/delete"),
        &cookie,
        None,
    )
    .await;
    assert!(
        confirm.body.contains("Delete Movie Folder"),
        "the delete confirmation offers to delete the movie folder: {}",
        confirm.body
    );
    assert!(
        confirm.body.contains("Add List Exclusion"),
        "the delete confirmation offers to exclude the movie from lists: {}",
        confirm.body
    );
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/delete"),
        &cookie,
        Some("addImportExclusion=on"),
    )
    .await;
    assert_eq!(deleted.location.as_deref(), Some("/movies"));
    assert_eq!(api_json(&app, "/api/v3/movie").await, json!([]));
    let excluded = api_json(&app, "/api/v3/exclusions").await;
    assert_eq!(excluded.as_array().unwrap().len(), 1, "{excluded}");
    let gone = signed_in(&app, "GET", &format!("/movies/{slug}"), &cookie, None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

/// Movies > Discover: TMDB's trending and popular movies filtered and
/// sorted, the selected ones added or excluded (D164).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movies_are_discovered_added_and_excluded_through_the_page(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    fake.serve(
        "/trending/movie/week",
        json!({"results": [
            {"id": 920_030, "title": "Trendy Heist", "release_date": "2024-01-01", "popularity": 50.0},
            {"id": 920_031, "title": "Quiet Heist", "release_date": "2019-05-01", "popularity": 80.0}
        ]}),
    );
    fake.serve(
        "/movie/popular",
        json!({"results": [
            {"id": 920_032, "title": "Popular Heist", "release_date": "2020-02-02", "popularity": 90.0}
        ]}),
    );
    fake.serve(
        "/movie/920030",
        json!({"id": 920_030, "imdb_id": "tt9100030", "title": "Trendy Heist",
               "release_date": "2024-01-01", "runtime": 101}),
    );
    let app = app_with_tmdb(&pool, "", Some(tmdb_client(&fake)));
    let cookie = sign_in(&app, false).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().display().to_string();
    let (status, _) = api_post(&app, "/api/v3/rootfolder", &json!({"path": root})).await;
    assert_eq!(status, StatusCode::CREATED);

    let page = signed_in(&app, "GET", "/movies/discover", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let order: Vec<usize> = ["Popular Heist", "Quiet Heist", "Trendy Heist"]
        .iter()
        .map(|title| {
            page.body
                .find(title)
                .unwrap_or_else(|| panic!("{title}: {}", page.body))
        })
        .collect();
    assert!(order.is_sorted(), "by popularity, descending: {order:?}");
    assert!(
        html::has_link(&page.body, "/movies/discover"),
        "the sidebar"
    );
    let trending = signed_in(
        &app,
        "GET",
        "/movies/discover?options=1&filter=all&sort=title&trending=on",
        &cookie,
        None,
    )
    .await;
    assert!(!trending.body.contains("Popular Heist"), "popular left out");
    assert!(
        trending.body.find("Quiet Heist").unwrap() < trending.body.find("Trendy Heist").unwrap(),
        "by title"
    );

    let added = signed_in(
        &app,
        "POST",
        "/movies/discover",
        &cookie,
        Some(&format!(
            "tmdbId=920030&monitor=movieOnly&qualityProfileId=4&minimumAvailability=released\
             &rootFolderPath={}&intent=add",
            root.replace('/', "%2F")
        )),
    )
    .await;
    assert_eq!(added.status, StatusCode::SEE_OTHER, "{}", added.body);
    assert_eq!(added.location.as_deref(), Some("/movies/discover?added=1"));
    let movies = api_json(&app, "/api/v3/movie").await;
    assert_eq!(movies[0]["tmdbId"], 920_030);
    assert_eq!(movies[0]["monitored"], true);

    let excluded = signed_in(
        &app,
        "POST",
        "/movies/discover",
        &cookie,
        Some("tmdbId=920031&intent=exclude"),
    )
    .await;
    assert_eq!(
        excluded.location.as_deref(),
        Some("/movies/discover?excluded=1")
    );
    let exclusions = api_json(&app, "/api/v3/exclusions").await;
    assert_eq!(exclusions[0]["tmdbId"], 920_031);
    assert_eq!(exclusions[0]["movieTitle"], "Quiet Heist");
    assert_eq!(exclusions[0]["movieYear"], 2019);

    // The default filter leaves out what is in the library or excluded.
    let page = signed_in(&app, "GET", "/movies/discover?added=1", &cookie, None).await;
    assert!(
        page.body.contains("Movies added: 1."),
        "the discover page confirms the add: {}",
        page.body
    );
    assert!(
        page.body.contains("Popular Heist"),
        "the default filter keeps the movie not yet added: {}",
        page.body
    );
    assert!(
        !page.body.contains("Quiet Heist"),
        "the default filter leaves out the excluded movie: {}",
        page.body
    );
    assert!(
        !page.body.contains("Trendy Heist"),
        "the default filter leaves out the movie just added: {}",
        page.body
    );
    let all = signed_in(
        &app,
        "GET",
        "/movies/discover?options=1&filter=all&trending=on&popular=on",
        &cookie,
        None,
    )
    .await;
    assert!(
        all.body.contains("Excluded"),
        "the filter for all marks the excluded movie: {}",
        all.body
    );
    assert!(
        html::has_link_text(&all.body, "/movies/trendy-heist-920030", "Trendy Heist"),
        "{}",
        all.body
    );
}

/// Movies > Collections: the collections with their movies, one edited,
/// and a refresh queued (D158).
/// Movies on the calendar by their release days and in the movies'
/// Wanted lists, with Radarr's searches (D175).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movies_show_on_the_calendar_and_wanted_pages(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    fake.serve(
        &format!("/movie/{MOVIE}"),
        json!({"id": MOVIE, "imdb_id": "tt9100010", "title": "Possible Heist",
               "release_date": "2021-03-05", "runtime": 118,
               "release_dates": {"results": [{"iso_3166_1": "US", "release_dates": [
                   {"type": 3, "release_date": "2021-03-05T00:00:00.000Z", "certification": "PG-13"},
                   {"type": 4, "release_date": "2021-04-20T00:00:00.000Z", "certification": ""}]}]}}),
    );
    let app = app_with_tmdb(&pool, "", Some(tmdb_client(&fake)));
    let cookie = sign_in(&app, false).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().display().to_string();
    let (status, _) = api_post(&app, "/api/v3/rootfolder", &json!({"path": root})).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, added) = api_post(
        &app,
        "/api/v3/movie",
        &json!({"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": root}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{added}");
    let movie_id = added["id"].as_i64().unwrap();

    // The calendar: on its cinema day, missing (available, no file).
    let page = signed_in(
        &app,
        "GET",
        "/calendar?view=month&date=2021-03-10&unmonitored=false",
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        html::elements(&page.body, "a").iter().any(|event| {
            event.has_classes("calendar-event movie missing")
                && event.attribute("href")
                    == Some(format!("/movies/possible-heist-{MOVIE}").as_str())
                && event.attribute("title") == Some("Possible Heist (Cinemas)")
        }) && page.body.contains("Search for Missing (1)")
            && page.body.contains("/feed/v3/calendar/radarr.ics?apikey="),
        "{}",
        page.body
    );
    let page = signed_in(
        &app,
        "GET",
        "/calendar?view=agenda&date=2021-04-20",
        &cookie,
        None,
    )
    .await;
    assert!(
        html::elements(&page.body, "li")
            .iter()
            .any(|item| item.has_classes("agenda-episode movie missing"))
            && html::has_text(&page.body, "span", "muted", "Digital"),
        "{}",
        page.body
    );
    let searched = signed_in(
        &app,
        "POST",
        "/calendar/search",
        &cookie,
        Some("view=month&date=2021-03-10&unmonitored=false"),
    )
    .await;
    assert_eq!(
        searched.location.as_deref(),
        Some("/calendar?view=month&date=2021-03-10&unmonitored=false&notice=searching")
    );
    let queued: (String, Value) = sqlx::query_as(
        "SELECT name, body FROM commands WHERE name = 'MoviesSearch' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(queued.1["movieIds"], json!([movie_id]));

    // Wanted: the episodes' list links the movies'.
    let page = signed_in(&app, "GET", "/wanted/missing", &cookie, None).await;
    assert!(
        html::has_link_text(&page.body, "/wanted/movies/missing", "Movies"),
        "{}",
        page.body
    );
    let page = signed_in(&app, "GET", "/wanted/movies/missing", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        html::has_link_text(
            &page.body,
            &format!("/movies/possible-heist-{MOVIE}"),
            "Possible Heist"
        ) && page.body.contains("Mar 5 2021")
            && page.body.contains("Apr 20 2021"),
        "{}",
        page.body
    );
    let page = signed_in(&app, "GET", "/wanted/movies/cutoffunmet", &cookie, None).await;
    assert!(
        page.body.contains("No movies below their cutoff"),
        "{}",
        page.body
    );
    let searched = signed_in(
        &app,
        "POST",
        "/wanted/movies/search",
        &cookie,
        Some(&format!(
            "movieId={movie_id}&from=%2Fwanted%2Fmovies%2Fmissing&monitored=true"
        )),
    )
    .await;
    assert_eq!(
        searched.location.as_deref(),
        Some("/wanted/movies/missing?monitored=true&notice=MoviesSearch")
    );
    let all = signed_in(
        &app,
        "POST",
        "/wanted/movies/search",
        &cookie,
        Some("from=%2Fwanted%2Fmovies%2Fmissing&monitored=true"),
    )
    .await;
    assert_eq!(
        all.location.as_deref(),
        Some("/wanted/movies/missing?monitored=true&notice=MissingMoviesSearch"),
        "{}",
        all.body
    );
    let unmonitored = signed_in(
        &app,
        "POST",
        "/wanted/movies/selected",
        &cookie,
        Some(&format!(
            "back=%2Fwanted%2Fmovies%2Fmissing&action=unmonitor&ids={movie_id}"
        )),
    )
    .await;
    assert_eq!(
        unmonitored.location.as_deref(),
        Some("/wanted/movies/missing?notice=unmonitored")
    );
    assert_eq!(api_json(&app, "/api/v3/movie").await[0]["monitored"], false);
    let page = signed_in(&app, "GET", "/wanted/movies/missing", &cookie, None).await;
    assert!(page.body.contains("No missing movies"), "{}", page.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_collections_are_shown_and_edited_through_the_pages(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    fake.serve(
        &format!("/movie/{MOVIE}"),
        json!({"id": MOVIE, "imdb_id": "tt9100010", "title": "Possible Heist",
               "release_date": "2021-03-05", "runtime": 118}),
    );
    let app = app_with_tmdb(&pool, "", Some(tmdb_client(&fake)));
    let cookie = sign_in(&app, false).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().display().to_string();
    let (status, _) = api_post(&app, "/api/v3/rootfolder", &json!({"path": root})).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, added) = api_post(
        &app,
        "/api/v3/movie",
        &json!({"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": root}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{added}");
    let empty = signed_in(&app, "GET", "/movies/collections", &cookie, None).await;
    assert_eq!(empty.status, StatusCode::OK);
    assert!(empty.body.contains("No collections yet"), "{}", empty.body);
    let part = |tmdb_id: i32, title: &str, year: i32| denkeeper_db::movies::CollectionPartInfo {
        tmdb_id,
        title: title.to_owned(),
        clean_title: title.to_lowercase().replace(' ', ""),
        sort_title: title.to_lowercase(),
        status: "released".to_owned(),
        overview: None,
        year,
        images: json!([]),
        ratings: json!({}),
    };
    let id = denkeeper_db::movies::add_movie_collection(
        &pool,
        &denkeeper_db::movies::CollectionInfo {
            tmdb_id: 920_001,
            title: "Possible Heist Collection".to_owned(),
            clean_title: "possibleheistcollection".to_owned(),
            sort_title: "possible heist collection".to_owned(),
            overview: Some("Every job.".to_owned()),
            images: json!([]),
            parts: vec![
                part(i32::try_from(MOVIE).unwrap(), "Possible Heist", 2021),
                part(920_010, "Possible Heist 2", 2023),
            ],
        },
        &denkeeper_db::movies::CollectionSettings {
            monitored: false,
            search_on_add: false,
            quality_profile_id: 4,
            minimum_availability: "released".to_owned(),
            root_folder_path: root.clone(),
            tags: Vec::new(),
        },
    )
    .await
    .unwrap()
    .unwrap();

    // The list: each movie, linked when in the library.
    let page = signed_in(&app, "GET", "/movies/collections", &cookie, None).await;
    assert!(
        page.body.contains("Possible Heist Collection"),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("Every job."),
        "the collection shows its overview: {}",
        page.body
    );
    assert!(
        page.body.contains("Unmonitored"),
        "the collection shows that it is unmonitored: {}",
        page.body
    );
    assert!(
        page.body.contains("1 missing"),
        "the collection counts its missing movie: {}",
        page.body
    );
    assert!(
        html::has_link_text(
            &page.body,
            &format!("/movies/possible-heist-{MOVIE}"),
            "Possible Heist"
        ),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("Possible Heist 2"),
        "the collection lists the movie not in the library: {}",
        page.body
    );
    assert!(
        html::has_link(&page.body, "/movies/collections"),
        "the sidebar"
    );

    // One edited.
    let edit_uri = format!("/movies/collections/{id}/edit");
    let edit = signed_in(&app, "GET", &edit_uri, &cookie, None).await;
    assert_eq!(edit.status, StatusCode::OK);
    assert_eq!(
        html::selected_option(&edit.body, "rootFolderPath").map(|(value, _)| value),
        Some(root.clone()),
        "{}",
        edit.body
    );
    let saved = signed_in(
        &app,
        "POST",
        &edit_uri,
        &cookie,
        Some(&format!(
            "monitored=on&searchOnAdd=on&qualityProfileId=4&minimumAvailability=inCinemas&rootFolderPath={}",
            root.replace('/', "%2F")
        )),
    )
    .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    assert_eq!(
        saved.location.as_deref(),
        Some("/movies/collections?notice=saved")
    );
    let stored = api_json(&app, &format!("/api/v3/collection/{id}")).await;
    assert_eq!(stored["monitored"], true);
    assert_eq!(stored["searchOnAdd"], true);
    assert_eq!(stored["minimumAvailability"], "inCinemas");
    let bad = signed_in(
        &app,
        "POST",
        &edit_uri,
        &cookie,
        Some("qualityProfileId=999&minimumAvailability=released&rootFolderPath=%2Fx"),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert!(
        bad.body.contains("Quality Profile does not exist"),
        "{}",
        bad.body
    );
    let missing = signed_in(
        &app,
        "GET",
        "/movies/collections/999999/edit",
        &cookie,
        None,
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    // A refresh by hand.
    let refresh = signed_in(
        &app,
        "POST",
        "/movies/collections/refresh",
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        refresh.location.as_deref(),
        Some("/movies/collections?notice=refresh")
    );
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM commands")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert!(
        names.iter().any(|name| name == "RefreshCollections"),
        "{names:?}"
    );
    let noticed = signed_in(
        &app,
        "GET",
        "/movies/collections?notice=refresh",
        &cookie,
        None,
    )
    .await;
    assert!(
        noticed.body.contains("Collection refresh queued."),
        "the page confirms the collection refresh: {}",
        noticed.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_file_is_imported_shown_and_named_through_the_pages(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    fake.serve(
        &format!("/movie/{MOVIE}"),
        json!({"id": MOVIE, "imdb_id": "tt9100010", "title": "Possible Heist",
               "release_date": "2021-03-05", "runtime": 118, "overview": "One last job.",
               "genres": [{"id": 80, "name": "Crime"}]}),
    );
    let client = tmdb_client(&fake);
    // The commands run below keep covers where the pages read them.
    let server_folders = TestFolders::new();
    let app = test_app(
        &pool,
        "",
        Some(client.clone()),
        UiState::new(pool.clone()),
        None,
        None,
    )
    .with_folders(server_folders.cloned())
    .router();
    let cookie = sign_in(&app, false).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().join("movies");
    std::fs::create_dir_all(&root).unwrap();
    let root = root.to_str().unwrap().to_owned();
    let (status, _) = api_post(&app, "/api/v3/rootfolder", &json!({"path": root})).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, added) = api_post(
        &app,
        "/api/v3/movie",
        &json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                "rootFolderPath": root, "monitored": true, "minimumAvailability": "released"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{added}");
    let slug = format!("possible-heist-{MOVIE}");

    // Media Management's Movies tab > Naming, with Radarr's examples;
    // the certification country on Metadata (D269).
    let settings = signed_in(&app, "GET", "/settings/movies", &cookie, None).await;
    assert!(
        html::has_link(&settings.body, "/settings/movies/naming"),
        "{}",
        settings.body
    );
    let metadata = signed_in(&app, "GET", "/settings/metadata", &cookie, None).await;
    assert_eq!(
        html::selected_option(&metadata.body, "certificationCountry"),
        Some(("us".to_owned(), "United States".to_owned())),
        "{}",
        metadata.body
    );
    let country = signed_in(
        &app,
        "POST",
        "/settings/movies/metadata",
        &cookie,
        Some("certificationCountry=gb"),
    )
    .await;
    assert_eq!(
        country.location.as_deref(),
        Some("/settings/metadata?notice=movies"),
        "{}",
        country.body
    );
    assert_eq!(
        api_json(&app, "/api/v3/config/metadata").await["certificationCountry"],
        "gb"
    );
    // Refused, it comes back to Metadata with the form (D269).
    let refused = signed_in(
        &app,
        "POST",
        "/settings/movies/metadata",
        &cookie,
        Some("certificationCountry=zz"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert!(
        refused.body.contains("Invalid certificationCountry")
            && refused.body.contains(r#"name="certificationCountry""#)
            && refused.body.contains("Metadata Files"),
        "the error on Metadata, beside the form: {}",
        refused.body
    );
    let naming = signed_in(&app, "GET", "/settings/movies/naming", &cookie, None).await;
    assert_eq!(naming.status, StatusCode::OK, "{}", naming.body);
    assert!(naming.body.contains("Rename Movies"), "{}", naming.body);
    assert_eq!(
        html::selected_option(&naming.body, "colonReplacementFormat")
            .map(|(value, _)| value)
            .as_deref(),
        Some("smart"),
        "{}",
        naming.body
    );
    assert!(naming.body.contains("Example: <code>"), "{}", naming.body);
    let empty = signed_in(
        &app,
        "POST",
        "/settings/movies/naming",
        &cookie,
        Some("renameMovies=on&colonReplacementFormat=dash&standardMovieFormat=&movieFolderFormat=%7BMovie+Title%7D"),
    )
    .await;
    assert_eq!(empty.status, StatusCode::OK);
    assert!(empty.body.contains("standardMovieFormat"), "{}", empty.body);
    assert!(empty.body.contains("No valid example"), "{}", empty.body);
    let saved = signed_in(
        &app,
        "POST",
        "/settings/movies/naming",
        &cookie,
        Some("renameMovies=on&replaceIllegalCharacters=on&colonReplacementFormat=dash&standardMovieFormat=%7BMovie+Title%7D+%7BRelease+Year%7D+%7BQuality+Full%7D&movieFolderFormat=%7BMovie+Title%7D+%28%7BRelease+Year%7D%29"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/movies/naming?notice=saved"),
        "{}",
        saved.body
    );
    let stored = api_json(&app, "/api/v3/config/naming").await;
    assert_eq!(stored["renameMovies"], true);
    assert_eq!(stored["colonReplacementFormat"], "dash");
    assert_eq!(
        stored["standardMovieFormat"],
        "{Movie Title} {Release Year} {Quality Full}"
    );

    // The details page: no file yet, the commands and Manual Import.
    let details = signed_in(&app, "GET", &format!("/movies/{slug}"), &cookie, None).await;
    assert_eq!(details.status, StatusCode::OK, "{}", details.body);
    assert!(details.body.contains("No file yet."), "{}", details.body);
    let movie_id = added["id"].as_i64().unwrap();
    assert!(
        html::has_link(&details.body, &format!("/movies/import?movieId={movie_id}")),
        "{}",
        details.body
    );
    for name in ["RescanMovie", "MoviesSearch", "RenameMovie"] {
        let queued = signed_in(
            &app,
            "POST",
            &format!("/movies/{slug}/command"),
            &cookie,
            Some(&format!("name={name}")),
        )
        .await;
        assert_eq!(
            queued.location,
            Some(format!("/movies/{slug}?notice={name}")),
            "{}",
            queued.body
        );
    }
    let commands = api_json(&app, "/api/v3/command").await;
    let names: Vec<&str> = commands
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|command| command["name"].as_str())
        .collect();
    assert!(names.contains(&"RescanMovie"), "{names:?}");
    let unknown = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/command"),
        &cookie,
        Some("name=Backup"),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);

    // Manual import of a download folder.
    let downloads = tempfile::tempdir().unwrap();
    let release = "Possible.Heist.2021.1080p.BluRay.x264-GROUP";
    let folder = downloads.path().join(release);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(format!("{release}.mkv")), vec![1_u8; 4096]).unwrap();
    std::fs::write(
        downloads.path().join("Unrelated.Film.1999.720p.mkv"),
        vec![1_u8; 512],
    )
    .unwrap();
    let path = downloads.path().to_str().unwrap().to_owned();
    let index = signed_in(&app, "GET", "/movies", &cookie, None).await;
    assert!(html::has_link(&index.body, "/movies/import"), "the sidebar");
    let listed = signed_in(
        &app,
        "GET",
        &format!("/movies/import?folder={}", path.replace('/', "%2F")),
        &cookie,
        None,
    )
    .await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    assert!(
        listed.body.contains(&format!("{release}.mkv")),
        "{}",
        listed.body
    );
    assert_eq!(
        html::selected_option(&listed.body, "movie_1"),
        Some((movie_id.to_string(), "Possible Heist (2021)".to_owned())),
        "{}",
        listed.body
    );
    assert!(listed.body.contains("Unknown Movie"), "{}", listed.body);
    assert_eq!(
        html::input_value(&listed.body, "size_1").as_deref(),
        Some("4 KiB"),
        "the size goes back with the row: {}",
        listed.body
    );

    // Recheck keeps the unknown file unknown.
    let file = format!("{}/{release}.mkv", folder.to_str().unwrap());
    let stray = downloads.path().join("Unrelated.Film.1999.720p.mkv");
    let encode =
        |text: &str| -> String { url::form_urlencoded::byte_serialize(text.as_bytes()).collect() };
    let rows = format!(
        "folder={}&downloadId=&movieId=0&import_0=on&path_0={}&relativePath_0={}&size_0=4+KiB&folderName_0={release}&downloadId_0=&revisionVersion_0=1&revisionReal_0=0&movie_0={movie_id}&quality_0=7&language_0=1&releaseGroup_0=GROUP&indexerFlags_0=9&path_1={}&relativePath_1=Unrelated.Film.1999.720p.mkv&folderName_1=&downloadId_1=&revisionVersion_1=1&revisionReal_1=0&movie_1=0&quality_1=4&language_1=1&releaseGroup_1=&importMode=copy",
        encode(&path),
        encode(&file),
        encode(&format!("{release}/{release}.mkv")),
        encode(stray.to_str().unwrap()),
    );
    let rechecked = signed_in(
        &app,
        "POST",
        "/movies/import",
        &cookie,
        Some(&format!("{rows}&action=recheck")),
    )
    .await;
    assert_eq!(rechecked.status, StatusCode::OK, "{}", rechecked.body);
    assert!(
        rechecked.body.contains("Unknown Movie"),
        "{}",
        rechecked.body
    );
    assert!(
        rechecked.body.contains("Bluray-1080p"),
        "{}",
        rechecked.body
    );
    assert_eq!(
        html::input_value(&rechecked.body, "indexerFlags_0").as_deref(),
        Some("9"),
        "the rechecked row keeps its indexer flags: {}",
        rechecked.body
    );
    assert!(
        rechecked.body.contains("4 KiB"),
        "the rechecked row shows the file's size: {}",
        rechecked.body
    );
    let imported = signed_in(
        &app,
        "POST",
        "/movies/import",
        &cookie,
        Some(&format!("{rows}&action=import")),
    )
    .await;
    assert_eq!(
        imported.location.as_deref(),
        Some("/system/tasks?queued=ManualImport"),
        "{}",
        imported.body
    );
    let commands = api_json(&app, "/api/v3/command").await;
    let queued = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "ManualImport")
        .expect("ManualImport queued")
        .clone();
    let body = queued["body"].clone();
    assert_eq!(body["files"][0]["movieId"], movie_id);
    assert_eq!(
        body["files"][0]["indexerFlags"], 9,
        "the row's indexer flags are posted: {body}"
    );
    assert_eq!(body["files"].as_array().unwrap().len(), 1);

    // Run it as the worker would; the file shows on the movie's page.
    let registry = denkeeper_server::commands::registry(
        pool.clone(),
        Some(client),
        None,
        server_folders.cloned(),
    );
    registry
        .get("ManualImport")
        .unwrap()
        .start(command("ManualImport", body))
        .await
        .unwrap();
    let details = signed_in(&app, "GET", &format!("/movies/{slug}"), &cookie, None).await;
    assert!(
        details
            .body
            .contains("Possible Heist 2021 Bluray-1080p.mkv"),
        "{}",
        details.body
    );
    assert!(details.body.contains("GROUP"), "{}", details.body);
    let index = signed_in(&app, "GET", "/movies", &cookie, None).await;
    assert!(
        html::has_text(
            &index.body,
            "span",
            "episode-state downloaded",
            "Downloaded"
        ),
        "the index shows the file: {}",
        index.body
    );
    let file_id = api_json(&app, &format!("/api/v3/moviefile?movieId={movie_id}")).await[0]["id"]
        .as_i64()
        .unwrap();
    let other = signed_in(
        &app,
        "POST",
        &format!("/movies/no-such-movie/file/{file_id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/movies/{slug}/file/{file_id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location,
        Some(format!("/movies/{slug}?notice=fileDeleted")),
        "{}",
        deleted.body
    );
    assert_eq!(
        api_json(&app, &format!("/api/v3/moviefile?movieId={movie_id}")).await,
        json!([])
    );
}
