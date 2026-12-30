//! The Sonarr import (D35) against PostgreSQL and the fake TMDB
//! (`db-tests`). Needs the `sqlite3` program; each test passes without it.
#![cfg(feature = "db-tests")]
// Unwrapping is fine in tests; clippy's in-test allowance doesn't reach
// helper functions.
#![allow(clippy::unwrap_used)]

use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_server::sonarr_import::dry_run::dry_run;
use denkeeper_server::sonarr_import::test_fixture::sonarr_database;
use denkeeper_server::upstream_import::plan_item::Action;
use denkeeper_test_support::fixtures::tmdb_client;
use serde_json::json;
use sqlx::PgPool;

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_dry_run_finds_series_on_tmdb_and_writes_nothing(pool: PgPool) {
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = sonarr_database(folder.path(), "") else {
        return;
    };
    let fake = FakeTmdb::start().await;
    // One Piece has no TMDB id in Sonarr: found from its TVDB id.
    fake.serve(
        "/find/81797",
        json!({"tv_results": [{"id": 37854, "name": "One Piece", "first_air_date": "1999-10-20"}]}),
    );
    let tmdb = tmdb_client(&fake);
    let before: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM series) + (SELECT count(*) FROM tags)
              + (SELECT count(*) FROM indexers) + (SELECT count(*) FROM download_clients)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    let (data, plan) = dry_run(&pool, Some(&tmdb), &path, "sqlite3").await.unwrap();
    assert_eq!(data.series.len(), 2);
    assert_eq!(plan.series[0].tmdb_id, Some(2045), "Sonarr's own TMDB id");
    assert_eq!(
        plan.series[1].tmdb_id,
        Some(37854),
        "found from the TVDB id"
    );
    assert!(
        plan.series
            .iter()
            .all(|series| series.item.action == Action::Create),
        "a fresh library creates every series"
    );
    // A fresh Denkeeper has upstream's quality definitions (titles as
    // Sonarr's here: nothing to rename) and default profiles: Sonarr's
    // same-named profile replaces the default.
    assert!(
        plan.quality_definitions.is_empty(),
        "no quality definition needs renaming"
    );
    assert_eq!(plan.quality_profiles[0].action, Action::Update);
    let seen = fake.seen();
    assert_eq!(
        seen.len(),
        1,
        "one lookup, for the series without a TMDB id: {seen:?}"
    );

    let after: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM series) + (SELECT count(*) FROM tags)
              + (SELECT count(*) FROM indexers) + (SELECT count(*) FROM download_clients)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(after, before, "a dry run writes nothing");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn without_a_tmdb_key_only_series_with_tmdb_ids_can_come(pool: PgPool) {
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = sonarr_database(folder.path(), "") else {
        return;
    };
    let (_, plan) = dry_run(&pool, None, &path, "sqlite3").await.unwrap();
    assert_eq!(plan.series[0].item.action, Action::Create);
    assert_eq!(plan.series[1].item.action, Action::Skip);
    assert_eq!(
        plan.series[1].item.note.as_deref(),
        Some("finding it on TMDB needs a TMDB key ([metadata] tmdb_api_key)")
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn settings_come_over_and_a_second_run_changes_nothing(pool: PgPool) {
    use denkeeper_server::sonarr_import::apply_settings::apply_settings;
    use denkeeper_server::upstream_import::import_log::ImportLog;
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = sonarr_database(
        folder.path(),
        "UPDATE QualityDefinitions SET Title = 'Web 1080' WHERE Quality = 3;",
    ) else {
        return;
    };
    let mut log = ImportLog::default();
    let (data, plan) = dry_run(&pool, None, &path, "sqlite3").await.unwrap();
    let ids = apply_settings(&pool, &data, &plan, &mut log).await.unwrap();
    assert_eq!(log.failures, 0, "{:#?}", log.lines);

    let tags: Vec<String> = sqlx::query_scalar("SELECT label FROM tags ORDER BY label")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(tags, ["anime", "cartoons"]);
    assert_eq!(ids.tags.len(), 2);
    let folders: Vec<String> = sqlx::query_scalar("SELECT path FROM root_folders")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(folders, ["/tv"]);
    let title: String =
        sqlx::query_scalar("SELECT title FROM quality_definitions WHERE quality = 3")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(title, "Web 1080");

    let format = denkeeper_db::profiles::custom_formats(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|format| format.name == "x265")
        .unwrap();
    assert_eq!(format.specifications.len(), 2);
    assert_eq!(ids.custom_formats[&1], format.id);
    let profiles = denkeeper_db::profiles::quality_profiles(&pool)
        .await
        .unwrap();
    let hd: Vec<_> = profiles.iter().filter(|p| p.name == "HD-1080p").collect();
    assert_eq!(
        hd.len(),
        1,
        "Sonarr's replaces the default of the same name"
    );
    let hd = hd[0];
    assert_eq!(ids.quality_profiles[&1], hd.id);
    assert_eq!((hd.cutoff, hd.cutoff_format_score), (1000, 50));
    assert_eq!(hd.format_items.len(), 1);
    assert_eq!(
        (hd.format_items[0].format_id, hd.format_items[0].score),
        (format.id, -100)
    );
    let sdtv = hd
        .items
        .iter()
        .find(|item| item.quality.is_some_and(|quality| quality.id == 1))
        .unwrap();
    assert_eq!(
        sdtv.max_size,
        Some(100.0),
        "v4's sizes came with the profile"
    );

    let counts = |pool: PgPool| async move {
        sqlx::query_as::<_, (i64, i64, i64, i64)>(
            "SELECT (SELECT count(*) FROM tags), (SELECT count(*) FROM root_folders),
                    (SELECT count(*) FROM custom_formats), (SELECT count(*) FROM quality_profiles)",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    let first = counts(pool.clone()).await;
    let mut again = ImportLog::default();
    let (data, plan) = dry_run(&pool, None, &path, "sqlite3").await.unwrap();
    apply_settings(&pool, &data, &plan, &mut again)
        .await
        .unwrap();
    assert_eq!(again.failures, 0, "{:#?}", again.lines);
    assert_eq!(counts(pool).await, first, "a second import adds nothing");
}

/// TMDB's side of the fixture's two series (fictional data shaped like
/// TMDB's): Kim Possible (2045) with seasons 0 and 1, One Piece (37854,
/// found from TVDB id 81797) with one episode.
fn serve_series(fake: &FakeTmdb) {
    let episode = |id: i64, season: i32, number: i32, date: &str| {
        json!({"id": id, "season_number": season, "episode_number": number,
               "name": format!("Episode {id}"), "air_date": date, "runtime": 22})
    };
    fake.serve(
        "/tv/2045",
        json!({"id": 2045, "name": "Kim Possible", "original_name": "Kim Possible",
               "status": "Ended", "first_air_date": "2002-06-07",
               "seasons": [{"season_number": 0}, {"season_number": 1}],
               "external_ids": {"tvdb_id": 77808}, "episode_groups": {"results": []}}),
    );
    fake.serve(
        "/tv/2045/season/0",
        json!({"season_number": 0, "episodes": [episode(5000, 0, 1, "2003-01-01")]}),
    );
    fake.serve(
        "/tv/2045/season/1",
        json!({"season_number": 1, "episodes": [
            episode(5101, 1, 1, "2002-06-07"), episode(5102, 1, 2, "2002-06-14"),
            episode(5103, 1, 3, "2002-06-21")]}),
    );
    fake.serve(
        "/find/81797",
        json!({"tv_results": [{"id": 37854, "name": "One Piece", "first_air_date": "1999-10-20"}]}),
    );
    fake.serve(
        "/tv/37854",
        json!({"id": 37854, "name": "One Piece", "original_name": "One Piece",
               "status": "Returning Series", "first_air_date": "1999-10-20",
               "seasons": [{"season_number": 1}],
               "external_ids": {"tvdb_id": 81797}, "episode_groups": {"results": []}}),
    );
    fake.serve(
        "/tv/37854/season/1",
        json!({"season_number": 1, "episodes": [episode(6101, 1, 1, "1999-10-20")]}),
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn series_come_over_with_monitoring_and_files(pool: PgPool) {
    use denkeeper_server::sonarr_import::apply_library::apply_library;
    use denkeeper_server::sonarr_import::apply_settings::apply_settings;
    use denkeeper_server::upstream_import::import_log::ImportLog;
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = sonarr_database(folder.path(), "") else {
        return;
    };
    let fake = FakeTmdb::start().await;
    serve_series(&fake);
    let tmdb = tmdb_client(&fake);
    let mut log = ImportLog::default();
    let (data, plan) = dry_run(&pool, Some(&tmdb), &path, "sqlite3").await.unwrap();
    let ids = apply_settings(&pool, &data, &plan, &mut log).await.unwrap();
    apply_library(&pool, Some(&tmdb), &data, &plan, &ids, &mut log)
        .await
        .unwrap();
    assert_eq!(log.failures, 0, "{:#?}", log.lines);
    assert!(
        log.lines.contains(
            &"Kim Possible added: 3 of 3 episodes matched, 1 of 1 files linked".to_owned()
        ),
        "{:#?}",
        log.lines
    );

    let (kim, kim_path, kim_profile, kim_added): (i32, String, String, String) = sqlx::query_as(
        "SELECT s.id, s.path, p.name, to_char(s.added AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS')
         FROM series s JOIN quality_profiles p ON p.id = s.quality_profile_id
         WHERE s.title = 'Kim Possible'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (kim_path.as_str(), kim_profile.as_str(), kim_added.as_str()),
        ("/tv/Kim Possible", "HD-1080p", "2023-04-05 06:07:08"),
        "Sonarr's path, profile and added date"
    );
    let tags: Vec<String> = sqlx::query_scalar(
        "SELECT t.label FROM series_tags st JOIN tags t ON t.id = st.tag_id WHERE st.series_id = $1",
    )
    .bind(kim)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(tags, ["cartoons"]);

    // Sonarr: season 0 unmonitored, S01E03 unmonitored, the rest monitored.
    let monitored: Vec<(i32, i32, bool)> = sqlx::query_as(
        "SELECT display_season_number, display_episode_number, monitored FROM episodes
         WHERE series_id = $1 ORDER BY 1, 2",
    )
    .bind(kim)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        monitored,
        [(0, 1, false), (1, 1, true), (1, 2, true), (1, 3, false)]
    );

    // One file holding S01E01 and S01E02, with Sonarr's quality.
    let files: Vec<(String, i64, serde_json::Value, Option<String>)> = sqlx::query_as(
        "SELECT relative_path, size, quality, release_group FROM episode_files WHERE series_id = $1",
    )
    .bind(kim)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].0, "Season 01/Kim Possible - S01E01-E02.mkv");
    assert_eq!(files[0].1, 734_003_200);
    assert_eq!(files[0].2["quality"]["name"], "WEBDL-1080p");
    assert_eq!(files[0].2["revision"]["version"], 2);
    assert_eq!(files[0].2["revision"]["isRepack"], true);
    assert_eq!(files[0].3.as_deref(), Some("GRP"));
    // And Sonarr's languages, dates, origin, release type and flags.
    let kept: (serde_json::Value, String, Option<String>, String, i32) = sqlx::query_as(
        "SELECT languages, to_char(date_added AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS'),
                original_file_path, release_type, indexer_flags
         FROM episode_files WHERE series_id = $1",
    )
    .bind(kim)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        kept,
        (
            json!([{"id": 1, "name": "English"}]),
            "2023-04-05 06:10:00".to_owned(),
            Some("Kim.Possible.S01E01E02.1080p.WEB-DL-GRP/kp.mkv".to_owned()),
            "multiEpisode".to_owned(),
            9
        ),
        "the file keeps what Sonarr recorded"
    );
    let with_file: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM episodes WHERE series_id = $1 AND episode_file_id IS NOT NULL",
    )
    .bind(kim)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(with_file, 2);

    let (piece_type, piece_new): (String, String) = sqlx::query_as(
        "SELECT series_type::text, monitor_new_items FROM series WHERE title = 'One Piece'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((piece_type.as_str(), piece_new.as_str()), ("anime", "none"));

    // Again: both series are there now, so nothing is added.
    let mut again = ImportLog::default();
    let (data, plan) = dry_run(&pool, Some(&tmdb), &path, "sqlite3").await.unwrap();
    assert!(
        plan.series
            .iter()
            .all(|series| series.item.action == Action::Skip),
        "a second import skips the series already there"
    );
    let ids = apply_settings(&pool, &data, &plan, &mut again)
        .await
        .unwrap();
    apply_library(&pool, Some(&tmdb), &data, &plan, &ids, &mut again)
        .await
        .unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM series")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 2);

    // Each added series' refresh is queued, as for any added series (D35),
    // once: the second run added nothing.
    let refreshed: Vec<serde_json::Value> = sqlx::query_scalar(
        "SELECT body -> 'seriesIds' FROM commands WHERE name = 'RefreshSeries' ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(refreshed.len(), 2, "one per series: {refreshed:?}");
    assert!(
        refreshed.contains(&json!([kim])),
        "Kim Possible's refresh: {refreshed:?}"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn indexers_and_download_clients_come_over_as_the_api_saves_them(pool: PgPool) {
    use denkeeper_server::sonarr_import::apply_providers::apply_providers;
    use denkeeper_server::sonarr_import::apply_settings::apply_settings;
    use denkeeper_server::upstream_import::import_log::ImportLog;
    let folder = tempfile::tempdir().unwrap();
    let mapped = tempfile::tempdir().unwrap();
    let local = mapped.path().to_str().unwrap().to_owned();
    let Some(path) = sonarr_database(
        folder.path(),
        &r#"INSERT INTO Indexers (Id, Name, Implementation, Settings, ConfigContract, EnableRss,
                                 EnableAutomaticSearch, EnableInteractiveSearch, Priority, Tags,
                                 DownloadClientId)
           VALUES (2, 'Jackett anime', 'Torznab',
             '{"baseUrl":"http://jackett:9117/api/v2.0/indexers/nyaa/results/torznab/","apiPath":"/api","apiKey":"not-a-real-key","categories":[],"animeCategories":[5070]}',
             'TorznabSettings', 1, 0, 1, 10, '[1]', 1);
           INSERT INTO DelayProfiles (Id, EnableUsenet, EnableTorrent, PreferredProtocol,
                                      UsenetDelay, TorrentDelay, "Order", Tags,
                                      BypassIfHighestQuality, BypassIfAboveCustomFormatScore,
                                      MinimumCustomFormatScore)
           VALUES (3, 0, 1, 2, 0, 60, 0, '[1]', 1, 1, 25);
           INSERT INTO ReleaseProfiles (Id, Required, Ignored, Tags, Enabled, IndexerId, Name)
           VALUES (1, '["720p","/\\b1080p\\b/i"]', '["CAM"]', '[2]', 1, 2, 'HD only'),
                  (2, '[]', '[]', '[]', 1, 0, NULL),
                  (3, '[]', '["HDTV"]', '[]', 1, 9, 'Gone indexer');
           INSERT INTO RemotePathMappings (Id, Host, RemotePath, LocalPath)
           VALUES (1, 'transmission', '/downloads/', 'LOCAL'),
                  (2, 'transmission', '/other/', '/no/such/folder/');
           INSERT INTO NamingConfig (Id, MultiEpisodeStyle, RenameEpisodes, StandardEpisodeFormat,
                                     DailyEpisodeFormat, SeasonFolderFormat, SeriesFolderFormat,
                                     AnimeEpisodeFormat, ReplaceIllegalCharacters,
                                     SpecialsFolderFormat, ColonReplacementFormat,
                                     CustomColonReplacementFormat)
           VALUES (1, 2, 1, '{Series.Title}.S{season:00}E{episode:00}.{Episode.Title}',
                   '{Series Title} - {Air-Date}', 'S{season:00}', '{Series TitleYear}',
                   '{Series Title} - {absolute:000}', 1, 'Specials', 0, '');
           INSERT INTO ImportLists (Id, Name, Implementation, Settings, ConfigContract,
                                    EnableAutomaticAdd, RootFolderPath, ShouldMonitor,
                                    QualityProfileId, Tags, SeriesType, SeasonFolder,
                                    SearchForMissingEpisodes, MonitorNewItems)
           VALUES (1, 'My list', 'CustomImport', '{"baseUrl":"https://list.invalid/shows"}',
                   'CustomSettings', 1, '/tv', 8, 1, '[2]', 2, 1, 0, 1),
                  (2, 'Trakt', 'TraktListImport', '{}', 'TraktListSettings', 1, '/tv', 1, 1,
                   '[]', 0, 1, 1, 0);
           INSERT INTO ImportListExclusions (Id, TvdbId, Title)
           VALUES (1, 81189, 'Breaking Bad'), (2, 0, 'Nothing');"#.replace("LOCAL", &local),
    ) else {
        return;
    };
    let mut log = ImportLog::default();
    let (data, plan) = dry_run(&pool, None, &path, "sqlite3").await.unwrap();
    let ids = apply_settings(&pool, &data, &plan, &mut log).await.unwrap();
    apply_providers(&pool, &data, &plan, &ids, &mut log)
        .await
        .unwrap();
    assert_eq!(log.failures, 0, "{:#?}", log.lines);

    let clients =
        denkeeper_db::downloads::download_clients(&pool, denkeeper_profiles::Library::Series)
            .await
            .unwrap();
    assert_eq!(clients.len(), 1);
    let transmission = &clients[0].definition;
    assert_eq!(
        transmission.settings["recentTvPriority"], 0,
        "\"last\" is option 0"
    );
    assert_eq!(
        transmission.settings["olderTvPriority"], 1,
        "\"first\" is option 1"
    );
    assert_eq!(transmission.settings["password"], "not-a-real-password");
    assert!(
        transmission.remove_completed_downloads && !transmission.remove_failed_downloads,
        "the client removes completed downloads but not failed ones"
    );

    let indexers = denkeeper_db::indexers::indexers(&pool, denkeeper_profiles::Library::Series)
        .await
        .unwrap();
    assert_eq!(indexers.len(), 2);
    let jackett = &indexers[0].definition;
    assert_eq!(jackett.settings["apiKey"], "not-a-real-key");
    assert_eq!(jackett.settings["seedCriteria.seedRatio"], 1.5);
    assert_eq!(jackett.download_client_id, None);
    let anime = &indexers[1].definition;
    assert_eq!(
        anime.download_client_id,
        Some(clients[0].id),
        "Sonarr's client 1 is ours"
    );
    assert_eq!(anime.tags, [ids.tags[&1]]);
    assert!(
        !anime.enable_automatic_search,
        "the anime indexer keeps automatic search off"
    );
    assert_eq!(anime.priority, 10);

    // Delay profiles: Sonarr's default updates ours, a tagged one is added
    // after it in Sonarr's order; the untagged extra is skipped.
    let delays = denkeeper_db::profiles::delay_profiles(&pool).await.unwrap();
    #[expect(clippy::type_complexity, reason = "a test's summary")]
    let summary: Vec<(i32, bool, &str, i32, i32, Vec<i32>)> = delays
        .iter()
        .map(|p| {
            (
                p.id,
                p.enable_usenet,
                p.preferred_protocol.as_str(),
                p.torrent_delay,
                p.minimum_custom_format_score,
                p.tags.clone(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (1, true, "usenet", 120, 0, vec![]),
            (2, false, "torrent", 60, 25, vec![ids.tags[&1]]),
        ]
    );
    assert_eq!(
        plan.delay_profiles
            .iter()
            .map(|item| item.action)
            .collect::<Vec<_>>(),
        [Action::Create, Action::Skip, Action::Update]
    );

    // Discord comes over with its events and tag; Plex isn't ported.
    assert_eq!(plan.connections[1].action, Action::Skip);
    let connections =
        denkeeper_db::connections::connections(&pool, denkeeper_profiles::Library::Series)
            .await
            .unwrap();
    assert_eq!(connections.len(), 1);
    let discord = &connections[0].definition;
    assert_eq!(discord.implementation, "Discord");
    assert_eq!(
        discord.events,
        ["Grab", "Download", "Upgrade", "HealthIssue"]
    );
    assert!(
        !discord.include_health_warnings,
        "the Discord connection keeps health warnings off"
    );
    assert_eq!(discord.tags, [ids.tags[&2]]);
    assert_eq!(discord.settings["grabFields"], json!([0, 1, 2]));
    assert_eq!(
        discord.settings["webHookUrl"],
        "https://discord.invalid/api/webhooks/1/not-a-real-token"
    );
    assert!(
        log.lines.iter().all(|line| !line.contains("not-a-real")),
        "keys never reach the log"
    );

    // Release profiles (D40): Sonarr's indexer 2 is ours; an empty one
    // restricts nothing; one for an indexer that didn't come is disabled.
    assert_eq!(
        plan.release_profiles
            .iter()
            .map(|item| item.action)
            .collect::<Vec<_>>(),
        [Action::Create, Action::Skip, Action::Create]
    );
    let releases = denkeeper_db::profiles::release_profiles(&pool)
        .await
        .unwrap();
    assert_eq!(releases.len(), 2);
    let hd = &releases[0];
    assert_eq!(hd.name.as_deref(), Some("HD only"));
    assert_eq!(hd.required, ["720p", "/\\b1080p\\b/i"]);
    assert_eq!(hd.ignored, ["CAM"]);
    assert_eq!(hd.tags, [ids.tags[&2]]);
    assert_eq!(hd.indexer_ids, [indexers[1].id]);
    assert!(hd.enabled, "the HD only release profile stays enabled");
    let gone = &releases[1];
    assert!(
        !gone.enabled && gone.indexer_ids.is_empty(),
        "the release profile of a gone indexer comes disabled and unlinked"
    );

    // Naming settings (D42): Sonarr's replace ours.
    let naming = denkeeper_db::naming_settings::naming_config(&pool)
        .await
        .unwrap();
    assert!(
        naming.rename_episodes,
        "Sonarr's naming settings turn episode renaming on"
    );
    assert_eq!(
        naming.standard_episode_format,
        "{Series.Title}.S{season:00}E{episode:00}.{Episode.Title}"
    );
    assert_eq!(naming.season_folder_format, "S{season:00}");
    assert_eq!(
        naming.multi_episode_style,
        denkeeper_organizer::MultiEpisodeStyle::Repeat
    );
    assert_eq!(
        naming.colon_replacement,
        denkeeper_organizer::ColonReplacement::Delete
    );

    // Import lists (D45): Trakt isn't ported.
    assert_eq!(
        plan.import_lists
            .iter()
            .map(|item| item.action)
            .collect::<Vec<_>>(),
        [Action::Create, Action::Skip]
    );
    let lists = denkeeper_db::import_lists::import_lists(&pool)
        .await
        .unwrap();
    assert_eq!(lists.len(), 1);
    let list = &lists[0].definition;
    assert_eq!(list.settings["baseUrl"], "https://list.invalid/shows");
    assert_eq!(
        (
            list.should_monitor.as_str(),
            list.series_type.as_str(),
            list.monitor_new_items.as_str()
        ),
        ("pilot", "anime", "none")
    );
    assert!(
        list.enable_automatic_add && !list.search_for_missing_episodes,
        "the list adds automatically and does not search for missing episodes"
    );
    assert_eq!(list.tags, [ids.tags[&2]]);

    // Import list exclusions (D46): by TVDB id, once.
    assert_eq!(
        plan.import_list_exclusions
            .iter()
            .map(|item| item.action)
            .collect::<Vec<_>>(),
        [Action::Create, Action::Skip]
    );
    let exclusions = denkeeper_db::import_lists::exclusions(&pool).await.unwrap();
    assert_eq!(
        exclusions
            .iter()
            .map(|row| (row.tvdb_id, row.title.as_str()))
            .collect::<Vec<_>>(),
        [(Some(81189), "Breaking Bad")]
    );

    // Remote path mappings (D41): a local folder missing here is skipped.
    assert_eq!(
        plan.remote_path_mappings
            .iter()
            .map(|item| item.action)
            .collect::<Vec<_>>(),
        [Action::Create, Action::Skip]
    );
    let mappings = denkeeper_db::downloads::remote_path_mappings(&pool)
        .await
        .unwrap();
    assert_eq!(mappings.len(), 1);
    assert_eq!(
        (
            mappings[0].remote_path.as_str(),
            mappings[0].local_path.clone()
        ),
        ("/downloads/", format!("{local}/"))
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_import_command_reports_as_its_message(pool: PgPool) {
    use denkeeper_db::commands::{self, Priority, Trigger};
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = sonarr_database(folder.path(), "") else {
        return;
    };
    let server_folders = denkeeper_test_support::app::TestFolders::new();
    let registry =
        denkeeper_server::commands::registry(pool.clone(), None, None, server_folders.cloned());
    let new = registry
        .new_command(
            "ImportSonarr",
            json!({"path": path, "dryRun": true}),
            Priority::Normal,
            Trigger::Manual,
        )
        .unwrap();
    let command = commands::push(&pool, &new).await.unwrap().command().clone();
    let message = registry
        .get("ImportSonarr")
        .unwrap()
        .start(command)
        .await
        .unwrap()
        .unwrap();
    assert!(message.contains("Series: 1 to create"), "{message}");
    assert!(
        message.ends_with("Dry run: nothing was written."),
        "{message}"
    );

    let missing = registry
        .new_command(
            "ImportSonarr",
            json!({"path": "/nowhere/sonarr.db"}),
            Priority::Normal,
            Trigger::Manual,
        )
        .unwrap();
    let command = commands::push(&pool, &missing)
        .await
        .unwrap()
        .command()
        .clone();
    let error = registry
        .get("ImportSonarr")
        .unwrap()
        .start(command)
        .await
        .unwrap_err();
    assert!(error.message.contains("doesn't exist"), "{}", error.message);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_stale_tmdb_id_is_found_again_by_tvdb_id(pool: PgPool) {
    use denkeeper_server::sonarr_import::apply_library::apply_library;
    use denkeeper_server::sonarr_import::apply_settings::apply_settings;
    use denkeeper_server::upstream_import::import_log::ImportLog;
    let folder = tempfile::tempdir().unwrap();
    // TMDB merged Kim Possible into 2045; Sonarr still has 9999.
    let Some(path) = sonarr_database(
        folder.path(),
        "UPDATE Series SET TmdbId = 9999 WHERE Id = 1;",
    ) else {
        return;
    };
    let fake = FakeTmdb::start().await;
    serve_series(&fake);
    fake.serve(
        "/find/77808",
        json!({"tv_results": [{"id": 2045, "name": "Kim Possible", "first_air_date": "2002-06-07"}]}),
    );
    let tmdb = tmdb_client(&fake);
    let mut log = ImportLog::default();
    let (data, plan) = dry_run(&pool, Some(&tmdb), &path, "sqlite3").await.unwrap();
    let ids = apply_settings(&pool, &data, &plan, &mut log).await.unwrap();
    apply_library(&pool, Some(&tmdb), &data, &plan, &ids, &mut log)
        .await
        .unwrap();
    assert_eq!(log.failures, 0, "{:#?}", log.lines);
    assert!(
        log.lines.contains(
            &"Kim Possible: TMDB no longer has 9999; using 2045, found by its TVDB id".to_owned()
        ),
        "{:#?}",
        log.lines
    );
    let tmdb_ids: Vec<String> = sqlx::query_scalar(
        "SELECT x.external_id FROM series_external_ids x JOIN series s ON s.id = x.series_id
         WHERE s.title = 'Kim Possible' AND x.provider = 'tmdb'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(tmdb_ids, ["2045"]);
}

/// From the page (D194): the import writes the settings and stages the
/// series, finishing at once; the background job adds them, picking up
/// an item a stop left half done, and ends the run. A series an earlier
/// try added is left as it is. Another import waits while one adds its
/// library, and the next start queues an unfinished one again.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_page_import_stages_its_series_for_the_background(pool: PgPool) {
    use denkeeper_server::import_job::import_progress::ImportProgress;
    use denkeeper_server::import_job::library_job::{
        self, LibraryClients, after_import, run_library,
    };
    use denkeeper_server::sonarr_import::import_run::run_import_with;
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = sonarr_database(folder.path(), "") else {
        return;
    };
    let fake = FakeTmdb::start().await;
    serve_series(&fake);
    let tmdb = tmdb_client(&fake);
    let progress = ImportProgress::start(&pool, "sonarr", false, None, path.to_str().unwrap())
        .await
        .unwrap();
    let run_id = progress.run_id().unwrap();

    let report = run_import_with(&pool, Some(&tmdb), &path, "sqlite3", false, &progress)
        .await
        .unwrap();
    assert_eq!(report.staged, 2);
    let text = report.text();
    assert!(
        text.contains("2 series to add from TMDB: they're being added in the background"),
        "{text}"
    );
    let series: i64 = sqlx::query_scalar("SELECT count(*) FROM series")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(series, 0, "the series wait for the job");
    let tags: i64 = sqlx::query_scalar("SELECT count(*) FROM tags")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(tags, 2, "the settings came at once");
    let unstaged: i64 = sqlx::query_scalar("SELECT count(*) FROM import_items WHERE run_id = $1")
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(unstaged, 0, "the items are staged with the run's stage");

    let kept_report = after_import(&pool, &progress, &text, &report.items)
        .await
        .unwrap();
    assert_eq!(
        kept_report, text,
        "nothing carried, so the report as it was"
    );
    let staged: Vec<(String, String)> = sqlx::query_as(
        "SELECT title, status FROM import_items WHERE run_id = $1 ORDER BY position",
    )
    .bind(run_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        staged,
        [
            ("Kim Possible".to_owned(), "pending".to_owned()),
            ("One Piece".to_owned(), "pending".to_owned())
        ]
    );
    let kim_payload: serde_json::Value =
        sqlx::query_scalar("SELECT payload FROM import_items WHERE run_id = $1 AND position = 0")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let (stage, kept): (String, Option<String>) =
        sqlx::query_as("SELECT stage, report FROM import_runs WHERE id = $1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stage, "library");
    assert_eq!(kept.as_deref(), Some(text.as_str()));
    let queued: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commands WHERE name = 'ImportLibrary' AND body = $1
           AND status = 'queued'",
    )
    .bind(library_job::command_body(run_id))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(queued, 1, "the job is queued");
    assert!(
        denkeeper_db::imports::library_queued(&pool, run_id)
            .await
            .unwrap(),
        "the library job is marked queued for the run"
    );
    // A second import waits; a dry run doesn't add, so it may go on.
    let refused = library_job::refuse_while_adding(&pool, "sonarr")
        .await
        .unwrap_err();
    assert!(
        refused.message.contains("still adding"),
        "{}",
        refused.message
    );
    library_job::refuse_while_adding(&pool, "radarr")
        .await
        .unwrap();
    // A start queues it again only once.
    assert_eq!(library_job::resume(&pool).await.unwrap(), 1);
    let queued: i64 =
        sqlx::query_scalar("SELECT count(*) FROM commands WHERE name = 'ImportLibrary'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(queued, 1);

    // A stop left the first item working.
    sqlx::query("UPDATE import_items SET status = 'working' WHERE run_id = $1 AND position = 0")
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();
    let clients = LibraryClients {
        tmdb: Some(tmdb.clone()),
        musicbrainz: None,
    };
    let summary = run_library(&pool, &clients, run_id).await.unwrap();
    assert_eq!(summary, "Added the import's 2 series");
    let items: Vec<(String, String, serde_json::Value)> = sqlx::query_as(
        "SELECT status, outcome, payload FROM import_items WHERE run_id = $1 ORDER BY position",
    )
    .bind(run_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(items[0].0, "done");
    assert!(
        items[0]
            .1
            .contains("Kim Possible added: 3 of 3 episodes matched, 1 of 1 files linked"),
        "{}",
        items[0].1
    );
    assert_eq!(items[0].2, json!({}), "a finished item's payload goes");
    assert_eq!(items[1].0, "done", "{}", items[1].1);
    let with_file: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM episodes e JOIN series s ON s.id = e.series_id
         WHERE s.title = 'Kim Possible' AND e.episode_file_id IS NOT NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(with_file, 2, "its file came, as an inline import's does");
    let (stage, finished, kept): (String, bool, Option<String>) = sqlx::query_as(
        "SELECT stage, finished_at IS NOT NULL, report FROM import_runs WHERE id = $1",
    )
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((stage.as_str(), finished), ("done", true));
    assert_eq!(kept.as_deref(), Some(text.as_str()), "the report stays");
    assert!(
        run_library(&pool, &clients, run_id)
            .await
            .unwrap()
            .contains("has finished already"),
        "running a finished job again says it has finished"
    );
    library_job::refuse_while_adding(&pool, "sonarr")
        .await
        .unwrap();

    // Staged again while it is in Denkeeper (added outside this item):
    // left as it is.
    let fresh = denkeeper_db::imports::ClaimedItem {
        id: 0,
        title: "Kim Possible".to_owned(),
        payload: kim_payload,
        step: denkeeper_db::imports::ItemStep::Staged,
        created_id: None,
    };
    let again =
        denkeeper_server::sonarr_import::apply_library::add_staged(&pool, &tmdb, &fresh).await;
    assert_eq!(again.failures, 0);
    assert!(
        again.lines[0].contains("Kim Possible: already in Denkeeper"),
        "{:?}",
        again.lines
    );
    let kims: i64 = sqlx::query_scalar("SELECT count(*) FROM series WHERE title = 'Kim Possible'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(kims, 1);
}

/// Stages the Sonarr database at `path` in a new run from the page, as
/// the import command does; the run's id and its report.
async fn stage_page_import(
    pool: &PgPool,
    tmdb: &denkeeper_metadata::tmdb::TmdbClient,
    path: &std::path::Path,
) -> (i32, String) {
    use denkeeper_server::import_job::import_progress::ImportProgress;
    use denkeeper_server::import_job::library_job::after_import;
    use denkeeper_server::sonarr_import::import_run::run_import_with;
    let progress = ImportProgress::start(pool, "sonarr", false, None, path.to_str().unwrap())
        .await
        .unwrap();
    let report = run_import_with(pool, Some(tmdb), path, "sqlite3", false, &progress)
        .await
        .unwrap();
    let text = after_import(pool, &progress, &report.text(), &report.items)
        .await
        .unwrap();
    (progress.run_id().unwrap(), text)
}

/// The run's stage and its staged items are written together (A4): when
/// the run can't move to its library, none of its items are staged and
/// nothing is queued, so a stop or a failure can't leave a run at a
/// stage with half its items.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_run_that_cant_move_to_its_library_stages_nothing(pool: PgPool) {
    use denkeeper_server::import_job::import_progress::ImportProgress;
    use denkeeper_server::import_job::library_job::after_import;
    use denkeeper_server::sonarr_import::import_run::run_import_with;
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = sonarr_database(folder.path(), "") else {
        return;
    };
    let fake = FakeTmdb::start().await;
    serve_series(&fake);
    let tmdb = tmdb_client(&fake);
    let progress = ImportProgress::start(&pool, "sonarr", false, None, path.to_str().unwrap())
        .await
        .unwrap();
    let run_id = progress.run_id().unwrap();
    let report = run_import_with(&pool, Some(&tmdb), &path, "sqlite3", false, &progress)
        .await
        .unwrap();
    assert_eq!(report.staged, 2, "{}", report.text());
    sqlx::raw_sql(
        "CREATE FUNCTION refuse_library() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
             RAISE EXCEPTION 'refused for the test';
         END $$;
         CREATE TRIGGER refuse_library BEFORE UPDATE ON import_runs
             FOR EACH ROW WHEN (NEW.stage = 'library') EXECUTE FUNCTION refuse_library();",
    )
    .execute(&pool)
    .await
    .unwrap();
    let error = after_import(&pool, &progress, &report.text(), &report.items)
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("refused for the test"),
        "{error}"
    );
    let items: i64 = sqlx::query_scalar("SELECT count(*) FROM import_items WHERE run_id = $1")
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(items, 0, "no item staged without the stage");
    let stage: String = sqlx::query_scalar("SELECT stage FROM import_runs WHERE id = $1")
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(stage, "settings", "the run stays where it was");
    let queued: i64 =
        sqlx::query_scalar("SELECT count(*) FROM commands WHERE name = 'ImportLibrary'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(queued, 0, "nothing queued to add");
}

/// Kim Possible's episodes holding a file, and the `RefreshSeries`
/// commands queued for it.
async fn kim_files_and_refreshes(pool: &PgPool) -> (i64, i64) {
    let files: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM episodes e JOIN series s ON s.id = e.series_id
         WHERE s.title = 'Kim Possible' AND e.episode_file_id IS NOT NULL",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let refreshes: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commands c, series s
         WHERE c.name = 'RefreshSeries' AND s.title = 'Kim Possible'
           AND c.body -> 'seriesIds' @> to_jsonb(ARRAY[s.id])",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    (files, refreshes)
}

/// A series whose refresh from TMDB failed after its row went in
/// (A1): the item fails, keeping its step, the series it made and what
/// Sonarr had; nothing is queued for it. The next import of Sonarr,
/// whose plan finds the series in Denkeeper, carries the item in and
/// finishes it from there: its episodes, monitoring and files land and
/// its first refresh is queued, on the same series.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_series_whose_refresh_failed_is_finished_by_the_next_import(pool: PgPool) {
    use denkeeper_server::import_job::library_job::{LibraryClients, run_library};
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = sonarr_database(folder.path(), "") else {
        return;
    };
    let fake = FakeTmdb::start().await;
    serve_series(&fake);
    // The series' own details answer, so it is added; its season 1
    // doesn't, so its refresh fails.
    fake.forget("/tv/2045/season/1");
    let tmdb = tmdb_client(&fake);
    let clients = LibraryClients {
        tmdb: Some(tmdb.clone()),
        musicbrainz: None,
    };
    let (first, _) = stage_page_import(&pool, &tmdb, &path).await;
    let summary = run_library(&pool, &clients, first).await.unwrap();
    assert!(summary.contains("1 failed"), "{summary}");
    let kim_id: i32 = sqlx::query_scalar("SELECT id FROM series WHERE title = 'Kim Possible'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let (status, step, created, outcome, kept): (String, String, Option<i32>, String, bool) =
        sqlx::query_as(
            "SELECT status, step, created_id, outcome, payload <> '{}'::jsonb
             FROM import_items WHERE run_id = $1 AND position = 0",
        )
        .bind(first)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        (status.as_str(), step.as_str(), created, kept),
        ("failed", "added", Some(kim_id), true),
        "failed half added, with the series it made and its payload: {outcome}"
    );
    assert!(
        outcome.contains("refreshing from TMDB failed"),
        "the report says why: {outcome}"
    );
    assert_eq!(
        kim_files_and_refreshes(&pool).await,
        (0, 0),
        "no files and no refresh queued yet"
    );

    // TMDB answers again; the next import finishes it, though the run
    // that left it finished over 30 days ago, when old runs are purged
    // (the audit's I4).
    sqlx::query("UPDATE import_runs SET finished_at = now() - interval '40 days' WHERE id = $1")
        .bind(first)
        .execute(&pool)
        .await
        .unwrap();
    serve_series(&fake);
    let (second, text) = stage_page_import(&pool, &tmdb, &path).await;
    assert!(
        text.contains(
            "1 item(s) an earlier import left half added are finished in the background too"
        ),
        "{text}"
    );
    let summary = run_library(&pool, &clients, second).await.unwrap();
    assert_eq!(summary, "Added the import's 1 series");
    let (status, step, outcome): (String, String, String) = sqlx::query_as(
        "SELECT status, step, outcome FROM import_items WHERE run_id = $1 AND title = 'Kim Possible'",
    )
    .bind(second)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (status.as_str(), step.as_str()),
        ("done", "finished"),
        "{outcome}"
    );
    assert!(
        outcome.contains("Kim Possible added: 3 of 3 episodes matched, 1 of 1 files linked"),
        "{outcome}"
    );
    assert_eq!(
        kim_files_and_refreshes(&pool).await,
        (2, 1),
        "its file came, and its refresh was queued once"
    );
    let kims: Vec<i32> = sqlx::query_scalar("SELECT id FROM series WHERE title = 'Kim Possible'")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(kims, [kim_id], "finished on the series it made");
}

/// A stop after a series' row went in, before its files (A1): on the
/// restart the item, back to pending at its step, goes on with the
/// series it made instead of counting it done as "already in
/// Denkeeper"; its files land and its refresh is queued.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_series_a_stop_left_half_added_goes_on_from_its_step(pool: PgPool) {
    use denkeeper_server::import_job::library_job::{LibraryClients, run_library};
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = sonarr_database(folder.path(), "") else {
        return;
    };
    let fake = FakeTmdb::start().await;
    serve_series(&fake);
    let tmdb = tmdb_client(&fake);
    let clients = LibraryClients {
        tmdb: Some(tmdb.clone()),
        musicbrainz: None,
    };
    let (run_id, _) = stage_page_import(&pool, &tmdb, &path).await;
    let payload: serde_json::Value =
        sqlx::query_scalar("SELECT payload FROM import_items WHERE run_id = $1 AND position = 0")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    run_library(&pool, &clients, run_id).await.unwrap();
    let kim_id: i32 = sqlx::query_scalar("SELECT id FROM series WHERE title = 'Kim Possible'")
        .fetch_one(&pool)
        .await
        .unwrap();

    // Back to how a stop just after its row's transaction leaves it: the
    // series in, with its step, and nothing after.
    sqlx::query("DELETE FROM episode_files WHERE series_id = $1")
        .bind(kim_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM commands WHERE name = 'RefreshSeries'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE import_items SET status = 'working', step = 'added', created_id = $2, outcome = NULL
         WHERE run_id = $1 AND position = 0",
    )
    .bind(run_id)
    .bind(kim_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE import_runs SET stage = 'library', finished_at = NULL WHERE id = $1")
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE import_items SET payload = $2 WHERE run_id = $1 AND position = 0")
        .bind(run_id)
        .bind(&payload)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        kim_files_and_refreshes(&pool).await,
        (0, 0),
        "the stop's state"
    );

    let summary = run_library(&pool, &clients, run_id).await.unwrap();
    assert_eq!(summary, "Added the import's 2 series");
    let (status, step, outcome): (String, String, String) = sqlx::query_as(
        "SELECT status, step, outcome FROM import_items WHERE run_id = $1 AND position = 0",
    )
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (status.as_str(), step.as_str()),
        ("done", "finished"),
        "{outcome}"
    );
    assert!(
        outcome.contains("Kim Possible added: 3 of 3 episodes matched, 1 of 1 files linked"),
        "gone on with its files, not 'already in Denkeeper': {outcome}"
    );
    assert_eq!(
        kim_files_and_refreshes(&pool).await,
        (2, 1),
        "its file came, and its refresh was queued"
    );
    let kims: i64 = sqlx::query_scalar("SELECT count(*) FROM series WHERE title = 'Kim Possible'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(kims, 1, "no second series");
}

/// Values that can't come as Sonarr has them (A6) are written as
/// before, each named in the report as a warning: the item, the field,
/// the value and what was done. None is a failure.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn values_that_cant_come_as_they_are_are_warned_of(pool: PgPool) {
    use denkeeper_server::sonarr_import::import_run::run_import;
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = sonarr_database(
        folder.path(),
        r#"UPDATE EpisodeFiles SET Languages = '[1, 9999]',
             Quality = '{"quality":9999,"revision":{"version":1,"real":0,"isRepack":false}}'
           WHERE Id = 1;
           UPDATE DownloadClients SET Priority = 70 WHERE Id = 1;
           UPDATE CustomFormats SET Specifications = '[{"type":"ReleaseTitleSpecification","body":{"name":"x265","negate":false,"required":true,"value":"x265|HEVC"}},{"body":{"name":"Typeless"}}]'
           WHERE Id = 1;"#,
    ) else {
        return;
    };
    let fake = FakeTmdb::start().await;
    serve_series(&fake);
    let tmdb = tmdb_client(&fake);
    let report = run_import(&pool, Some(&tmdb), &path, "sqlite3", false)
        .await
        .unwrap();
    let log = report.log.as_ref().unwrap();
    assert_eq!(log.failures, 0, "warnings only: {:#?}", log.lines);
    let file = "Kim Possible: file Season 01/Kim Possible - S01E01-E02.mkv";
    for line in [
        format!("WARNING {file}: language 9999: not one Denkeeper knows; left out"),
        format!("WARNING {file}: quality 9999: not one Denkeeper knows; stored as Unknown"),
        "WARNING Download client Transmission: priority 70: outside 1 to 50; set to 50".to_owned(),
        r#"WARNING Custom format x265: condition {"body":{"name":"Typeless"}}: has no type or body; left out"#.to_owned(),
    ] {
        assert!(log.lines.contains(&line), "{line}\n{:#?}", log.lines);
    }
    let (languages, quality): (serde_json::Value, serde_json::Value) =
        sqlx::query_as("SELECT languages, quality FROM episode_files")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        (languages, quality["quality"]["id"].clone()),
        (json!([{"id": 1, "name": "English"}]), json!(0)),
        "stored as before: the known language, the quality Unknown"
    );
}

/// A file Sonarr has that can't be stored (A6) fails the series in the
/// report, naming the file and why, where it counted as one to rescan.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_file_that_cant_be_stored_is_a_failure(pool: PgPool) {
    use denkeeper_server::sonarr_import::import_run::run_import;
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = sonarr_database(folder.path(), "") else {
        return;
    };
    sqlx::raw_sql(
        "CREATE FUNCTION refuse_kims_file() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
             RAISE EXCEPTION 'refused for the test';
         END $$;
         CREATE TRIGGER refuse_kims_file BEFORE INSERT ON episode_files
             FOR EACH ROW WHEN (NEW.relative_path = 'Season 01/Kim Possible - S01E01-E02.mkv')
             EXECUTE FUNCTION refuse_kims_file();",
    )
    .execute(&pool)
    .await
    .unwrap();
    let fake = FakeTmdb::start().await;
    serve_series(&fake);
    let tmdb = tmdb_client(&fake);
    let report = run_import(&pool, Some(&tmdb), &path, "sqlite3", false)
        .await
        .unwrap();
    let log = report.log.as_ref().unwrap();
    assert_eq!(log.failures, 1, "{:#?}", log.lines);
    assert!(
        log.lines.iter().any(|line| line.starts_with(
            "FAILED Kim Possible: file Season 01/Kim Possible - S01E01-E02.mkv: storing it failed ("
        ) && line.contains("refused for the test")),
        "{:#?}",
        log.lines
    );
    assert!(
        log.lines.contains(
            &"Kim Possible added: 3 of 3 episodes matched, 0 of 1 files linked; 1 failed to store"
                .to_owned()
        ),
        "{:#?}",
        log.lines
    );
}

/// A database from another program is refused before anything is read,
/// naming the program it is from (D194).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn another_programs_database_is_refused(pool: PgPool) {
    use denkeeper_server::radarr_import::radarr_run::run_radarr_import;
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = sonarr_database(folder.path(), "") else {
        return;
    };
    let error = run_radarr_import(&pool, None, &path, "sqlite3", true)
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "this is a Sonarr database, not Radarr's: choose Sonarr as the program, or give Radarr's database"
    );
    let error = denkeeper_server::lidarr_import::lidarr_run::run_lidarr_import(
        &pool, None, &path, "sqlite3", true,
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("not Lidarr's"), "{error}");
    let other = folder.path().join("other.db");
    let made = std::process::Command::new("sqlite3")
        .arg(&other)
        .arg("CREATE TABLE Notes (Id INTEGER);")
        .status()
        .unwrap();
    assert!(made.success(), "sqlite3 makes the other database");
    let error = dry_run(&pool, None, &other, "sqlite3").await.unwrap_err();
    assert!(
        error
            .to_string()
            .contains("this isn't a Sonarr, Radarr or Lidarr database"),
        "{error}"
    );
}
