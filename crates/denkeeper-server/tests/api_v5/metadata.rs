//! Metadata files: Kodi, Roksbox, WDTV and Plex, and images.

use axum::http::StatusCode;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::{SHOW, command, tmdb_client};
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{app, app_with_folders, library_with_show, send};

/// A series the scheduled refresh skips is still scanned, and its metadata
/// files are written after the scan as after any (upstream's
/// `MetadataService.CreateAfterSeriesScan` on `SeriesScannedEvent`; D71,
/// D156).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_skipped_series_gets_its_metadata_files_from_the_scheduled_refresh(pool: PgPool) {
    let server_folders = TestFolders::new();
    let show = library_with_show(&pool).await;
    let app = app_with_folders(pool.clone(), None, &server_folders);
    let folder = tempfile::tempdir().unwrap();
    let library_folder = folder.path().join("tv/Possible Agents");
    std::fs::create_dir_all(&library_folder).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(library_folder.to_string_lossy().into_owned())
        .execute(&pool)
        .await
        .unwrap();
    let mut kodi = send(&app, "GET", "/api/v5/metadata", None).await.body[0].clone();
    kodi["enable"] = json!(true);
    let id = kodi["id"].as_i64().unwrap();
    let saved = send(&app, "PUT", &format!("/api/v5/metadata/{id}"), Some(kodi)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let fetches = || {
        show.fake
            .seen()
            .iter()
            .filter(|seen| seen.path == format!("/tv/{SHOW}"))
            .count()
    };
    let before = fetches();
    let registry = denkeeper_server::commands::registry(
        pool.clone(),
        Some(tmdb_client(&show.fake)),
        None,
        server_folders.cloned(),
    );
    let mut scheduled = command("RefreshSeries", json!({}));
    scheduled.trigger = denkeeper_db::commands::Trigger::Scheduled;
    registry
        .get("RefreshSeries")
        .unwrap()
        .start(scheduled)
        .await
        .unwrap();
    assert_eq!(fetches(), before, "refreshed just now: skipped");
    let tvshow = std::fs::read_to_string(library_folder.join("tvshow.nfo")).unwrap_or_default();
    assert!(
        tvshow.contains("<title>Possible Agents</title>"),
        "the skipped series' NFO is written after its scan: {tvshow:?}"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn kodi_metadata_starts_off_and_can_be_turned_on(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool.clone());

    let schema = send(&app, "GET", "/api/v5/metadata/schema", None).await;
    spec.check(
        "get",
        "/api/v5/metadata/schema",
        schema.status,
        &schema.body,
    );
    assert_eq!(schema.body[0]["implementation"], "XbmcMetadata");
    assert_eq!(schema.body[0]["enable"], false);

    // As upstream, the definition exists from the start, turned off.
    let listed = send(&app, "GET", "/api/v5/metadata", None).await;
    spec.check("get", "/api/v5/metadata", listed.status, &listed.body);
    let kodi = listed.body[0].clone();
    assert_eq!(kodi["name"], "Kodi (XBMC) / Emby");
    assert_eq!(kodi["enable"], false);
    let field = |body: &Value, name: &str| {
        body["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|field| field["name"] == name)
            .map(|field| field["value"].clone())
    };
    assert_eq!(field(&kodi, "seriesMetadata"), Some(json!(true)));
    assert_eq!(field(&kodi, "episodeImageThumb"), Some(json!(false)));

    let id = kodi["id"].as_i64().unwrap();
    let mut changed = kodi.clone();
    changed["enable"] = json!(true);
    for field in changed["fields"].as_array_mut().unwrap() {
        if field["name"] == "seriesMetadataUrl" {
            field["value"] = json!(true);
        }
    }
    let updated = send(
        &app,
        "PUT",
        &format!("/api/v5/metadata/{id}"),
        Some(changed),
    )
    .await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    spec.check(
        "put",
        "/api/v5/metadata/{id}",
        updated.status,
        &updated.body,
    );
    let one = send(&app, "GET", &format!("/api/v5/metadata/{id}"), None).await;
    spec.check("get", "/api/v5/metadata/{id}", one.status, &one.body);
    assert_eq!(one.body["enable"], true);
    assert_eq!(field(&one.body, "seriesMetadataUrl"), Some(json!(true)));

    let tested = send(
        &app,
        "POST",
        "/api/v5/metadata/test",
        Some(one.body.clone()),
    )
    .await;
    assert_eq!(tested.status, StatusCode::NO_CONTENT, "{}", tested.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn kodi_metadata_is_written_kept_and_follows_renames(pool: PgPool) {
    let server_folders = TestFolders::new();
    use denkeeper_server::import::manual_import::run_manual_import;
    use denkeeper_server::metadata_files::{move_after_rename, write_series};
    let show = library_with_show(&pool).await;
    let cover_folder = server_folders.covers().join(show.series.to_string());
    std::fs::create_dir_all(&cover_folder).unwrap();
    std::fs::write(cover_folder.join("poster.jpg"), b"poster").unwrap();
    let app = app_with_folders(pool.clone(), None, &server_folders);
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let library_folder = format!("{root}/tv/Possible Agents");
    std::fs::create_dir_all(format!("{library_folder}/Season 1")).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(&library_folder)
        .execute(&pool)
        .await
        .unwrap();
    let mut settings = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    settings["importExtraFiles"] = json!(true);
    settings["extraFileExtensions"] = json!("nfo");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let mut kodi = send(&app, "GET", "/api/v5/metadata", None).await.body[0].clone();
    kodi["enable"] = json!(true);
    let id = kodi["id"].as_i64().unwrap();
    let saved = send(&app, "PUT", &format!("/api/v5/metadata/{id}"), Some(kodi)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let release = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";
    let source = format!("{root}/downloads/{release}");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(format!("{source}/{release}.mkv"), b"video").unwrap();
    std::fs::write(format!("{source}/{release}.nfo"), b"release info").unwrap();
    let episode: i32 = sqlx::query_scalar(
        "SELECT id FROM episodes WHERE series_id = $1
         AND display_season_number = 1 AND display_episode_number = 3",
    )
    .bind(show.series)
    .fetch_one(&pool)
    .await
    .unwrap();
    run_manual_import(
        &pool,
        &server_folders,
        &command(
            "ManualImport",
            json!({"importMode": "move", "files": [{
                "path": format!("{source}/{release}.mkv"),
                "folderName": release,
                "seriesId": show.series,
                "episodeIds": [episode],
            }]}),
        ),
    )
    .await
    .unwrap();

    let rows = || async {
        sqlx::query_as::<_, (String, String, Option<String>)>(
            "SELECT kind, relative_path, metadata_type FROM extra_files ORDER BY relative_path",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let found = rows().await;
    let nfo = found
        .iter()
        .find(|(_, _, kind)| kind.as_deref() == Some("EpisodeMetadata"))
        .map(|(_, path, _)| path.clone())
        .unwrap_or_else(|| panic!("{found:?}"));
    assert!(
        nfo.starts_with("Season 1/") && nfo.ends_with(".nfo"),
        "{nfo}"
    );
    // The release's own .nfo is kept aside, as upstream.
    assert!(
        found
            .iter()
            .any(|(kind, path, _)| kind == "other" && *path == format!("{nfo}-orig")),
        "{found:?}"
    );
    assert_eq!(
        std::fs::read(format!("{library_folder}/{nfo}-orig")).unwrap(),
        b"release info"
    );
    let written = std::fs::read_to_string(format!("{library_folder}/{nfo}")).unwrap();
    assert!(written.contains("<episode>3</episode>"), "{written}");
    assert!(
        written.contains(&format!("<uniqueid type=\"sonarr\">{episode}</uniqueid>")),
        "{written}"
    );
    assert!(written.contains("<watched>false</watched>"), "{written}");
    let tvshow = std::fs::read_to_string(format!("{library_folder}/tvshow.nfo")).unwrap();
    assert!(
        tvshow.contains("<title>Possible Agents</title>"),
        "{tvshow}"
    );
    assert!(
        tvshow.contains(&format!("<uniqueid type=\"tmdb\">{SHOW}</uniqueid>")),
        "{tvshow}"
    );
    assert_eq!(
        std::fs::read(format!("{library_folder}/poster.jpg")).unwrap(),
        b"poster"
    );

    // Watched in the player, then the episode changes: the NFO is written
    // again and stays watched.
    std::fs::write(
        format!("{library_folder}/{nfo}"),
        written.replace("<watched>false</watched>", "<watched>true</watched>"),
    )
    .unwrap();
    // A refresh brought a still, a rating, a season poster and the cast
    // (D73): written in, the images fetched from TMDB (D74).
    let image = |name: &str| json!([{"coverType": name, "remoteUrl": format!("https://image.tmdb.org/t/p/original/{name}.jpg")}]);
    sqlx::query(
        "UPDATE episodes SET title = 'Renamed Title', images = $2,
                ratings = '{\"votes\": 3, \"value\": 7.7}' WHERE id = $1",
    )
    .bind(episode)
    .bind(image("screenshot"))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE ordering_seasons SET images = $1 WHERE season_number = 1")
        .bind(image("poster"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE series SET actors = $1")
        .bind(json!([{"name": "Lead Actor", "character": "Hero", "images": image("headshot")}]))
        .execute(&pool)
        .await
        .unwrap();
    show.fake
        .serve("/t/p/original/screenshot.jpg", json!("still"));
    show.fake
        .serve("/t/p/original/poster.jpg", json!("season poster"));
    let tmdb = tmdb_client(&show.fake);
    write_series(&pool, &server_folders, show.series, Some(&tmdb))
        .await
        .unwrap();
    let rewritten = std::fs::read_to_string(format!("{library_folder}/{nfo}")).unwrap();
    assert!(
        rewritten.contains("<title>Renamed Title</title>"),
        "{rewritten}"
    );
    assert!(rewritten.contains("<watched>true</watched>"), "{rewritten}");
    assert!(rewritten.contains("<rating>7.7</rating>"), "{rewritten}");
    assert!(
        !rewritten.contains("<thumb"),
        "a still, and no thumb URLs asked for: {rewritten}"
    );
    let tvshow = std::fs::read_to_string(format!("{library_folder}/tvshow.nfo")).unwrap();
    assert!(
        tvshow.contains("<name>Lead Actor</name>") && tvshow.contains("<role>Hero</role>"),
        "{tvshow}"
    );
    let thumb = nfo.replace(".nfo", "-thumb.jpg");
    assert_eq!(
        std::fs::read(format!("{library_folder}/{thumb}")).unwrap(),
        b"\"still\""
    );
    assert_eq!(
        std::fs::read(format!("{library_folder}/season01-poster.jpg")).unwrap(),
        b"\"season poster\""
    );

    // A rename takes the NFO along.
    let file_id: i32 = sqlx::query_scalar(
        "SELECT episode_file_id FROM extra_files WHERE metadata_type = 'EpisodeImage'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    move_after_rename(
        &pool,
        std::path::Path::new(&library_folder),
        file_id,
        "Season 1/Possible Agents - S01E03.mkv",
    )
    .await
    .unwrap();
    for moved in [
        "Possible Agents - S01E03.nfo",
        "Possible Agents - S01E03-thumb.jpg",
    ] {
        assert!(
            std::path::Path::new(&format!("{library_folder}/Season 1/{moved}")).exists(),
            "{moved}"
        );
    }
    assert!(
        rows()
            .await
            .iter()
            .any(|(_, path, _)| path == "Season 1/Possible Agents - S01E03.nfo"),
        "the moved nfo is recorded at its new path: {:?}",
        rows().await
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn season_and_episode_images_come_when_asked_for(pool: PgPool) {
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let spec: &Spec = &SPEC;
    let poster =
        json!([{"coverType": "poster", "remoteUrl": "https://image.tmdb.org/t/p/original/s1.jpg"}]);
    let still = json!([{"coverType": "screenshot", "remoteUrl": "https://image.tmdb.org/t/p/original/e1.jpg"}]);
    sqlx::query(
        "UPDATE ordering_seasons SET images = $1 WHERE season_number = 1
           AND ordering_id IN (SELECT id FROM orderings WHERE series_id = $2)",
    )
    .bind(&poster)
    .bind(show.series)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE episodes SET images = $1 WHERE id = $2")
        .bind(&still)
        .bind(show.first)
        .execute(&pool)
        .await
        .unwrap();

    let season_one = |body: &serde_json::Value| {
        body["seasons"]
            .as_array()
            .unwrap()
            .iter()
            .find(|season| season["seasonNumber"] == 1)
            .unwrap()
            .clone()
    };
    let plain = send(
        &app,
        "GET",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    assert!(
        season_one(&plain.body).get("images").is_none(),
        "only when asked"
    );
    let path = format!(
        "/api/v5/series/{}?includeSubresources=seasonImages",
        show.series
    );
    let with = send(&app, "GET", &path, None).await;
    spec.check("get", "/api/v5/series/{id}", with.status, &with.body);
    assert_eq!(season_one(&with.body)["images"], poster);
    let listed = send(
        &app,
        "GET",
        "/api/v5/series?includeSubresources=SeasonImages",
        None,
    )
    .await;
    spec.check("get", "/api/v5/series", listed.status, &listed.body);
    assert_eq!(season_one(&listed.body[0])["images"], poster);

    let first = |body: &serde_json::Value| {
        body.as_array()
            .unwrap()
            .iter()
            .find(|episode| episode["id"] == show.first)
            .unwrap()
            .clone()
    };
    let episodes = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}", show.series),
        None,
    )
    .await;
    assert!(
        first(&episodes.body).get("images").is_none(),
        "only when asked"
    );
    let path = format!(
        "/api/v5/episode?seriesId={}&includeSubresources=images",
        show.series
    );
    let episodes = send(&app, "GET", &path, None).await;
    spec.check("get", "/api/v5/episode", episodes.status, &episodes.body);
    assert_eq!(first(&episodes.body)["images"], still);
    let one = send(
        &app,
        "GET",
        &format!("/api/v5/episode/{}", show.first),
        None,
    )
    .await;
    spec.check("get", "/api/v5/episode/{id}", one.status, &one.body);
    assert_eq!(one.body["images"], still, "always on a single episode");

    // Upstream's `SetEpisodesMonitored` reads `includeSubresources=images`.
    let monitor = json!({"episodeIds": [show.first], "monitored": true});
    let plain = send(
        &app,
        "PUT",
        "/api/v5/episode/monitor",
        Some(monitor.clone()),
    )
    .await;
    assert_eq!(plain.status, StatusCode::OK, "{}", plain.body);
    assert!(
        plain.body[0].get("images").is_none(),
        "only when asked: {}",
        plain.body
    );
    let with = send(
        &app,
        "PUT",
        "/api/v5/episode/monitor?includeSubresources=images",
        Some(monitor),
    )
    .await;
    assert_eq!(with.status, StatusCode::OK, "{}", with.body);
    spec.check("put", "/api/v5/episode/monitor", with.status, &with.body);
    assert_eq!(with.body[0]["images"], still, "{}", with.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn roksbox_wdtv_and_plex_files_are_written(pool: PgPool) {
    let server_folders = TestFolders::new();
    use denkeeper_server::metadata_files::{move_after_rename, write_series};
    let show = library_with_show(&pool).await;
    let cover_folder = server_folders.covers().join(show.series.to_string());
    std::fs::create_dir_all(&cover_folder).unwrap();
    std::fs::write(cover_folder.join("poster.jpg"), b"poster").unwrap();
    let folder = tempfile::tempdir().unwrap();
    let series_folder = folder.path().join("Possible Agents");
    std::fs::create_dir_all(series_folder.join("Season 1")).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(series_folder.to_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    let image = |name: &str| json!([{"coverType": name, "remoteUrl": format!("https://image.tmdb.org/t/p/original/{name}.jpg")}]);
    sqlx::query("UPDATE episodes SET images = $2 WHERE id = $1")
        .bind(show.first)
        .bind(image("screenshot"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE ordering_seasons SET images = $1 WHERE season_number = 1")
        .bind(image("poster"))
        .execute(&pool)
        .await
        .unwrap();
    show.fake
        .serve("/t/p/original/screenshot.jpg", json!("still"));
    show.fake
        .serve("/t/p/original/poster.jpg", json!("season poster"));
    let tmdb = tmdb_client(&show.fake);
    let enable = |implementation: &'static str, on: bool| {
        let pool = pool.clone();
        async move {
            sqlx::query(
                "UPDATE metadata_consumers SET enable = $2
                 WHERE implementation = $1 AND library = 'series'",
            )
            .bind(implementation)
            .bind(on)
            .execute(&pool)
            .await
            .unwrap();
        }
    };
    enable("RoksboxMetadata", true).await;
    enable("PlexMetadata", true).await;
    sqlx::query(
        "UPDATE metadata_consumers SET settings = settings || '{\"episodeMappings\": true}'
         WHERE implementation = 'PlexMetadata'",
    )
    .execute(&pool)
    .await
    .unwrap();

    write_series(&pool, &server_folders, show.series, Some(&tmdb))
        .await
        .unwrap();
    let read = |relative: &str| {
        std::fs::read_to_string(series_folder.join(relative)).unwrap_or_else(|error| {
            let listing: Vec<_> = walk(&series_folder);
            panic!("{relative}: {error}; folder holds {listing:?}")
        })
    };
    assert_eq!(read("Possible Agents.jpg"), "poster");
    assert_eq!(read("Season 1/Season 1.jpg"), "\"season poster\"");
    assert_eq!(read("Season 1/s01e01.jpg"), "\"still\"");
    let xml = read("Season 1/s01e01.xml");
    assert!(
        xml.starts_with("<video>\n  <title>Possible Agents - 1x1 - Episode 1101</title>"),
        "{xml}"
    );
    let plexmatch = read(".plexmatch");
    assert!(
        plexmatch.starts_with("Title: Possible Agents\nYear: 2002\n"),
        "{plexmatch}"
    );
    assert!(
        plexmatch.contains("Episode: S01E01: Season 1/s01e01.mkv\n"),
        "{plexmatch}"
    );

    move_after_rename(
        &pool,
        &series_folder,
        show.file,
        "Season 1/Possible Agents - S01E01.mkv",
    )
    .await
    .unwrap();
    for moved in [
        "Possible Agents - S01E01.xml",
        "Possible Agents - S01E01.jpg",
    ] {
        assert!(
            series_folder.join("Season 1").join(moved).exists(),
            "{moved}"
        );
    }

    // WDTV instead: its own names, and the episode XML becomes its own.
    enable("RoksboxMetadata", false).await;
    enable("WdtvMetadata", true).await;
    sqlx::query("UPDATE episode_files SET relative_path = 'Season 1/Possible Agents - S01E01.mkv'")
        .execute(&pool)
        .await
        .unwrap();
    write_series(&pool, &server_folders, show.series, Some(&tmdb))
        .await
        .unwrap();
    assert_eq!(read("folder.jpg"), "poster");
    assert_eq!(read("Season 1/folder.jpg"), "\"season poster\"");
    assert_eq!(
        read("Season 1/Possible Agents - S01E01.metathumb"),
        "\"still\""
    );
    let xml = read("Season 1/Possible Agents - S01E01.xml");
    assert!(xml.starts_with("<details>\n  <id>"), "{xml}");
}

/// A series folder for the show with its first episode file's metadata
/// written by `consumer`, turned on; the folder's holder and path.
async fn written_for(
    pool: &PgPool,
    server_folders: &TestFolders,
    show: &crate::common::Library,
    consumer: &str,
) -> (tempfile::TempDir, std::path::PathBuf) {
    let (folder, series_folder) = folder_for(pool, consumer).await;
    denkeeper_server::metadata_files::write_series(pool, server_folders, show.series, None)
        .await
        .unwrap();
    (folder, series_folder)
}

/// A series folder for the show, with `consumer` turned on and nothing
/// written yet; the folder's holder and path.
async fn folder_for(pool: &PgPool, consumer: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let series_folder = folder.path().join("Possible Agents");
    std::fs::create_dir_all(series_folder.join("Season 1")).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(series_folder.to_str().unwrap())
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE metadata_consumers SET enable = true
         WHERE implementation = $1 AND library = 'series'",
    )
    .bind(consumer)
    .execute(pool)
    .await
    .unwrap();
    (folder, series_folder)
}

/// The episode file renamed while a file no row knows holds its metadata
/// file's new name (D206): the rename leaves the metadata file under its
/// old name, and the episode changes, so the next write has something new
/// to say.
async fn rename_onto_a_users_file(
    pool: &PgPool,
    show: &crate::common::Library,
    series_folder: &std::path::Path,
    taken: &str,
) {
    std::fs::write(series_folder.join(taken), b"mine").unwrap();
    let renamed = "Season 1/Possible Agents - S01E01.mkv";
    denkeeper_server::metadata_files::move_after_rename(pool, series_folder, show.file, renamed)
        .await
        .unwrap();
    sqlx::query("UPDATE episode_files SET relative_path = $2 WHERE id = $1")
        .bind(show.file)
        .bind(renamed)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE episodes SET title = 'Changed Title' WHERE id = $1")
        .bind(show.first)
        .execute(pool)
        .await
        .unwrap();
}

/// D206: Kodi's episode NFO kept under its old name by a rename (a file no
/// row knows holds the new one) stays there with its row through later
/// writes, which neither move it over that file nor write there. Once that
/// file is the release's own (a recorded other extra), it is moved aside
/// as `-orig` first and the NFO follows, as upstream's
/// `ProcessEpisodeMetadata` (`RenameOtherExtraFile`, then the move).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_episode_nfo_never_takes_a_new_name_another_file_holds(pool: PgPool) {
    use denkeeper_server::metadata_files::write_series;
    let server_folders = TestFolders::new();
    let show = library_with_show(&pool).await;
    let (_folder, series_folder) = written_for(&pool, &server_folders, &show, "XbmcMetadata").await;
    let (old, new) = (
        "Season 1/s01e01.nfo",
        "Season 1/Possible Agents - S01E01.nfo",
    );
    let read = |relative: &str| {
        std::fs::read_to_string(series_folder.join(relative)).unwrap_or_else(|error| {
            panic!(
                "{relative}: {error}; folder holds {:?}",
                walk(&series_folder)
            )
        })
    };
    assert!(
        read(old).contains("<episodedetails>"),
        "the first write puts the NFO under the file's name: {}",
        read(old)
    );
    let recorded = || async {
        sqlx::query_scalar::<_, String>(
            "SELECT relative_path FROM extra_files WHERE metadata_type = 'EpisodeMetadata'",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    assert_eq!(recorded().await, [old]);

    rename_onto_a_users_file(&pool, &show, &series_folder, new).await;
    assert_eq!(recorded().await, [old], "the rename leaves the NFO's row");
    write_series(&pool, &server_folders, show.series, None)
        .await
        .unwrap();
    assert_eq!(
        read(new),
        "mine",
        "the file at the NFO's new name is neither replaced nor written over"
    );
    assert!(
        read(old).contains("<episodedetails>"),
        "the NFO stays under its old name: {}",
        read(old)
    );
    assert_eq!(
        recorded().await,
        [old],
        "the NFO's row stays on its old name"
    );

    // The file at the new name is the release's own: moved aside first.
    sqlx::query(
        "INSERT INTO extra_files (series_id, episode_file_id, season_number, kind,
                                  relative_path, extension)
         VALUES ($1, $2, 1, 'other', $3, '.nfo')",
    )
    .bind(show.series)
    .bind(show.file)
    .bind(new)
    .execute(&pool)
    .await
    .unwrap();
    write_series(&pool, &server_folders, show.series, None)
        .await
        .unwrap();
    let aside = format!("{new}-orig");
    assert_eq!(read(&aside), "mine", "the release's file is kept aside");
    assert!(
        read(new).contains("<title>Changed Title</title>"),
        "the NFO follows to its new name and is written there: {}",
        read(new)
    );
    assert!(
        !series_folder.join(old).exists(),
        "nothing is left under the NFO's old name: {:?}",
        walk(&series_folder)
    );
    let rows = sqlx::query_as::<_, (String, String)>(
        "SELECT kind, relative_path FROM extra_files WHERE episode_file_id = $1
         ORDER BY relative_path",
    )
    .bind(show.file)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        [
            ("metadata".to_owned(), new.to_owned()),
            ("other".to_owned(), aside),
        ]
    );
}

/// D206 for the players' files (D91): Roksbox's episode XML kept under
/// its old name by a rename stays there with its row through later
/// writes, never moved over nor written over the file at its new name,
/// nor over the release's own file there once that is recorded.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_players_episode_file_never_takes_a_new_name_another_file_holds(pool: PgPool) {
    use denkeeper_server::metadata_files::write_series;
    let server_folders = TestFolders::new();
    let show = library_with_show(&pool).await;
    let (_folder, series_folder) =
        written_for(&pool, &server_folders, &show, "RoksboxMetadata").await;
    let (old, new) = (
        "Season 1/s01e01.xml",
        "Season 1/Possible Agents - S01E01.xml",
    );
    let read = |relative: &str| {
        std::fs::read_to_string(series_folder.join(relative)).unwrap_or_else(|error| {
            panic!(
                "{relative}: {error}; folder holds {:?}",
                walk(&series_folder)
            )
        })
    };
    assert!(
        read(old).starts_with("<video>"),
        "the first write puts the XML under the file's name: {}",
        read(old)
    );
    let recorded = || async {
        sqlx::query_scalar::<_, String>(
            "SELECT relative_path FROM extra_files
             WHERE consumer = 'RoksboxMetadata' AND metadata_type = 'EpisodeMetadata'",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    assert_eq!(recorded().await, [old]);

    rename_onto_a_users_file(&pool, &show, &series_folder, new).await;
    write_series(&pool, &server_folders, show.series, None)
        .await
        .unwrap();
    assert_eq!(
        read(new),
        "mine",
        "the file at the XML's new name is neither replaced nor written over"
    );
    assert!(
        read(old).starts_with("<video>") && !read(old).contains("Changed Title"),
        "the XML stays under its old name as it was: {}",
        read(old)
    );
    assert_eq!(
        recorded().await,
        [old],
        "the XML's row stays on its old name"
    );

    // The release's own file there: left alone too.
    sqlx::query(
        "INSERT INTO extra_files (series_id, episode_file_id, season_number, kind,
                                  relative_path, extension)
         VALUES ($1, $2, 1, 'other', $3, '.xml')",
    )
    .bind(show.series)
    .bind(show.file)
    .bind(new)
    .execute(&pool)
    .await
    .unwrap();
    write_series(&pool, &server_folders, show.series, None)
        .await
        .unwrap();
    assert_eq!(read(new), "mine", "the release's file is left as it is");
    assert!(
        read(old).starts_with("<video>"),
        "the XML stays under its old name: {}",
        read(old)
    );
    assert_eq!(recorded().await, [old]);
}

/// The release's own `.nfo` where Kodi's NFO goes is moved aside as
/// `-orig` with upstream's `MoveFile`, which never replaces a file: one no
/// row knows at `-orig` keeps what it holds, the release's file stays
/// where it is, and no NFO is written over it.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_releases_nfo_is_never_moved_aside_over_another_file(pool: PgPool) {
    use denkeeper_server::metadata_files::write_series;
    let server_folders = TestFolders::new();
    let show = library_with_show(&pool).await;
    let (_folder, series_folder) = folder_for(&pool, "XbmcMetadata").await;
    let (nfo, aside) = ("Season 1/s01e01.nfo", "Season 1/s01e01.nfo-orig");
    std::fs::write(series_folder.join(nfo), b"release info").unwrap();
    std::fs::write(series_folder.join(aside), b"mine").unwrap();
    sqlx::query(
        "INSERT INTO extra_files (series_id, episode_file_id, season_number, kind,
                                  relative_path, extension)
         VALUES ($1, $2, 1, 'other', $3, '.nfo')",
    )
    .bind(show.series)
    .bind(show.file)
    .bind(nfo)
    .execute(&pool)
    .await
    .unwrap();

    write_series(&pool, &server_folders, show.series, None)
        .await
        .unwrap();
    let read = |relative: &str| {
        std::fs::read_to_string(series_folder.join(relative)).unwrap_or_else(|error| {
            panic!(
                "{relative}: {error}; folder holds {:?}",
                walk(&series_folder)
            )
        })
    };
    assert_eq!(
        read(aside),
        "mine",
        "the file at -orig is not replaced by the release's"
    );
    assert_eq!(
        read(nfo),
        "release info",
        "the release's file stays, no NFO written over it"
    );
    let rows = sqlx::query_as::<_, (String, String)>(
        "SELECT kind, relative_path FROM extra_files WHERE episode_file_id = $1",
    )
    .bind(show.file)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(rows, [("other".to_owned(), nfo.to_owned())]);
}

/// Every file under `root`, relative, for failure messages.
fn walk(root: &std::path::Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            if entry.path().is_dir() {
                folders.push(entry.path());
            } else {
                found.push(
                    entry
                        .path()
                        .strip_prefix(root)
                        .unwrap()
                        .display()
                        .to_string(),
                );
            }
        }
    }
    found.sort();
    found
}
