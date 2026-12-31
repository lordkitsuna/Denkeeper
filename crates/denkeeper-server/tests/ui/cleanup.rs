//! Cleanup: leftover downloads and Library Import's leftovers listed,
//! confirmed and removed.

use axum::http::StatusCode;
use denkeeper_db::sqlx::PgPool;
use denkeeper_fakes::transmission::FakeTransmission;
use denkeeper_server::downloads::cleanup;
use denkeeper_test_support::html;
use denkeeper_test_support::page::sign_in;
use serde_json::json;

use crate::{app, setup, signed_in};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn cleanup_lists_confirms_and_removes_only_what_is_listed(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let folder = tempfile::tempdir().unwrap();
    let downloads = folder.path().join("downloads");
    std::fs::create_dir(&downloads).unwrap();
    let dir = downloads.to_string_lossy().into_owned();
    let fake = FakeTransmission::start().await;
    let mut settings = fake.settings();
    settings.insert("tvDirectory".to_owned(), json!(dir));
    let client = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Transmission".to_owned(),
            implementation: "Transmission".to_owned(),
            config_contract: "TransmissionSettings".to_owned(),
            settings,
            enable: true,
            protocol: "torrent".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let torrent = |hash: &str, name: &str| {
        json!({"hashString": hash, "name": name, "downloadDir": dir, "status": 6,
               "isFinished": true, "totalSize": 2048, "leftUntilDone": 0,
               "labels": [], "eta": -1, "addedDate": 1_700_000_000,
               "secondsSeeding": 7200, "downloadedEver": 2048, "uploadedEver": 4096})
    };
    let failed_hash = "a".repeat(40);
    let unknown_hash = "b".repeat(40);
    fake.with(|state| {
        state.torrents = vec![
            torrent(&failed_hash, "Failed.Show.S01E01"),
            torrent(&unknown_hash, "Unknown.Show.S01E01"),
        ];
    });
    std::fs::write(downloads.join("Failed.Show.S01E01"), b"x").unwrap();
    std::fs::write(downloads.join("Unknown.Show.S01E01"), b"x").unwrap();
    std::fs::write(downloads.join("stray.mkv.part"), b"1234").unwrap();
    let outside = folder.path().join("keep.mkv");
    std::fs::write(&outside, b"keep").unwrap();
    sqlx::query(
        "INSERT INTO tracked_downloads (download_client_id, download_id, protocol, title,
             output_path, total_size, remaining_size, client_status, state)
         VALUES ($1, $2, 'torrent', 'Failed.Show.S01E01', $3, 2048, 0, 'completed', 'failed')",
    )
    .bind(client)
    .bind(failed_hash.to_uppercase())
    .bind(format!("{dir}/Failed.Show.S01E01"))
    .execute(&pool)
    .await
    .unwrap();

    // D223: the page opens at once, asking the client nothing; its
    // script fetches the list, and without script it links to the page
    // with the list.
    let waiting = signed_in(&app, "GET", "/activity/cleanup", &cookie, None).await;
    assert_eq!(waiting.status, StatusCode::OK, "{}", waiting.body);
    assert!(
        fake.calls("torrent-get").is_empty(),
        "opening the page reads no client: {:?}",
        fake.calls("torrent-get")
    );
    let area = html::elements(&waiting.body, "div")
        .into_iter()
        .find(|div| div.has_attribute("data-search-results"))
        .unwrap_or_else(|| panic!("a list area: {}", waiting.body));
    assert_eq!(
        area.attribute("data-search-results"),
        Some("/activity/cleanup?list=1"),
        "the script fetches the list from the page's own address"
    );
    assert!(
        area.text().contains("Reading the download clients")
            && html::has_link_text(
                area.inner_html(),
                "/activity/cleanup?run=1",
                "Show the list"
            )
            && !waiting.body.contains("Failed.Show.S01E01"),
        "the area waits, and without script links to the list: {}",
        waiting.body
    );
    let fragment = signed_in(&app, "GET", "/activity/cleanup?list=1", &cookie, None).await;
    assert_eq!(fragment.status, StatusCode::OK, "{}", fragment.body);
    assert!(
        fragment.body.contains("Failed.Show.S01E01")
            && fragment.body.contains(r#"data-count="3""#)
            && !fragment.body.contains("<html"),
        "the list alone, with its count: {}",
        fragment.body
    );

    let page = signed_in(&app, "GET", "/activity/cleanup?run=1", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for text in [
        "Failed.Show.S01E01",
        "Never imported",
        "Unknown.Show.S01E01",
        "Not grabbed by Denkeeper",
        "stray.mkv.part",
        "Leftover in the download folder",
        "2.00",
        "2 h",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    assert!(
        html::has_link(&page.body, "/activity/cleanup"),
        "in the sidebar"
    );

    let failed_key = format!("d:{client}:{}", failed_hash.to_uppercase());
    let stray_key = format!("l:{client}:{dir}/stray.mkv.part");
    let forged_key = format!("l:{client}:{}", outside.to_string_lossy());
    let encode = |key: &str| form_urlencoded::byte_serialize(key.as_bytes()).collect::<String>();
    let picked = format!("item={}&item={}", encode(&failed_key), encode(&stray_key));
    let confirm = signed_in(
        &app,
        "POST",
        "/activity/cleanup/confirm",
        &cookie,
        Some(&picked),
    )
    .await;
    assert_eq!(confirm.status, StatusCode::OK, "{}", confirm.body);
    assert!(
        confirm.body.contains("Remove 2 item(s)?"),
        "{}",
        confirm.body
    );
    assert!(
        !confirm.body.contains("Unknown.Show.S01E01"),
        "only what was picked"
    );

    // Not confirmed: nothing happens.
    let refused = signed_in(
        &app,
        "POST",
        "/activity/cleanup/remove",
        &cookie,
        Some(&picked),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        fake.calls("torrent-remove").is_empty(),
        "a removal not confirmed leaves the download client alone: {:?}",
        fake.calls("torrent-remove")
    );

    // A path that isn't on the list is left alone, whatever the form says.
    let form = format!("confirm=yes&{picked}&item={}", encode(&forged_key));
    let done = signed_in(
        &app,
        "POST",
        "/activity/cleanup/remove",
        &cookie,
        Some(&form),
    )
    .await;
    assert_eq!(
        done.location.as_deref(),
        Some("/activity/cleanup?removed=2&failed=0&skipped=1"),
        "{}",
        done.body
    );
    let removes = fake.calls("torrent-remove");
    assert_eq!(removes.len(), 1, "{removes:?}");
    assert_eq!(removes[0]["delete-local-data"], true, "{removes:?}");
    assert!(
        !downloads.join("stray.mkv.part").exists(),
        "the removal deletes the stray partial file from the download folder"
    );
    assert!(outside.exists(), "not on the list");
    assert!(downloads.join("Unknown.Show.S01E01").exists(), "not picked");

    let after = signed_in(
        &app,
        "GET",
        "/activity/cleanup?removed=2&failed=0&skipped=1",
        &cookie,
        None,
    )
    .await;
    assert!(
        after
            .body
            .contains("2 item(s) removed. 1 were no longer on the list and were left alone."),
        "{}",
        after.body
    );
}

/// A movie copy of a client (D130) lists its own category, `movieCategory`,
/// on the cleanup list: not the shows' default category, nor another's.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn cleanup_lists_a_movie_copy_by_its_own_category(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let fake = FakeTransmission::start().await;
    let mut settings = fake.settings();
    settings.remove("tvCategory");
    settings.insert("movieCategory".to_owned(), json!("radarr"));
    denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Transmission".to_owned(),
            implementation: "Transmission".to_owned(),
            config_contract: "TransmissionSettings".to_owned(),
            settings,
            enable: true,
            protocol: "torrent".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let torrent = |hash: &str, name: &str, label: &str| {
        json!({"hashString": hash, "name": name, "downloadDir": "/downloads", "status": 6,
               "isFinished": true, "totalSize": 2048, "leftUntilDone": 0,
               "labels": [label], "eta": -1, "addedDate": 1_700_000_000,
               "secondsSeeding": 60, "downloadedEver": 2048, "uploadedEver": 0})
    };
    fake.with(|state| {
        state.torrents = vec![
            torrent(&"a".repeat(40), "Some.Movie.2020.1080p", "radarr"),
            torrent(&"b".repeat(40), "Some.Show.S01E01.1080p", "tv-sonarr"),
            torrent(&"c".repeat(40), "Someone.Elses.Download", "other"),
        ];
    });

    let page = signed_in(&app, "GET", "/activity/cleanup?run=1", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains("Some.Movie.2020.1080p")
            && page.body.contains("Not grabbed by Denkeeper"),
        "the movie category's stranger is listed: {}",
        page.body
    );
    for other in ["Some.Show.S01E01.1080p", "Someone.Elses.Download"] {
        assert!(
            !page.body.contains(other),
            "{other} is in another category: {}",
            page.body
        );
    }
}

/// Downloads imported as a movie's extra version (D186) are the
/// version's while its file is: Cleanup offers neither the one linked to
/// the version's file nor one hardlinked to it (imported before the
/// link was kept); once the version's file is gone, both are superseded.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn cleanup_keeps_downloads_imported_as_a_version(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let folder = tempfile::tempdir().unwrap();
    let downloads = folder.path().join("downloads");
    let movie_folder = folder.path().join("movies/Possible Heist (2021)");
    std::fs::create_dir_all(&downloads).unwrap();
    std::fs::create_dir_all(&movie_folder).unwrap();
    let dir = downloads.to_string_lossy().into_owned();
    let fake = FakeTransmission::start().await;
    let mut settings = fake.settings();
    settings.remove("tvCategory");
    settings.insert("movieCategory".to_owned(), json!("radarr"));
    let client = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Transmission".to_owned(),
            implementation: "Transmission".to_owned(),
            config_contract: "TransmissionSettings".to_owned(),
            settings,
            enable: true,
            protocol: "torrent".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let movie: i32 = sqlx::query_scalar(
        "INSERT INTO movies (tmdb_id, title, sort_title, clean_title, title_slug, path,
                             quality_profile_id)
         VALUES (603, 'Possible Heist', 'possible heist', 'possibleheist', 'possible-heist-603',
                 $1, (SELECT min(id) FROM movie_quality_profiles))
         RETURNING id",
    )
    .bind(movie_folder.to_string_lossy().into_owned())
    .fetch_one(&pool)
    .await
    .unwrap();
    let version: i32 = sqlx::query_scalar(
        "INSERT INTO movie_versions (movie_id, name, quality_profile_id)
         VALUES ($1, '2160p', (SELECT min(id) FROM movie_quality_profiles)) RETURNING id",
    )
    .bind(movie)
    .fetch_one(&pool)
    .await
    .unwrap();
    let relative = "Possible Heist (2021) - 2160p.mkv";
    let library_file = movie_folder.join(relative);
    std::fs::write(&library_file, vec![1_u8; 2048]).unwrap();
    let mut connection = pool.acquire().await.unwrap();
    let version_file = denkeeper_db::movies::insert_movie_version_file(
        &mut connection,
        version,
        &denkeeper_db::movies::NewMovieFile {
            movie_id: movie,
            relative_path: relative.to_owned(),
            size: 2048,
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

    // A copy linked to the version's file, and a hardlink of it whose
    // row names no file.
    let copied = "Possible.Heist.2021.2160p.WEB-DL-GRP.mkv";
    let linked = "Possible.Heist.2021.2160p.UHD.BluRay-GRP.mkv";
    std::fs::write(downloads.join(copied), vec![2_u8; 2048]).unwrap();
    std::fs::hard_link(&library_file, downloads.join(linked)).unwrap();
    let torrent = |hash: &str, name: &str| {
        json!({"hashString": hash, "name": name, "downloadDir": dir, "status": 6,
               "isFinished": true, "totalSize": 2048, "leftUntilDone": 0,
               "labels": ["radarr"], "eta": -1, "addedDate": 1_700_000_000,
               "secondsSeeding": 7200, "downloadedEver": 2048, "uploadedEver": 4096})
    };
    let (copied_hash, linked_hash) = ("c".repeat(40), "d".repeat(40));
    fake.with(|state| {
        state.torrents = vec![torrent(&copied_hash, copied), torrent(&linked_hash, linked)];
    });
    for (hash, name, file) in [
        (&copied_hash, copied, Some(version_file)),
        (&linked_hash, linked, None),
    ] {
        let tracked: i32 = sqlx::query_scalar(
            "INSERT INTO tracked_downloads (download_client_id, download_id, protocol, title,
                 output_path, total_size, remaining_size, client_status, state, movie_id)
             VALUES ($1, $2, 'torrent', $3, $4, 2048, 0, 'completed', 'imported', $5)
             RETURNING id",
        )
        .bind(client)
        .bind(hash.to_uppercase())
        .bind(name)
        .bind(format!("{dir}/{name}"))
        .bind(movie)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO tracked_download_versions (tracked_download_id, version_id)
             VALUES ($1, $2)",
        )
        .bind(tracked)
        .bind(version)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO download_files (tracked_download_id, relative_path, size, state,
                                         movie_version_file_id)
             VALUES ($1, '', 2048, 'imported', $2)",
        )
        .bind(tracked)
        .bind(file)
        .execute(&pool)
        .await
        .unwrap();
    }

    let page = signed_in(&app, "GET", "/activity/cleanup?run=1", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for name in [copied, linked] {
        assert!(
            !page.body.contains(name),
            "{name} is the version's: {}",
            page.body
        );
    }

    // The version's file deleted: both downloads are superseded.
    std::fs::remove_file(&library_file).unwrap();
    sqlx::query("DELETE FROM movie_version_files WHERE id = $1")
        .bind(version_file)
        .execute(&pool)
        .await
        .unwrap();
    let page = signed_in(&app, "GET", "/activity/cleanup?run=1", &cookie, None).await;
    for name in [copied, linked, "Superseded by an upgrade"] {
        assert!(page.body.contains(name), "{name}: {}", page.body);
    }
}

