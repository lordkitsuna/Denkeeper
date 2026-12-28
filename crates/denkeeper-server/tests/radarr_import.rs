//! The Radarr import (D176) against PostgreSQL (`db-tests`). Needs the
//! `sqlite3` program; each test passes without it.
#![cfg(feature = "db-tests")]
// Unwrapping is fine in tests; clippy's in-test allowance doesn't reach
// helper functions.
#![allow(clippy::unwrap_used)]

use denkeeper_db::movies;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_server::radarr_import::radarr_run::run_radarr_import;
use denkeeper_server::radarr_import::test_fixture::radarr_database;
use denkeeper_test_support::fixtures::tmdb_client;
use serde_json::json;
use sqlx::PgPool;

fn movie_details(tmdb_id: i32, imdb_id: &str, title: &str) -> serde_json::Value {
    json!({
        "id": tmdb_id, "imdb_id": imdb_id, "title": title, "original_title": title,
        "original_language": "en", "release_date": "2021-03-05", "runtime": 118,
        "belongs_to_collection": {"id": 910_100, "name": "Heist Collection"},
        "release_dates": {"results": [{"iso_3166_1": "US", "release_dates": [
            {"type": 3, "release_date": "2021-03-05T00:00:00.000Z", "certification": "PG-13"}
        ]}]}
    })
}

/// Has every `RefreshMovie` queued from here on noted in `refresh_seen`
/// with its body and how many files its movie had then.
async fn note_movie_files_at_refresh(pool: &PgPool) {
    sqlx::raw_sql(
        "CREATE TABLE refresh_seen (seen integer GENERATED ALWAYS AS IDENTITY, body jsonb, movie_files bigint);
         CREATE FUNCTION note_refresh() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
             IF NEW.name = 'RefreshMovie' THEN
                 INSERT INTO refresh_seen (body, movie_files)
                 SELECT NEW.body, count(*) FROM movie_files
                 WHERE movie_id = (NEW.body -> 'movieIds' ->> 0)::integer;
             END IF;
             RETURN NEW;
         END $$;
         CREATE TRIGGER note_refresh AFTER INSERT ON commands
             FOR EACH ROW EXECUTE FUNCTION note_refresh();",
    )
    .execute(pool)
    .await
    .unwrap();
}