/// A client copy without its own category lists every download in the
/// client: Cleanup offers what Denkeeper tracked, never a stranger.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn cleanup_offers_no_stranger_from_a_client_without_a_category(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let fake = FakeTransmission::start().await;
    let client = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Transmission".to_owned(),
            implementation: "Transmission".to_owned(),
            config_contract: "TransmissionSettings".to_owned(),
            settings: fake.settings(),
            enable: true,
            protocol: "torrent".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let torrent = |hash: &str, name: &str| {
        json!({"hashString": hash, "name": name, "downloadDir": "/downloads", "status": 6,
               "isFinished": true, "totalSize": 2048, "leftUntilDone": 0,
               "labels": [], "eta": -1, "addedDate": 1_700_000_000,
               "secondsSeeding": 60, "downloadedEver": 2048, "uploadedEver": 0})
    };
    let failed_hash = "a".repeat(40);
    fake.with(|state| {
        state.torrents = vec![
            torrent(&failed_hash, "Failed.Show.S01E01"),
            torrent(&"b".repeat(40), "Someone.Elses.Download"),
        ];
    });
    sqlx::query(
        "INSERT INTO tracked_downloads (download_client_id, download_id, protocol, title,
             output_path, total_size, remaining_size, client_status, state)
         VALUES ($1, $2, 'torrent', 'Failed.Show.S01E01', '/downloads/Failed.Show.S01E01',
             2048, 0, 'completed', 'failed')",
    )
    .bind(client)
    .bind(failed_hash.to_uppercase())
    .execute(&pool)
    .await
    .unwrap();

    let page = signed_in(&app, "GET", "/activity/cleanup?run=1", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains("Failed.Show.S01E01") && page.body.contains("Never imported"),
        "what Denkeeper tracked is still offered: {}",
        page.body
    );
    assert!(
        !page.body.contains("Someone.Elses.Download")
            && !page.body.contains("Not grabbed by Denkeeper"),
        "no stranger without a category: {}",
        page.body
    );
}