/// Movies come from TMDB with Radarr's settings, dates and files; a
/// stale TMDB id is found again by IMDb id; the collection is kept with
/// Radarr's settings; exclusions come; no "movie added" notice is queued.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movies_come_over_with_their_files_collections_and_exclusions(pool: PgPool) {
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = radarr_database(
        folder.path(),
        "INSERT INTO MovieMetadata (Id, TmdbId, ImdbId, Images, Title, OriginalLanguage, Status, Runtime, Year, Recommendations)
         VALUES (2, 910050, 'tt9100500', '[]', 'Probable Heist', 1, 3, 100, 2022, '[]');
         INSERT INTO Movies (Id, Path, Monitored, QualityProfileId, Added, Tags, MovieFileId, MinimumAvailability, MovieMetadataId)
         VALUES (2, '/movies/Probable Heist (2022)', 0, 9, NULL, '[]', 0, 1, 2);",
    ) else {
        return;
    };
    let fake = FakeTmdb::start().await;
    fake.serve(
        "/movie/910001",
        movie_details(910_001, "tt9100010", "Possible Heist"),
    );
    fake.serve(
        "/movie/910002",
        movie_details(910_002, "tt9100500", "Probable Heist"),
    );
    fake.serve(
        "/find/tt9100500",
        json!({"movie_results": [{"id": 910_002, "title": "Probable Heist"}]}),
    );
    fake.serve(
        "/collection/910100",
        json!({"id": 910_100, "name": "Heist Collection", "overview": "Jobs.",
               "parts": [{"id": 910_001, "title": "Possible Heist", "release_date": "2021-03-05"}]}),
    );
    let tmdb = tmdb_client(&fake);

    let without = run_radarr_import(&pool, None, &path, "sqlite3", false)
        .await
        .unwrap();
    for line in [
        "FAILED 2 movies: adding needs a TMDB key",
        "FAILED 1 collections: adding needs a TMDB key",
        "Import list exclusions: 1 added",
    ] {
        assert!(without.text().contains(line), "{line}\n{}", without.text());
    }
    note_movie_files_at_refresh(&pool).await;
    let report = run_radarr_import(&pool, Some(&tmdb), &path, "sqlite3", false)
        .await
        .unwrap();
    let log = report.log.clone().unwrap();
    assert_eq!(log.failures, 0, "{}", report.text());
    for line in [
        "Collection Heist Collection: added",
        "Possible Heist (2021): added with its file",
        "Probable Heist: TMDB no longer has 910050; using 910002, found by its IMDb id",
        "Probable Heist (2022): its quality profile wasn't imported; using Any",
        "Probable Heist (2022): added",
    ] {
        assert!(
            log.lines.iter().any(|done| done == line),
            "{line}
{log:?}"
        );
    }

    let kids = denkeeper_db::library::tags(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|tag| tag.label == "kids")
        .unwrap()
        .id;
    let profiles = movies::movie_quality_profiles(&pool).await.unwrap();
    let profile_named = |name: &str| profiles.iter().find(|p| p.name == name).unwrap().id;
    let possible = movies::movie_by_tmdb_id(&pool, 910_001)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            possible.path.as_str(),
            possible.monitored,
            possible.minimum_availability.as_str(),
            possible.quality_profile_id,
            possible.tags.as_slice(),
            possible.added.to_rfc3339(),
        ),
        (
            "/movies/Possible Heist (2021)",
            true,
            "released",
            profile_named("HD-1080p"),
            [kids].as_slice(),
            "2022-01-02T03:04:05+00:00".to_owned()
        )
    );
    let files = movies::movie_files(&pool, Some(&[possible.id]), None)
        .await
        .unwrap();
    assert_eq!(files.len(), 1);
    let file = &files[0];
    assert_eq!(
        (
            file.relative_path.as_str(),
            file.size,
            file.quality_id,
            file.release_group.as_deref(),
            file.edition.as_deref(),
            file.languages.as_slice(),
            file.date_added.to_rfc3339()
        ),
        (
            "Possible Heist (2021).mkv",
            8_589_934_592,
            7,
            Some("GRP"),
            None,
            [1].as_slice(),
            "2022-01-03T00:00:00+00:00".to_owned()
        )
    );
    let probable = movies::movie_by_tmdb_id(&pool, 910_002)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (probable.monitored, probable.minimum_availability.as_str()),
        (false, "announced")
    );
    let collections = movies::movie_collections(&pool, None).await.unwrap();
    assert_eq!(collections.len(), 1);
    assert_eq!(
        (
            collections[0].tmdb_id,
            collections[0].monitored,
            collections[0].quality_profile_id,
            collections[0].root_folder_path.as_str(),
            collections[0].minimum_availability.as_str(),
            collections[0].tags.as_slice()
        ),
        (
            910_100,
            true,
            profile_named("Remux"),
            "/movies",
            "inCinemas",
            [kids].as_slice()
        )
    );
    let exclusions = movies::movie_exclusions(&pool).await.unwrap();
    assert_eq!(
        exclusions
            .iter()
            .map(|row| (row.tmdb_id, row.movie_title.as_str(), row.movie_year))
            .collect::<Vec<_>>(),
        [(603, "The Matrix", 1999)]
    );
    let (refreshes, notices): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM commands WHERE name = 'RefreshMovie'),
                (SELECT count(*) FROM notification_events)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (refreshes, notices),
        (2, 0),
        "each movie's refresh queued, nothing announced"
    );
    let seen: Vec<(serde_json::Value, i64)> =
        sqlx::query_as("SELECT body, movie_files FROM refresh_seen ORDER BY seen")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        seen,
        [
            (json!({"movieIds": [possible.id], "isNewMovie": true}), 1),
            (json!({"movieIds": [probable.id], "isNewMovie": true}), 0),
        ],
        "each refresh queued once the movie's file, if any, was in"
    );

    let again = run_radarr_import(&pool, Some(&tmdb), &path, "sqlite3", false)
        .await
        .unwrap();
    let text = again.text();
    for line in [
        "Movies: 0 to create, 0 to update, 2 skipped",
        "  skipped Possible Heist (2021): already in Denkeeper",
        // Stored under the id TMDB has now; its folder tells.
        "  skipped Probable Heist (2022): another movie here has its folder",
        "Collections: 0 to create, 1 to update, 0 skipped",
        "Collection Heist Collection: Radarr's settings applied",
        "Import list exclusions: 0 to create, 0 to update, 2 skipped",
    ] {
        assert!(
            text.contains(line),
            "{line}
{text}"
        );
    }
    assert_eq!(again.log.as_ref().unwrap().failures, 0, "{text}");
    assert_eq!(movies::movies(&pool).await.unwrap().len(), 2);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn radarrs_settings_come_over_and_a_second_run_changes_nothing(pool: PgPool) {
    let folder = tempfile::tempdir().unwrap();
    // Movies and collections come from TMDB: the next test's.
    let Some(path) = radarr_database(
        folder.path(),
        "DELETE FROM Movies; DELETE FROM MovieFiles; DELETE FROM Collections;",
    ) else {
        return;
    };
    let dry = run_radarr_import(&pool, None, &path, "sqlite3", true)
        .await
        .unwrap();
    assert!(dry.log.is_none(), "a dry run writes no import log");
    assert!(
        denkeeper_db::library::movie_root_folders(&pool)
            .await
            .unwrap()
            .is_empty(),
        "a dry run writes nothing"
    );

    let report = run_radarr_import(&pool, None, &path, "sqlite3", false)
        .await
        .unwrap();
    let log = report.log.clone().unwrap();
    assert_eq!(log.failures, 0, "{}", report.text());
    for line in [
        "Tags: 1 created, 0 reused",
        "Movie root folder /movies added",
        "Movie quality definitions: 1 updated",
        "Movie custom format Director's Cut created",
        "Movie quality profile HD-1080p: the score -5 for a custom format that wasn't imported is dropped",
        "Movie quality profile HD-1080p replaced",
        "Movie quality profile Remux: 28 qualities it didn't list added, not allowed",
        "Movie quality profile Remux created",
        "Movie naming settings updated",
        "Movie delay profile Tags: kids created",
        "Movie delay profile Default updated",
        "Indexer Jackett added",
        "Movie release profile Proper only created",
    ] {
        assert!(log.lines.iter().any(|done| done == line), "{line}\n{log:?}");
    }

    let kids = denkeeper_db::library::tags(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|tag| tag.label == "kids")
        .unwrap()
        .id;
    let definition = movies::movie_quality_definitions(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.quality == 7)
        .unwrap();
    assert_eq!(
        (
            definition.title.as_str(),
            definition.min_size,
            definition.max_size
        ),
        ("BD-1080p", Some(50.4), Some(1000.0))
    );
    let formats = denkeeper_db::profiles::formats_in(&pool, denkeeper_profiles::Library::Movies)
        .await
        .unwrap();
    assert_eq!(
        formats
            .iter()
            .map(|format| format.name.as_str())
            .collect::<Vec<_>>(),
        ["Director's Cut"]
    );
    let profiles = movies::movie_quality_profiles(&pool).await.unwrap();
    let hd = profiles
        .iter()
        .find(|profile| profile.name == "HD-1080p")
        .unwrap();
    assert_eq!(
        (
            hd.cutoff,
            hd.language,
            hd.upgrade_allowed,
            hd.cutoff_format_score
        ),
        (1001, -2, true, 10)
    );
    assert_eq!(hd.format_items, [(formats[0].id, 10)]);
    assert!(
        hd.items
            .iter()
            .any(|item| item.id == 1001 && item.name.as_deref() == Some("WEB 1080p")),
        "{:?}",
        hd.items
    );
    let remux = profiles
        .iter()
        .find(|profile| profile.name == "Remux")
        .unwrap();
    assert_eq!(remux.items.len(), 30, "every quality listed");
    assert_eq!(remux.cutoff, 31);
    let naming = movies::movie_naming_config(&pool).await.unwrap();
    assert_eq!(
        (naming.rename_movies, naming.standard_movie_format.as_str()),
        (true, "{Movie CleanTitle}"),
        "Radarr's format comes as it is"
    );
    let delays = movies::movie_delay_profiles(&pool).await.unwrap();
    assert_eq!(delays.len(), 2, "{delays:?}");
    let default = delays.iter().find(|profile| profile.id == 1).unwrap();
    assert_eq!(default.torrent_delay, 60);
    let tagged = delays.iter().find(|profile| profile.id != 1).unwrap();
    assert_eq!(
        (
            tagged.usenet_delay,
            tagged.preferred_protocol.as_str(),
            tagged.tags.as_slice()
        ),
        (30, "torrent", [kids].as_slice())
    );
    let jackett = denkeeper_db::indexers::indexers(&pool, denkeeper_profiles::Library::Movies)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.definition.name == "Jackett")
        .unwrap()
        .id;
    let releases = movies::movie_release_profiles(&pool).await.unwrap();
    assert_eq!(releases.len(), 1);
    assert_eq!(
        (
            releases[0].required.as_slice(),
            releases[0].indexer_id,
            releases[0].tags.as_slice()
        ),
        (["proper".to_owned()].as_slice(), jackett, [kids].as_slice())
    );

    // Again: what's here stays, profiles and formats are replaced again.
    let again = run_radarr_import(&pool, None, &path, "sqlite3", false)
        .await
        .unwrap();
    assert_eq!(again.log.as_ref().unwrap().failures, 0);
    let text = again.text();
    for line in [
        "Tags: 0 to create, 0 to update, 1 skipped",
        "Root folders: 0 to create, 0 to update, 1 skipped",
        "Quality definitions: 0 to create, 0 to update, 0 skipped",
        "Delay profiles: 0 to create, 1 to update, 1 skipped",
        "Release profiles: 0 to create, 0 to update, 1 skipped",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    assert_eq!(movies::movie_delay_profiles(&pool).await.unwrap().len(), 2);
    assert_eq!(
        movies::movie_release_profiles(&pool).await.unwrap().len(),
        1
    );
    assert_eq!(
        movies::movie_quality_profiles(&pool).await.unwrap().len(),
        profiles.len()
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_radarr_import_command_reports_as_its_message(pool: PgPool) {
    use denkeeper_db::commands::{self, Priority, Trigger};
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = radarr_database(folder.path(), "") else {
        return;
    };
    let server_folders = denkeeper_test_support::app::TestFolders::new();
    let registry =
        denkeeper_server::commands::registry(pool.clone(), None, None, server_folders.cloned());
    let new = registry
        .new_command(
            "ImportRadarr",
            json!({"path": path, "dryRun": true}),
            Priority::Normal,
            Trigger::Manual,
        )
        .unwrap();
    let command = commands::push(&pool, &new).await.unwrap().command().clone();
    let message = registry
        .get("ImportRadarr")
        .unwrap()
        .start(command)
        .await
        .unwrap()
        .unwrap();
    assert!(
        message.contains("Quality profiles: 1 to create, 1 to update"),
        "{message}"
    );
    assert!(
        message.ends_with("Dry run: nothing was written."),
        "{message}"
    );
    let missing = registry
        .new_command(
            "ImportRadarr",
            json!({"path": "/nowhere/radarr.db"}),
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
        .get("ImportRadarr")
        .unwrap()
        .start(command)
        .await
        .unwrap_err();
    assert!(error.message.contains("doesn't exist"), "{}", error.message);
}

/// The movies' copies of Radarr's indexers, client and connection, read
/// with the movies' fields; a copy joins the shows' copy of the same
/// client, as one added through Radarr's API does.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn providers_come_into_the_movies_library_linked_with_the_shows(pool: PgPool) {
    use denkeeper_db::{connections, downloads, indexers};
    use denkeeper_profiles::Library;
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = radarr_database(
        folder.path(),
        "DELETE FROM Movies; DELETE FROM MovieFiles; DELETE FROM Collections;",
    ) else {
        return;
    };
    let report = run_radarr_import(&pool, None, &path, "sqlite3", false)
        .await
        .unwrap();
    let log = report.log.clone().unwrap();
    assert_eq!(log.failures, 0, "{}", report.text());
    for line in [
        "Download client Transmission added",
        "Indexer Jackett added",
        "Connection Discord added",
    ] {
        assert!(log.lines.iter().any(|done| done == line), "{line}\n{log:?}");
    }
    let text = report.text();
    for line in [
        "  skipped PassThePopcorn: Denkeeper has no PassThePopcorn indexer yet",
        "  skipped seedbox /downloads/: its local path /nowhere-here/downloads/ doesn't exist here",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    let clients = downloads::download_clients(&pool, Library::Movies)
        .await
        .unwrap();
    assert_eq!(clients.len(), 1);
    let client = &clients[0];
    assert_eq!(
        (
            client.definition.settings["movieCategory"].as_str(),
            client.definition.settings["recentMoviePriority"].as_i64(),
            client.definition.remove_failed_downloads,
        ),
        (Some("radarr"), Some(0), false),
        "{:?}",
        client.definition.settings
    );
    let indexer = &indexers::indexers(&pool, Library::Movies).await.unwrap()[0];
    assert_eq!(
        (
            indexer.definition.priority,
            indexer.definition.download_client_id,
            indexer.definition.enable_rss
        ),
        (20, Some(client.id), true)
    );
    let connection = &connections::connections(&pool, Library::Movies)
        .await
        .unwrap()[0];
    let mut events = connection.definition.events.clone();
    events.sort();
    assert_eq!(
        events,
        ["Download", "Grab", "HealthIssue", "MovieAdded", "Upgrade"]
    );
    for line in [
        "Import list StevenLu added",
        "Metadata Kodi (XBMC) / Emby: Radarr's settings applied",
        "Auto tagging rule Kids heists added",
    ] {
        assert!(log.lines.iter().any(|done| done == line), "{line}\n{log:?}");
    }
    for line in [
        "  skipped Elsewhere: its root folder /elsewhere/ isn't one here",
        "  skipped Old Consumer: Denkeeper has no OldMetadata consumer",
        "  skipped Empty: it has no conditions",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    let kids = denkeeper_db::library::tags(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|tag| tag.label == "kids")
        .unwrap()
        .id;
    let profile = movies::movie_quality_profiles(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.name == "HD-1080p")
        .unwrap()
        .id;
    let lists = movies::movie_import_lists(&pool).await.unwrap();
    assert_eq!(lists.len(), 1);
    let list = &lists[0].definition;
    assert_eq!(
        (
            list.monitor.as_str(),
            list.minimum_availability.as_str(),
            list.quality_profile_id,
            list.tags.as_slice(),
            list.settings["link"].as_str(),
        ),
        (
            "movieAndCollection",
            "inCinemas",
            profile,
            [kids].as_slice(),
            Some("https://lists.invalid/movies.json"),
        )
    );
    let kodi = denkeeper_db::metadata::metadata_consumers(&pool, Library::Movies)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.definition.implementation == "XbmcMetadata")
        .unwrap();
    assert!(
        kodi.definition.enable,
        "the Kodi metadata consumer comes enabled"
    );
    assert_eq!(
        (
            kodi.definition.settings["useMovieNfo"].as_bool(),
            kodi.definition.settings["movieImages"].as_bool(),
        ),
        (Some(true), Some(false))
    );
    let rule = denkeeper_db::library::auto_tags_in(&pool, Library::Movies)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.name == "Kids heists")
        .unwrap();
    assert_eq!(rule.tags, [kids]);
    let values: Vec<(String, serde_json::Value)> = rule
        .specifications
        .as_array()
        .unwrap()
        .iter()
        .map(|condition| {
            (
                condition["implementation"].as_str().unwrap().to_owned(),
                condition["fields"]["value"].clone(),
            )
        })
        .collect();
    assert_eq!(
        values,
        [
            ("TagSpecification".to_owned(), serde_json::json!(kids)),
            (
                "GenreSpecification".to_owned(),
                serde_json::json!(["Crime"])
            ),
            (
                "QualityProfileSpecification".to_owned(),
                serde_json::json!(profile)
            ),
        ]
    );
    let shows: (i64,) =
        sqlx::query_as("SELECT count(*) FROM download_clients WHERE library = 'series'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(shows.0, 0, "the shows' library is untouched");

    // The shows have the same client: the movies' copy joins it.
    let mut series_copy = client.definition.clone();
    series_copy.settings.remove("movieCategory");
    let series_id = downloads::insert_download_client(&pool, Library::Series, &series_copy, None)
        .await
        .unwrap();
    sqlx::query("DELETE FROM indexers WHERE library = 'movies'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM download_clients WHERE library = 'movies'")
        .execute(&pool)
        .await
        .unwrap();
    let again = run_radarr_import(&pool, None, &path, "sqlite3", false)
        .await
        .unwrap();
    assert!(
        again
            .log
            .unwrap()
            .lines
            .iter()
            .any(|line| line
                == "Download client Transmission added, linked with another library's copy"),
        "{}",
        again.plan.report()
    );
    let link_of = |library: Library| {
        let pool = pool.clone();
        async move { downloads::download_clients(&pool, library).await.unwrap()[0].link_id }
    };
    let series_link = downloads::download_clients(&pool, Library::Series)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.id == series_id)
        .unwrap()
        .link_id;
    assert_eq!(link_of(Library::Movies).await, series_link);
}

/// From the page (D194): the movies and then the collection are staged,
/// the exclusions written at once; the background job adds the rest as
/// the import itself would.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_page_import_stages_movies_then_collections(pool: PgPool) {
    use denkeeper_server::import_job::import_progress::ImportProgress;
    use denkeeper_server::import_job::library_job::{LibraryClients, after_import, run_library};
    use denkeeper_server::radarr_import::radarr_run::run_radarr_import_with;
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = radarr_database(folder.path(), "") else {
        return;
    };
    let fake = FakeTmdb::start().await;
    fake.serve(
        "/movie/910001",
        movie_details(910_001, "tt9100010", "Possible Heist"),
    );
    fake.serve(
        "/collection/910100",
        json!({"id": 910_100, "name": "Heist Collection", "overview": "Jobs.",
               "parts": [{"id": 910_001, "title": "Possible Heist", "release_date": "2021-03-05"}]}),
    );
    let tmdb = tmdb_client(&fake);
    let progress = ImportProgress::start(&pool, "radarr", false, None, path.to_str().unwrap())
        .await
        .unwrap();
    let run_id = progress.run_id().unwrap();
    let report = run_radarr_import_with(&pool, Some(&tmdb), &path, "sqlite3", false, &progress)
        .await
        .unwrap();
    assert_eq!(report.staged, 2, "{}", report.text());
    assert!(
        report.text().contains("Import list exclusions: 1 added"),
        "{}",
        report.text()
    );
    after_import(&pool, &progress, &report.text(), &report.items)
        .await
        .unwrap();
    let titles: Vec<String> =
        sqlx::query_scalar("SELECT title FROM import_items WHERE run_id = $1 ORDER BY position")
            .bind(run_id)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        titles,
        ["Possible Heist (2021)", "Collection Heist Collection"],
        "collections last"
    );
    assert!(
        movies::movie_by_tmdb_id(&pool, 910_001)
            .await
            .unwrap()
            .is_none(),
        "the movie is staged for the background, not added by the import"
    );

    let clients = LibraryClients {
        tmdb: Some(tmdb),
        musicbrainz: None,
    };
    let summary = run_library(&pool, &clients, run_id).await.unwrap();
    assert_eq!(summary, "Added the import's 2 movies and collections");
    let outcomes: Vec<String> =
        sqlx::query_scalar("SELECT outcome FROM import_items WHERE run_id = $1 ORDER BY position")
            .bind(run_id)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        outcomes,
        [
            "Possible Heist (2021): added with its file",
            "Collection Heist Collection: added"
        ]
    );
    let possible = movies::movie_by_tmdb_id(&pool, 910_001)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(possible.path, "/movies/Possible Heist (2021)");
}

/// The movie's files, and the `RefreshMovie` commands queued for it.
async fn movie_files_and_refreshes(pool: &PgPool, movie_id: i32) -> (i64, i64) {
    let files: i64 = sqlx::query_scalar("SELECT count(*) FROM movie_files WHERE movie_id = $1")
        .bind(movie_id)
        .fetch_one(pool)
        .await
        .unwrap();
    let refreshes: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commands WHERE name = 'RefreshMovie'
           AND body -> 'movieIds' @> to_jsonb(ARRAY[$1::integer])",
    )
    .bind(movie_id)
    .fetch_one(pool)
    .await
    .unwrap();
    (files, refreshes)
}

/// A stop between a movie's row and its file (A1): on the restart the
/// item, back to pending at its step, goes on with the movie it made
/// instead of failing as "already in Denkeeper"; Radarr's file lands and
/// the movie's first refresh is queued.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_a_stop_left_without_its_file_goes_on_from_its_step(pool: PgPool) {
    use denkeeper_server::import_job::import_progress::ImportProgress;
    use denkeeper_server::import_job::library_job::{LibraryClients, after_import, run_library};
    use denkeeper_server::radarr_import::radarr_run::run_radarr_import_with;
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = radarr_database(folder.path(), "") else {
        return;
    };
    let fake = FakeTmdb::start().await;
    fake.serve(
        "/movie/910001",
        movie_details(910_001, "tt9100010", "Possible Heist"),
    );
    fake.serve(
        "/collection/910100",
        json!({"id": 910_100, "name": "Heist Collection", "overview": "Jobs.",
               "parts": [{"id": 910_001, "title": "Possible Heist", "release_date": "2021-03-05"}]}),
    );
    let tmdb = tmdb_client(&fake);
    let progress = ImportProgress::start(&pool, "radarr", false, None, path.to_str().unwrap())
        .await
        .unwrap();
    let run_id = progress.run_id().unwrap();
    let report = run_radarr_import_with(&pool, Some(&tmdb), &path, "sqlite3", false, &progress)
        .await
        .unwrap();
    after_import(&pool, &progress, &report.text(), &report.items)
        .await
        .unwrap();
    let payload: serde_json::Value =
        sqlx::query_scalar("SELECT payload FROM import_items WHERE run_id = $1 AND position = 0")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let clients = LibraryClients {
        tmdb: Some(tmdb),
        musicbrainz: None,
    };
    run_library(&pool, &clients, run_id).await.unwrap();
    let movie_id = movies::movie_by_tmdb_id(&pool, 910_001)
        .await
        .unwrap()
        .unwrap()
        .id;
    assert_eq!(
        movie_files_and_refreshes(&pool, movie_id).await,
        (1, 1),
        "the first run's"
    );

    // Back to how a stop just after the movie's transaction leaves it.
    sqlx::query("DELETE FROM movie_files WHERE movie_id = $1")
        .bind(movie_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM commands WHERE name = 'RefreshMovie'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE import_items SET status = 'working', step = 'added', created_id = $2, outcome = NULL
         WHERE run_id = $1 AND position = 0",
    )
    .bind(run_id)
    .bind(movie_id)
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
        movie_files_and_refreshes(&pool, movie_id).await,
        (0, 0),
        "the stop's state"
    );

    let summary = run_library(&pool, &clients, run_id).await.unwrap();
    assert_eq!(summary, "Added the import's 2 movies and collections");
    let (status, step, outcome): (String, String, String) = sqlx::query_as(
        "SELECT status, step, outcome FROM import_items WHERE run_id = $1 AND position = 0",
    )
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (status.as_str(), step.as_str(), outcome.as_str()),
        (
            "done",
            "finished",
            "Possible Heist (2021): added with its file"
        ),
        "gone on with its file, not 'already in Denkeeper'"
    );
    assert_eq!(
        movie_files_and_refreshes(&pool, movie_id).await,
        (1, 1),
        "Radarr's file came, and the refresh was queued"
    );
    let movies_in: i64 = sqlx::query_scalar("SELECT count(*) FROM movies")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(movies_in, 1, "no second movie");
}