/// A long cleanup list (D197): pages of 50 in a stable order, the
/// reason filter with counts, a page picked at once, and Clean All taking
/// every item the filter shows, past the first page, to the confirmation,
/// which names each one for the removal.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_long_cleanup_list_pages_filters_and_cleans_all(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let folder = tempfile::tempdir().unwrap();
    let downloads = folder.path().join("downloads");
    std::fs::create_dir(&downloads).unwrap();
    let dir = downloads.to_string_lossy().into_owned();
    let fake = FakeTransmission::start().await;
    let mut settings = fake.settings();
    settings.insert("tvDirectory".to_owned(), json!(dir));
    let client = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Transmission".to_owned(),
            implementation: "Transmission".to_owned(),
            config_contract: "TransmissionSettings".to_owned(),
            settings,
            enable: true,
            protocol: "torrent".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let unknown_hash = "c".repeat(40);
    fake.with(|state| {
        state.torrents = vec![json!({
            "hashString": unknown_hash, "name": "Unknown.Show.S01E01", "downloadDir": dir,
            "status": 6, "isFinished": true, "totalSize": 2048, "leftUntilDone": 0,
            "labels": [], "eta": -1, "addedDate": 1_700_000_000, "secondsSeeding": 60,
            "downloadedEver": 2048, "uploadedEver": 0})];
    });
    std::fs::write(downloads.join("Unknown.Show.S01E01"), b"x").unwrap();
    for number in 0..60 {
        std::fs::write(downloads.join(format!("stray-{number:02}.part")), b"1234").unwrap();
    }

    let first = signed_in(&app, "GET", "/activity/cleanup?run=1", &cookie, None).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    let boxes = |body: &str| body.matches(r#"type="checkbox" name="item""#).count();
    assert_eq!(boxes(&first.body), 50, "a page holds 50");
    assert!(first.body.contains("Page 1 of 2"), "{}", first.body);
    assert!(
        html::has_link(&first.body, "/activity/cleanup?run=1&page=2"),
        "without script the pager opens with the list: {}",
        first.body
    );
    for (href, text) in [
        (
            "/activity/cleanup?reason=leftover&run=1",
            "Leftover in the download folder (60)",
        ),
        (
            "/activity/cleanup?reason=unknown&run=1",
            "Not grabbed by Denkeeper (1)",
        ),
        ("/activity/cleanup?run=1&pick=page", "Pick All on This Page"),
    ] {
        assert!(
            html::has_link_text(&first.body, href, text),
            "{href} {text}\n{}",
            first.body
        );
    }
    assert!(
        html::has_text(&first.body, "span", "count", "61"),
        "{}",
        first.body
    );
    for text in ["<strong>All (61)</strong>", "Clean All 61"] {
        assert!(first.body.contains(text), "{text}\n{}", first.body);
    }
    assert!(!first.body.contains(" checked"), "nothing picked yet");
    // Leftovers rank after downloads not grabbed: page 1 opens with the
    // unknown download, page 2 holds the last eleven strays.
    assert!(first.body.contains("Unknown.Show.S01E01"), "{}", first.body);
    let second = signed_in(&app, "GET", "/activity/cleanup?page=2&run=1", &cookie, None).await;
    assert_eq!(boxes(&second.body), 11, "{}", second.body);
    assert!(
        second.body.contains("stray-59.part") && !second.body.contains("stray-48.part"),
        "page 2 holds the last eleven strays, from stray-59 down: {}",
        second.body
    );
    // The fragment the script fetches keeps the plain addresses, which
    // open the page and fetch the list again.
    let fragment = signed_in(
        &app,
        "GET",
        "/activity/cleanup?page=2&list=1",
        &cookie,
        None,
    )
    .await;
    assert_eq!(fragment.status, StatusCode::OK, "{}", fragment.body);
    for (href, text) in [
        ("/activity/cleanup?page=1", "Previous"),
        (
            "/activity/cleanup?reason=leftover",
            "Leftover in the download folder (60)",
        ),
        (
            "/activity/cleanup?page=2&pick=page",
            "Pick All on This Page",
        ),
    ] {
        assert!(
            html::has_link_text(&fragment.body, href, text),
            "{href} {text}\n{}",
            fragment.body
        );
    }
    assert!(
        !fragment.body.contains("run=1"),
        "no link of the fragment carries run=1: {}",
        fragment.body
    );
    let beyond = signed_in(&app, "GET", "/activity/cleanup?page=9&run=1", &cookie, None).await;
    assert!(
        beyond.body.contains("Page 2 of 2"),
        "a page past the end shows the last"
    );

    let picked = signed_in(
        &app,
        "GET",
        "/activity/cleanup?page=2&pick=page&run=1",
        &cookie,
        None,
    )
    .await;
    assert_eq!(
        picked.body.matches(" checked").count(),
        11,
        "{}",
        picked.body
    );
    assert!(
        html::has_link_text(
            &picked.body,
            "/activity/cleanup?run=1&page=2",
            "Unpick This Page"
        ),
        "{}",
        picked.body
    );

    let leftovers = signed_in(
        &app,
        "GET",
        "/activity/cleanup?reason=leftover&run=1",
        &cookie,
        None,
    )
    .await;
    assert!(
        html::has_text(&leftovers.body, "span", "count", "60")
            && html::input_value(&leftovers.body, "reason").as_deref() == Some("leftover")
            && leftovers
                .body
                .contains(r#"href="/activity/cleanup?reason=leftover&#38;run=1&#38;page=2""#)
            && !leftovers.body.contains("Unknown.Show.S01E01"),
        "{}",
        leftovers.body
    );

    // Clean All for the leftovers: every one of them, none of the rest.
    let confirm = signed_in(
        &app,
        "POST",
        "/activity/cleanup/confirm",
        &cookie,
        Some("all=yes&reason=leftover"),
    )
    .await;
    assert_eq!(confirm.status, StatusCode::OK, "{}", confirm.body);
    assert!(
        confirm.body.contains("Remove 60 item(s)?"),
        "{}",
        confirm.body
    );
    assert_eq!(
        confirm.body.matches(r#"type="hidden" name="item""#).count(),
        60,
        "the removal names each"
    );
    assert!(
        !confirm.body.contains("Unknown.Show.S01E01"),
        "not a leftover"
    );
    assert!(
        fake.calls("torrent-remove").is_empty() && downloads.join("stray-00.part").exists(),
        "nothing goes before the removal is confirmed"
    );
    let form: String = std::iter::once("confirm=yes".to_owned())
        .chain((0..60).map(|number| {
            let key = format!("l:{client}:{dir}/stray-{number:02}.part");
            format!(
                "item={}",
                form_urlencoded::byte_serialize(key.as_bytes()).collect::<String>()
            )
        }))
        .collect::<Vec<_>>()
        .join("&");
    // More than ten go in the background (D256): the page follows the
    // command, which holds every key before anything is removed.
    let queued = signed_in(
        &app,
        "POST",
        "/activity/cleanup/remove",
        &cookie,
        Some(&form),
    )
    .await;
    let location = queued.location.clone().unwrap_or_default();
    let id: i32 = location
        .strip_prefix("/activity/cleanup?task=")
        .and_then(|id| id.parse().ok())
        .unwrap_or_else(|| panic!("follows the command: {location} {}", queued.body));
    assert!(
        downloads.join("stray-00.part").exists(),
        "nothing goes while the request waits"
    );
    let again = signed_in(
        &app,
        "POST",
        "/activity/cleanup/remove",
        &cookie,
        Some(&form),
    )
    .await;
    assert_eq!(
        again.location, queued.location,
        "a second press follows the same command"
    );
    let waiting = signed_in(&app, "GET", &location, &cookie, None).await;
    assert_eq!(waiting.status, StatusCode::OK, "{}", waiting.body);
    for text in [
        "Removing 60 item(s)",
        "Waiting to start",
        "you can leave this page",
    ] {
        assert!(waiting.body.contains(text), "{text}\n{}", waiting.body);
    }
    assert!(
        waiting.body.contains(r#"data-live="commands""#)
            && !waiting.body.contains("data-search-results"),
        "it follows the command, not the list: {}",
        waiting.body
    );
    let owner = uuid::Uuid::new_v4();
    let started = denkeeper_db::commands::claim(&pool, owner, std::time::Duration::from_secs(60))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(started.id, id, "the cleanup is the command queued");
    denkeeper_db::commands::progress(&pool, id, &cleanup::progress_message(20, 60, 0))
        .await
        .unwrap();
    let running = signed_in(&app, "GET", &location, &cookie, None).await;
    assert!(
        running.body.contains("20 of 60 (33%)") && running.body.contains("width: 33%"),
        "{}",
        running.body
    );
    let message = cleanup::clean_up_downloads(&pool, &started)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(message, "Removed 60", "the command's report");
    assert!(
        !downloads.join("stray-59.part").exists(),
        "the second page's went too"
    );
    denkeeper_db::commands::finish(
        &pool,
        id,
        owner,
        started.attempts,
        &denkeeper_db::commands::Outcome::Completed {
            message: Some(message),
        },
    )
    .await
    .unwrap();
    let finished = signed_in(&app, "GET", &location, &cookie, None).await;
    for text in ["Cleanup finished", "Removed 60", "Back to the list"] {
        assert!(finished.body.contains(text), "{text}\n{}", finished.body);
    }
    assert!(
        !finished.body.contains("data-live-every"),
        "a finished cleanup stops being polled: {}",
        finished.body
    );
    // Run again, as after a restart, it finds them gone and leaves them.
    let rerun = cleanup::clean_up_downloads(&pool, &started).await.unwrap();
    assert_eq!(
        rerun.as_deref(),
        Some("Removed 0; 60 no longer on the list, left alone")
    );
    assert!(
        downloads.join("Unknown.Show.S01E01").exists(),
        "outside the filter"
    );
    assert!(
        fake.calls("torrent-remove").is_empty(),
        "no download was removed"
    );

    // Clean All over every reason takes what's left.
    let all = signed_in(
        &app,
        "POST",
        "/activity/cleanup/confirm",
        &cookie,
        Some("all=yes&reason="),
    )
    .await;
    assert!(all.body.contains("Remove 1 item(s)?"), "{}", all.body);
}

/// Music > Library Import's leftovers (D198) on the cleanup list: under
/// their own reason and the music library, a row whose file is gone
/// left off (and dropped by the removal, never by showing the list),
/// Clean All taking them to the confirmation, and the removal deleting
/// the files, their rows (a disk scan's unmapped record too, D228) and
/// the folders they emptied.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn library_import_leftovers_are_listed_and_removed(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().join("music");
    let copy = root.join("First").join("Opus");
    std::fs::create_dir_all(&copy).unwrap();
    let quality = denkeeper_db::music::music_quality_profiles(&pool)
        .await
        .unwrap()[0]
        .id;
    let metadata = denkeeper_db::music::music_metadata_profiles(&pool)
        .await
        .unwrap()[0]
        .id;
    denkeeper_db::music::insert_music_root_folder(
        &pool,
        &root.to_string_lossy(),
        &denkeeper_db::music::MusicRootFolderSettings {
            name: "Music".to_owned(),
            default_metadata_profile_id: metadata,
            default_quality_profile_id: quality,
            default_monitor_option: "all".to_owned(),
            default_new_item_monitor_option: "all".to_owned(),
            default_tags: Vec::new(),
        },
    )
    .await
    .unwrap();
    // The album whose library files they copy: two tracks, each with one.
    let artist_path = root.join("Made Up Band");
    let album_id: i32 = sqlx::query_scalar(
        "WITH m AS (INSERT INTO artist_metadata (foreign_artist_id, name, sort_name)
                    VALUES ('cleanup-artist', 'Made Up Band', 'Made Up Band') RETURNING id),
              a AS (INSERT INTO artists (artist_metadata_id, clean_name, sort_name, path,
                                         quality_profile_id, metadata_profile_id)
                    SELECT m.id, 'madeupband', 'Made Up Band', $1, $2, $3 FROM m)
         INSERT INTO albums (artist_metadata_id, foreign_album_id, title, clean_title, album_type)
         SELECT m.id, 'cleanup-album', 'First', 'first', 'Album' FROM m
         RETURNING id",
    )
    .bind(artist_path.to_string_lossy().into_owned())
    .bind(quality)
    .bind(metadata)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "WITH r AS (INSERT INTO album_releases (album_id, foreign_release_id, title, status,
                                                track_count, monitored)
                    VALUES ($1, 'cleanup-release', 'First', 'Official', 2, true) RETURNING id)
         INSERT INTO tracks (album_release_id, foreign_track_id, foreign_recording_id,
                             artist_metadata_id, track_number, absolute_track_number, title,
                             medium_number)
         SELECT r.id, 'cleanup-t' || n, 'cleanup-r' || n,
                (SELECT artist_metadata_id FROM albums WHERE id = $1), n::text, n, 'Song ' || n, 1
         FROM r, generate_series(1, 2) n",
    )
    .bind(album_id)
    .execute(&pool)
    .await
    .unwrap();
    let track_ids: Vec<i32> =
        sqlx::query_scalar("SELECT id FROM tracks ORDER BY absolute_track_number")
            .fetch_all(&pool)
            .await
            .unwrap();
    for (at, track_id) in track_ids.iter().enumerate() {
        sqlx::query(
            "WITH f AS (INSERT INTO track_files (album_id, path, size, modified, quality_id)
                        VALUES ($1, $2, 4, now(),
                                (SELECT min(quality) FROM music_quality_definitions))
                        RETURNING id)
             UPDATE tracks SET track_file_id = (SELECT id FROM f) WHERE id = $3",
        )
        .bind(album_id)
        .bind(
            artist_path
                .join("First")
                .join(format!("0{}.flac", at + 1))
                .to_string_lossy()
                .into_owned(),
        )
        .bind(*track_id)
        .execute(&pool)
        .await
        .unwrap();
    }
    let mut leftovers = Vec::new();
    for name in ["01.opus", "02.opus"] {
        let path = copy.join(name);
        std::fs::write(&path, b"1234").unwrap();
        leftovers.push(path);
    }
    std::fs::write(copy.join("Thumbs.db"), b"x").unwrap();
    leftovers.push(root.join("Gone").join("03.opus"));
    let rows: Vec<denkeeper_db::music::NewMusicLeftover> = leftovers
        .iter()
        .zip([track_ids[0], track_ids[1], track_ids[0]])
        .map(|(path, track_id)| denkeeper_db::music::NewMusicLeftover {
            path: path.to_string_lossy().into_owned(),
            size: 4,
            album_id: Some(album_id),
            track_id,
            reason: "A better copy is in the library".to_owned(),
        })
        .collect();
    denkeeper_db::music::add_music_leftovers(&pool, &rows)
        .await
        .unwrap();
    // D228: a disk scan recorded the first as an unmapped file.
    sqlx::query(
        "INSERT INTO track_files (album_id, path, size, modified, quality_id)
         VALUES (NULL, $1, 4, now(), (SELECT min(quality) FROM music_quality_definitions))",
    )
    .bind(leftovers[0].to_string_lossy().into_owned())
    .execute(&pool)
    .await
    .unwrap();

    let page = signed_in(&app, "GET", "/activity/cleanup?run=1", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    // One reason only: the filter isn't shown (D197).
    assert!(
        html::has_text(&page.body, "span", "count", "2")
            && html::has_cell(&page.body, "A better copy is in the library"),
        "{}",
        page.body
    );
    for text in ["Music library", "01.opus", "02.opus"] {
        assert!(page.body.contains(text), "{text}\n{}", page.body);
    }
    assert!(!page.body.contains("03.opus"), "its file is gone");
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM music_library_leftovers ORDER BY path")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(
        ids.len(),
        3,
        "showing the list drops no row, not even the gone file's"
    );
    // By path: the two listed copies, then the gone file's.
    let ids = &ids[..2];

    let confirm = signed_in(
        &app,
        "POST",
        "/activity/cleanup/confirm",
        &cookie,
        Some("all=yes&reason=betterCopy"),
    )
    .await;
    assert!(
        confirm.body.contains("Remove 2 item(s)?"),
        "{}",
        confirm.body
    );
    for id in ids {
        assert!(
            html::input_values(&confirm.body, "item").contains(&format!("m:{id}")),
            "{}",
            confirm.body
        );
    }
    assert!(
        leftovers[0].exists(),
        "nothing goes before the removal is confirmed"
    );
    let form = format!("confirm=yes&item=m%3A{}&item=m%3A{}", ids[0], ids[1]);
    let done = signed_in(
        &app,
        "POST",
        "/activity/cleanup/remove",
        &cookie,
        Some(&form),
    )
    .await;
    assert_eq!(
        done.location.as_deref(),
        Some("/activity/cleanup?removed=2&failed=0&skipped=0"),
        "{}",
        done.body
    );
    assert!(
        !leftovers[0].exists() && !leftovers[1].exists(),
        "the files are deleted"
    );
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM music_library_leftovers")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "and their rows");
    let unmapped: i64 =
        sqlx::query_scalar("SELECT count(*) FROM track_files WHERE album_id IS NULL")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(unmapped, 0, "and the disk scan's record of the first");
    assert!(
        !root.join("First").exists(),
        "the folders they emptied go, a thumbnail cache with them"
    );
    assert!(root.is_dir(), "the root folder stays");
}

/// D216: a download whose library copy Denkeeper made by a reflink (a
/// plain copy stands in: neither shares the download's inode) is kept off
/// the list while its record's library file is there. A record whose
/// library file is gone protects nothing; showing the page leaves it,
/// and the removal forgets it.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn cleanup_keeps_downloads_denkeeper_reflinked(pool: PgPool) {
    use std::os::unix::fs::MetadataExt;
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let folder = tempfile::tempdir().unwrap();
    let downloads = folder.path().join("downloads");
    let library = folder.path().join("library");
    std::fs::create_dir(&downloads).unwrap();
    std::fs::create_dir(&library).unwrap();
    let dir = downloads.to_string_lossy().into_owned();
    let fake = FakeTransmission::start().await;
    let mut settings = fake.settings();
    settings.insert("tvDirectory".to_owned(), json!(dir));
    let client = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Transmission".to_owned(),
            implementation: "Transmission".to_owned(),
            config_contract: "TransmissionSettings".to_owned(),
            settings,
            enable: true,
            protocol: "torrent".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let torrent = |hash: &str, name: &str| {
        json!({"hashString": hash, "name": name, "downloadDir": dir, "status": 6,
               "isFinished": true, "totalSize": 5, "leftUntilDone": 0,
               "labels": [], "eta": -1, "addedDate": 1_700_000_000,
               "secondsSeeding": 7200, "downloadedEver": 5, "uploadedEver": 10})
    };
    let kept_hash = "c".repeat(40);
    let gone_hash = "d".repeat(40);
    fake.with(|state| {
        state.torrents = vec![
            torrent(&kept_hash, "Kept.Show.S01E01.mkv"),
            torrent(&gone_hash, "Gone.Show.S01E01.mkv"),
        ];
    });
    let record = |download: &str, library_file: &std::path::Path| {
        let path = downloads.join(download);
        std::fs::write(&path, b"video").unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        denkeeper_db::downloads::ReflinkedSource {
            library_path: library_file.to_string_lossy().into_owned(),
            source_dev: meta.dev(),
            source_ino: meta.ino(),
            source_size: meta.len(),
            // No identity: each row protects by its recorded path, which
            // this test keeps or removes.
            library_dev: 0,
            library_ino: 0,
        }
    };
    let kept_copy = library.join("Kept.S01E01.mkv");
    let kept = record("Kept.Show.S01E01.mkv", &kept_copy);
    std::fs::copy(downloads.join("Kept.Show.S01E01.mkv"), &kept_copy).unwrap();
    let gone = record("Gone.Show.S01E01.mkv", &library.join("Gone.S01E01.mkv"));
    for row in [&kept, &gone] {
        denkeeper_db::downloads::record_reflinked_source(&pool, row)
            .await
            .unwrap();
    }

    let page = signed_in(&app, "GET", "/activity/cleanup?run=1", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        !page.body.contains("Kept.Show.S01E01"),
        "the reflinked download is kept: {}",
        page.body
    );
    assert!(
        page.body.contains("Gone.Show.S01E01"),
        "its library file gone, the download is listed: {}",
        page.body
    );
    assert_eq!(
        denkeeper_db::downloads::reflinked_sources(&pool)
            .await
            .unwrap()
            .len(),
        2,
        "showing the page forgets nothing"
    );

    let encode = |key: &str| form_urlencoded::byte_serialize(key.as_bytes()).collect::<String>();
    let gone_key = format!("d:{client}:{}", gone_hash.to_uppercase());
    let form = format!("confirm=yes&item={}", encode(&gone_key));
    let done = signed_in(
        &app,
        "POST",
        "/activity/cleanup/remove",
        &cookie,
        Some(&form),
    )
    .await;
    assert_eq!(
        done.location.as_deref(),
        Some("/activity/cleanup?removed=1&failed=0&skipped=0"),
        "{}",
        done.body
    );
    assert_eq!(
        denkeeper_db::downloads::reflinked_sources(&pool)
            .await
            .unwrap(),
        [kept],
        "the removal forgets the record whose library file is gone"
    );
}

/// D221: a download a tool outside Denkeeper reflinked into the library
/// has no record and no shared inode, but shares the library file's
/// blocks: Cleanup keeps it, where the filesystem makes reflinks. A plain
/// copy of the same file shares none and is listed.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn cleanup_keeps_downloads_reflinked_outside_denkeeper(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let folder = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let supported = denkeeper_test_support::fixtures::reflinks_in(folder.path());
    let downloads = folder.path().join("downloads");
    let movie_folder = folder.path().join("movies/Possible Heist (2021)");
    std::fs::create_dir_all(&downloads).unwrap();
    std::fs::create_dir_all(&movie_folder).unwrap();
    let dir = downloads.to_string_lossy().into_owned();
    let fake = FakeTransmission::start().await;
    let mut settings = fake.settings();
    settings.insert("tvDirectory".to_owned(), json!(dir));
    denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Transmission".to_owned(),
            implementation: "Transmission".to_owned(),
            config_contract: "TransmissionSettings".to_owned(),
            settings,
            enable: true,
            protocol: "torrent".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let movie: i32 = sqlx::query_scalar(
        "INSERT INTO movies (tmdb_id, title, sort_title, clean_title, title_slug, path,
                             quality_profile_id)
         VALUES (603, 'Possible Heist', 'possible heist', 'possibleheist', 'possible-heist-603',
                 $1, (SELECT min(id) FROM movie_quality_profiles))
         RETURNING id",
    )
    .bind(movie_folder.to_string_lossy().into_owned())
    .fetch_one(&pool)
    .await
    .unwrap();
    // Large enough for blocks of its own (a small file's data can sit
    // inline in its metadata), and not all one byte.
    let bytes: Vec<u8> = (0..1024 * 1024_u32).map(|n| (n % 251) as u8).collect();
    let relative = "Possible Heist (2021).mkv";
    let library_file = movie_folder.join(relative);
    std::fs::write(&library_file, &bytes).unwrap();
    sqlx::query(
        "INSERT INTO movie_files (movie_id, relative_path, size, quality_id)
         VALUES ($1, $2, $3, 19)",
    )
    .bind(movie)
    .bind(relative)
    .bind(i64::try_from(bytes.len()).unwrap())
    .execute(&pool)
    .await
    .unwrap();
    let reflinked = "Possible.Heist.2021.1080p.WEB-DL-GRP.mkv";
    let copied = "Possible.Heist.2021.720p.WEB-DL-GRP.mkv";
    std::fs::write(downloads.join(copied), &bytes).unwrap();
    if supported {
        denkeeper_server::import::reflink::clone_file(&library_file, &downloads.join(reflinked))
            .unwrap();
    }

    let page = signed_in(&app, "GET", "/activity/cleanup?run=1", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains(copied),
        "a plain copy shares no blocks and is listed: {}",
        page.body
    );
    assert!(
        !page.body.contains(reflinked),
        "the reflinked download is kept: {}",
        page.body
    );
}
