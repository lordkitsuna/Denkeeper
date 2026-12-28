//! The Lidarr import (D177, 19l) against PostgreSQL (`db-tests`). Needs
//! the `sqlite3` program; each test passes without it.
#![cfg(feature = "db-tests")]
// Unwrapping is fine in tests; clippy's in-test allowance doesn't reach
// helper functions.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use denkeeper_db::music;
use denkeeper_fakes::music_brainz::FakeMusicBrainz;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_profiles::Library;
use denkeeper_server::lidarr_import::lidarr_run::run_lidarr_import;
use denkeeper_server::lidarr_import::test_fixture::{LIBRARY_ROWS, PROVIDER_ROWS, lidarr_database};
use denkeeper_test_support::fixtures::ARTIST;
use serde_json::json;
use sqlx::PgPool;

/// Lidarr's settings land in the music library; a second run changes
/// nothing; a dry run writes nothing.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn lidarrs_settings_come_over_into_the_music_library(pool: PgPool) {
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = lidarr_database(folder.path(), "") else {
        return;
    };
    let before = music::music_quality_profiles(&pool).await.unwrap();
    let dry = run_lidarr_import(&pool, None, &path, "sqlite3", true)
        .await
        .unwrap();
    assert!(dry.log.is_none(), "a dry run writes no import log");
    assert!(
        dry.text().ends_with("Dry run: nothing was written."),
        "a dry run says it wrote nothing: {}",
        dry.text()
    );
    assert_eq!(music::music_quality_profiles(&pool).await.unwrap(), before);

    let report = run_lidarr_import(&pool, None, &path, "sqlite3", false)
        .await
        .unwrap();
    let log = report.log.as_ref().unwrap();
    assert_eq!(log.failures, 0, "{}", report.text());

    let tags = denkeeper_db::library::tags(&pool).await.unwrap();
    let loud = tags.iter().find(|tag| tag.label == "loud").unwrap().id;

    let lossless = music::music_quality_profiles(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|profile| profile.name == "Lossless")
        .unwrap();
    assert_eq!(lossless.cutoff, 1000);
    assert!(
        lossless.upgrade_allowed,
        "the Lossless profile keeps its upgrades allowed"
    );
    let formats = denkeeper_db::profiles::formats_in(&pool, Library::Music)
        .await
        .unwrap();
    let flac = formats
        .iter()
        .find(|format| format.name == "FLAC release")
        .unwrap();
    assert!(
        !formats.iter().any(|format| format.name == "Broken"),
        "the Broken format is not imported: {:?}",
        formats
            .iter()
            .map(|format| &format.name)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        lossless.format_items,
        [(flac.id, 10)],
        "the broken one's score dropped"
    );
    assert_eq!(lossless.cutoff_format_score, 10);
    let listed = lossless
        .items
        .iter()
        .map(|item| item.items.len().max(1))
        .sum::<usize>();
    assert_eq!(listed, 39, "every quality listed, those it lacked added");
    // Each where the defaults rank it (D192): Unknown, which Lidarr's
    // profile lists first, stays lowest, and DSD ranks highest.
    assert_eq!(lossless.items[0].quality, Some(0));
    let last = lossless.items.last().unwrap();
    assert_eq!((last.quality, last.allowed), (Some(38), false));
    assert!(
        report
            .text()
            .contains("Music quality profile Lossless: 35 qualities it didn't list added"),
        "the report lists the qualities added to Lossless: {}",
        report.text()
    );

    let metadata = music::music_metadata_profiles(&pool).await.unwrap();
    let albums_only = metadata
        .iter()
        .find(|profile| profile.name == "Albums only")
        .unwrap();
    // Lidarr's two listed, the rest added; Unknown as Official (D191).
    assert_eq!(albums_only.release_statuses.len(), 8);
    assert_eq!(
        denkeeper_profiles::music_profiles::allowed_names(
            &albums_only.release_statuses,
            &denkeeper_profiles::music_profiles::RELEASE_STATUSES
        ),
        ["Official", "Unknown"]
    );
    assert!(
        !metadata
            .iter()
            .any(|profile| profile.name == "Nothing official"),
        "the Nothing official metadata profile is not imported"
    );
    assert_eq!(
        metadata
            .iter()
            .filter(|profile| profile.name == "None")
            .count(),
        1,
        "Denkeeper's own None kept"
    );

    let roots = music::music_root_folders(&pool).await.unwrap();
    let root = roots.iter().find(|root| root.path == "/music").unwrap();
    assert_eq!(root.settings.name, "Music");
    assert_eq!(root.settings.default_metadata_profile_id, albums_only.id);
    assert_eq!(root.settings.default_quality_profile_id, lossless.id);
    assert_eq!(root.settings.default_monitor_option, "first");
    assert_eq!(root.settings.default_new_item_monitor_option, "new");
    assert_eq!(root.settings.default_tags, [loud]);

    let flac_definition = music::music_quality_definitions(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.quality == 6)
        .unwrap();
    assert_eq!(
        (
            flac_definition.title.as_str(),
            flac_definition.min_size,
            flac_definition.max_size,
            flac_definition.preferred_size
        ),
        ("FLAC lossless", Some(10.0), Some(1400.0), Some(1000.0))
    );

    let delays = music::music_delay_profiles(&pool).await.unwrap();
    let default = delays
        .iter()
        .find(|profile| profile.tags.is_empty())
        .unwrap();
    assert_eq!(
        (
            default.preferred_protocol.as_str(),
            default.usenet_delay,
            default.bypass_if_highest_quality
        ),
        ("torrent", 45, true)
    );
    let tagged = delays
        .iter()
        .find(|profile| profile.tags == [loud])
        .unwrap();
    assert_eq!(
        (
            tagged.enable_torrent,
            tagged.bypass_if_above_custom_format_score,
            tagged.minimum_custom_format_score
        ),
        (false, true, 50)
    );

    let releases = music::music_release_profiles(&pool).await.unwrap();
    let summary: Vec<(Vec<String>, bool, Vec<i32>)> = releases
        .iter()
        .map(|profile| {
            (
                profile.required.clone(),
                profile.enabled,
                profile.tags.clone(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (vec!["FLAC".to_owned()], true, vec![loud]),
            (vec!["WEB".to_owned()], false, vec![]),
        ],
        "the indexer's one added disabled, the empty one left"
    );

    let naming = music::music_naming_config(&pool).await.unwrap();
    assert!(
        naming.rename_tracks,
        "the naming settings keep track renaming on"
    );
    assert_eq!(naming.standard_track_format, "{track:00} {Track Title}");

    // Again: everything is there, nothing is added twice.
    let again = run_lidarr_import(&pool, None, &path, "sqlite3", false)
        .await
        .unwrap();
    assert_eq!(again.log.as_ref().unwrap().failures, 0, "{}", again.text());
    assert_eq!(music::music_release_profiles(&pool).await.unwrap().len(), 2);
    assert_eq!(music::music_delay_profiles(&pool).await.unwrap().len(), 2);
    assert_eq!(
        music::music_root_folders(&pool).await.unwrap().len(),
        roots.len()
    );
    assert_eq!(
        music::music_metadata_profiles(&pool).await.unwrap().len(),
        metadata.len()
    );
    assert!(
        again.text().contains("Root folders: 0 to create"),
        "{}",
        again.text()
    );
}

/// MusicBrainz's side of the fixture's artist: three release groups (one
/// a single), `First` with release `b1` and `Second` with `b3`, two
/// tracks each.
fn serve_artist(fake: &FakeMusicBrainz) {
    fake.serve(
        &format!("/artist/{ARTIST}?inc=aliases+genres+ratings+url-rels"),
        json!({"id": ARTIST, "name": "Made Up Band", "sort-name": "Band, Made Up",
               "type": "Group", "life-span": {"ended": false}}),
    );
    fake.serve(
        &format!("/release-group?artist={ARTIST}&inc=artist-credits&limit=100&offset=0"),
        json!({"release-group-count": 3, "release-groups": [
            {"id": "a1", "title": "First", "primary-type": "Album", "first-release-date": "2001"},
            {"id": "a2", "title": "A Single", "primary-type": "Single", "first-release-date": "2003"},
            {"id": "a3", "title": "Second", "primary-type": "Album", "first-release-date": "2005-06"}
        ]}),
    );
    for (group, release) in [("a1", "b1"), ("a3", "b3")] {
        fake.serve(
            &format!("/release?inc=media+recordings+artist-credits+labels&limit=100&offset=0&release-group={group}"),
            json!({"release-count": 1, "releases": [{"id": release, "title": "Release",
                   "status": "Official", "country": "GB",
                   "media": [{"position": 1, "format": "CD", "tracks": [
                       {"id": format!("{release}-t1"), "number": "1", "title": "One", "position": 1,
                        "length": 1000, "recording": {"id": format!("{release}-r1")}},
                       {"id": format!("{release}-t2"), "number": "2", "title": "Two", "position": 2,
                        "length": 1000, "recording": {"id": format!("{release}-r2")}}
                   ]}]}]}),
        );
    }
}

/// Has every `RefreshArtist` queued from here on noted in
/// `refresh_seen` with its body and how many track files there were
/// then.
async fn note_track_files_at_refresh(pool: &PgPool) {
    sqlx::raw_sql(
        "CREATE TABLE refresh_seen (seen integer GENERATED ALWAYS AS IDENTITY, body jsonb, track_files bigint);
         CREATE FUNCTION note_refresh() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
             IF NEW.name = 'RefreshArtist' THEN
                 INSERT INTO refresh_seen (body, track_files) SELECT NEW.body, count(*) FROM track_files;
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

/// A track file's path, quality, revision, release group, track count
/// and added date.
type FileSummary<'a> = (&'a str, i32, i16, Option<&'a str>, usize, String);

/// Lidarr's artists come from MusicBrainz with its settings, their
/// albums monitored as Lidarr had them and its track files linked to
/// their tracks; its exclusions come too. Without MusicBrainz no artist
/// comes; a second run adds nothing.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn lidarrs_artists_come_with_their_albums_and_files(pool: PgPool) {
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = lidarr_database(folder.path(), LIBRARY_ROWS) else {
        return;
    };
    let dry = run_lidarr_import(&pool, None, &path, "sqlite3", true)
        .await
        .unwrap();
    let artists: Vec<_> = dry
        .plan
        .artists
        .iter()
        .map(|artist| (artist.item.name.as_str(), artist.item.action, artist.files))
        .collect();
    use denkeeper_server::upstream_import::plan_item::Action;
    assert_eq!(
        artists,
        [
            ("Made Up Band", Action::Create, 3),
            ("Nobody Known", Action::Skip, 0)
        ]
    );
    assert!(
        dry.text().contains("Track files of those artists: 3"),
        "{}",
        dry.text()
    );

    // No MusicBrainz: the settings and exclusions come, the artist fails.
    let without = run_lidarr_import(&pool, None, &path, "sqlite3", false)
        .await
        .unwrap();
    assert_eq!(
        without.log.as_ref().unwrap().failures,
        1,
        "{}",
        without.text()
    );
    assert!(
        music::artist_views(&pool, None).await.unwrap().is_empty(),
        "without MusicBrainz no artist is added"
    );

    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client = MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap();
    note_track_files_at_refresh(&pool).await;
    let report = run_lidarr_import(&pool, Some(&client), &path, "sqlite3", false)
        .await
        .unwrap();
    let log = report.log.as_ref().unwrap();
    assert_eq!(log.failures, 0, "{}", report.text());
    let text = report.text();
    assert!(
        text.contains("Artist Made Up Band: added with 2 albums as in Lidarr and 2 track files"),
        "{text}"
    );
    let seen: Vec<(serde_json::Value, i64)> =
        sqlx::query_as("SELECT body, track_files FROM refresh_seen ORDER BY seen")
            .fetch_all(&pool)
            .await
            .unwrap();
    let artist_id = music::artist_id_by_foreign(&pool, ARTIST)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        seen,
        [(json!({"artistIds": [artist_id], "isNewArtist": true}), 2)],
        "one refresh queued, once Lidarr's 2 track files were in"
    );
    assert!(
        text.contains("1 album(s) Lidarr has aren't among MusicBrainz's"),
        "{text}"
    );
    assert!(
        text.contains("1 track file(s) hold no track MusicBrainz lists now"),
        "{text}"
    );

    let tags = denkeeper_db::library::tags(&pool).await.unwrap();
    let loud = tags.iter().find(|tag| tag.label == "loud").unwrap().id;
    let lossless = music::music_quality_profiles(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|profile| profile.name == "Lossless")
        .unwrap();
    let albums_only = music::music_metadata_profiles(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|profile| profile.name == "Albums only")
        .unwrap();
    let artists = music::artist_views(&pool, None).await.unwrap();
    assert_eq!(artists.len(), 1);
    let artist = &artists[0];
    assert_eq!(
        (
            artist.foreign_artist_id.as_str(),
            artist.path.as_str(),
            artist.monitored,
            artist.monitor_new_items.as_str(),
            artist.quality_profile_id,
            artist.metadata_profile_id,
            artist.tags.as_slice(),
            artist.add_options.is_none(),
        ),
        (
            ARTIST,
            "/music/Made Up Band",
            true,
            "new",
            lossless.id,
            albums_only.id,
            [loud].as_slice(),
            true
        )
    );
    assert_eq!(artist.added.to_rfc3339(), "2020-02-03T04:05:06+00:00");

    let albums: Vec<(String, bool, bool)> = sqlx::query_as(
        "SELECT foreign_album_id, monitored, any_release_ok FROM albums ORDER BY foreign_album_id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        albums,
        [
            ("a1".to_owned(), false, false),
            ("a3".to_owned(), true, true)
        ],
        "the single isn't in the profile; Lidarr's monitoring kept"
    );
    let monitored: Vec<String> = sqlx::query_scalar(
        "SELECT foreign_release_id FROM album_releases WHERE monitored ORDER BY foreign_release_id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(monitored, ["b1", "b3"]);

    let files = music::track_files(&pool, &music::TrackFileSelection::Artist(artist.id))
        .await
        .unwrap();
    let summary: Vec<FileSummary> = files
        .iter()
        .map(|file| {
            (
                file.path.as_str(),
                file.quality_id,
                file.revision_version,
                file.release_group.as_deref(),
                file.track_ids.len(),
                file.date_added.to_rfc3339(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                "/music/Made Up Band/First (2001)/01 - One.flac",
                6,
                2,
                Some("GRP"),
                1,
                "2021-01-02T03:04:05+00:00".to_owned()
            ),
            (
                "/music/Made Up Band/First (2001)/02 - Two.flac",
                6,
                1,
                None,
                1,
                "2021-01-02T03:04:05+00:00".to_owned()
            ),
        ]
    );
    assert_eq!(files[0].media_info["audioFormat"], "FLAC");
    assert_eq!(files[0].size, 31_000_000);
    assert_eq!(
        files[0].scene_name.as_deref(),
        Some("Made.Up.Band-First-FLAC-GRP")
    );

    let exclusions = music::music_exclusions(&pool).await.unwrap();
    assert_eq!(exclusions.len(), 1);
    assert_eq!(exclusions[0].name, "Excluded Band");

    // Again: the artist is there, nothing is added twice.
    let again = run_lidarr_import(&pool, Some(&client), &path, "sqlite3", false)
        .await
        .unwrap();
    assert_eq!(again.log.as_ref().unwrap().failures, 0, "{}", again.text());
    assert_eq!(again.plan.artists[0].item.action, Action::Skip);
    assert_eq!(music::artist_views(&pool, None).await.unwrap().len(), 1);
    assert_eq!(music::music_exclusions(&pool).await.unwrap().len(), 1);
    assert_eq!(
        music::track_files(&pool, &music::TrackFileSelection::Artist(artist.id))
            .await
            .unwrap()
            .len(),
        2
    );
}

/// A track file Denkeeper has a record of already (a scan found it
/// first) is kept as recorded, and the report says so; the others come
/// with Lidarr's quality.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_track_file_recorded_already_is_reported(pool: PgPool) {
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = lidarr_database(folder.path(), LIBRARY_ROWS) else {
        return;
    };
    sqlx::query(
        "INSERT INTO track_files (path, size, modified, quality_id)
         VALUES ('/music/Made Up Band/First (2001)/01 - One.flac', 1, now(), 0)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client = MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap();
    let report = run_lidarr_import(&pool, Some(&client), &path, "sqlite3", false)
        .await
        .unwrap();
    let text = report.text();
    assert_eq!(report.log.as_ref().unwrap().failures, 0, "{text}");
    for line in [
        "Artist Made Up Band: added with 2 albums as in Lidarr and 1 track files",
        "Artist Made Up Band: 1 track file(s) were recorded here already (a scan found them first)",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    let files: Vec<(String, i32, i64)> =
        sqlx::query_as("SELECT path, quality_id, size FROM track_files ORDER BY path")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        files,
        [
            (
                "/music/Made Up Band/First (2001)/01 - One.flac".to_owned(),
                0,
                1
            ),
            (
                "/music/Made Up Band/First (2001)/02 - Two.flac".to_owned(),
                6,
                32_000_000
            ),
        ],
        "the record there kept, the other with Lidarr's quality"
    );
}

/// Lidarr's providers come into the music's: a client, the indexer
/// using it (and named by a release profile, now enabled for it), a
/// connection with its events, an import list with its profiles, Kodi's
/// settings, an auto tagging rule with its ids mapped. What Denkeeper
/// lacks or can't use is skipped; a second run adds nothing.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn lidarrs_providers_come_into_the_music(pool: PgPool) {
    use denkeeper_server::upstream_import::plan_item::Action;
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = lidarr_database(folder.path(), PROVIDER_ROWS) else {
        return;
    };
    let report = run_lidarr_import(&pool, None, &path, "sqlite3", false)
        .await
        .unwrap();
    assert_eq!(
        report.log.as_ref().unwrap().failures,
        0,
        "{}",
        report.text()
    );
    let actions = |items: &[denkeeper_server::upstream_import::plan_item::PlanItem]| {
        items.iter().map(|item| item.action).collect::<Vec<_>>()
    };
    assert_eq!(
        actions(&report.plan.indexers),
        [Action::Create, Action::Skip]
    );
    assert_eq!(actions(&report.plan.remote_path_mappings), [Action::Skip]);
    assert_eq!(
        actions(&report.plan.import_lists),
        [Action::Create, Action::Skip]
    );
    assert_eq!(
        actions(&report.plan.auto_tags),
        [Action::Create, Action::Skip]
    );
    assert_eq!(report.plan.metadata[1].action, Action::Skip);

    let loud = denkeeper_db::library::tags(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|tag| tag.label == "loud")
        .unwrap()
        .id;
    let clients = denkeeper_db::downloads::download_clients(&pool, Library::Music)
        .await
        .unwrap();
    assert_eq!(clients.len(), 1);
    assert_eq!(clients[0].definition.settings["musicCategory"], "lidarr");
    let indexers = denkeeper_db::indexers::indexers(&pool, Library::Music)
        .await
        .unwrap();
    assert_eq!(indexers.len(), 1);
    let geek = &indexers[0];
    assert_eq!(
        (
            geek.definition.name.as_str(),
            geek.definition.download_client_id,
            geek.definition.tags.as_slice(),
            geek.definition.priority
        ),
        ("NZBgeek", Some(clients[0].id), [loud].as_slice(), 20)
    );
    let releases = music::music_release_profiles(&pool).await.unwrap();
    let web = releases
        .iter()
        .find(|profile| profile.required == ["WEB"])
        .unwrap();
    assert!(web.enabled, "its indexer came");
    assert_eq!(web.indexer_id, geek.id);

    let connections = denkeeper_db::connections::connections(&pool, Library::Music)
        .await
        .unwrap();
    assert_eq!(connections.len(), 1);
    let mut events = connections[0].definition.events.clone();
    events.sort();
    assert_eq!(events, ["ArtistAdd", "Grab", "ReleaseImport"]);

    let lists = music::music_import_lists(&pool).await.unwrap();
    assert_eq!(lists.len(), 1);
    let list = &lists[0].definition;
    let lossless = music::music_quality_profiles(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|profile| profile.name == "Lossless")
        .unwrap()
        .id;
    let albums_only = music::music_metadata_profiles(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|profile| profile.name == "Albums only")
        .unwrap()
        .id;
    assert_eq!(
        (
            list.name.as_str(),
            list.should_monitor.as_str(),
            list.should_monitor_existing,
            list.should_search,
            list.enable_automatic_add,
            list.root_folder_path.as_str(),
            list.monitor_new_items.as_str(),
            list.quality_profile_id,
            list.metadata_profile_id,
            list.tags.as_slice(),
        ),
        (
            "Series list",
            "specificAlbum",
            true,
            false,
            true,
            "/music",
            "new",
            lossless,
            albums_only,
            [loud].as_slice()
        )
    );

    let consumers = denkeeper_db::metadata::metadata_consumers(&pool, Library::Music)
        .await
        .unwrap();
    let kodi = consumers
        .iter()
        .find(|row| row.definition.implementation == "XbmcMetadata")
        .unwrap();
    assert!(
        kodi.definition.enable,
        "the Kodi metadata consumer comes enabled"
    );
    assert_eq!(kodi.definition.settings["artistMetadata"], true);
    assert_eq!(kodi.definition.settings["albumMetadata"], false);

    let rules = denkeeper_db::library::auto_tags_in(&pool, Library::Music)
        .await
        .unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].name, "Loud albums");
    assert_eq!(rules[0].tags, [loud]);
    assert!(
        rules[0].remove_tags_automatically,
        "the Loud albums rule keeps removing its tags automatically"
    );
    assert_eq!(rules[0].specifications[0]["fields"]["value"], loud);
    assert_eq!(rules[0].specifications[1]["fields"]["value"], albums_only);

    let again = run_lidarr_import(&pool, None, &path, "sqlite3", false)
        .await
        .unwrap();
    assert_eq!(again.log.as_ref().unwrap().failures, 0, "{}", again.text());
    assert_eq!(
        denkeeper_db::indexers::indexers(&pool, Library::Music)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(music::music_import_lists(&pool).await.unwrap().len(), 1);
    assert_eq!(
        denkeeper_db::library::auto_tags_in(&pool, Library::Music)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(music::music_release_profiles(&pool).await.unwrap().len(), 2);
}

/// `ImportLidarr` runs the import; its report is the message. A file
/// that isn't there fails the command.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_lidarr_import_command_reports_as_its_message(pool: PgPool) {
    use denkeeper_db::commands::{self, Priority, Registry, Trigger};
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = lidarr_database(folder.path(), "") else {
        return;
    };
    let mut registry = Registry::new();
    denkeeper_server::lidarr_import::lidarr_run::register(&mut registry, pool.clone(), None);
    let new = registry
        .new_command(
            "ImportLidarr",
            json!({"path": path, "dryRun": true}),
            Priority::Normal,
            Trigger::Manual,
        )
        .unwrap();
    let command = commands::push(&pool, &new).await.unwrap().command().clone();
    let message = registry
        .get("ImportLidarr")
        .unwrap()
        .start(command)
        .await
        .unwrap()
        .unwrap();
    assert!(message.contains("Metadata profiles:"), "{message}");
    assert!(
        message.ends_with("Dry run: nothing was written."),
        "{message}"
    );
    assert!(
        music::music_release_profiles(&pool)
            .await
            .unwrap()
            .is_empty(),
        "a dry run adds no release profile"
    );
    let missing = registry
        .new_command(
            "ImportLidarr",
            json!({"path": "/nowhere/lidarr.db"}),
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
        .get("ImportLidarr")
        .unwrap()
        .start(command)
        .await
        .unwrap_err();
    assert!(error.message.contains("doesn't exist"), "{}", error.message);
    // Each run is recorded for the page (D194): the dry run done with
    // its report, the missing file failed with why.
    let runs = denkeeper_db::imports::recent_runs(&pool, 5).await.unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].stage, "failed");
    assert!(
        runs[0]
            .report
            .as_deref()
            .unwrap_or_default()
            .contains("doesn't exist"),
        "{:?}",
        runs[0].report
    );
    assert_eq!((runs[1].stage.as_str(), runs[1].dry_run), ("done", true));
    assert_eq!(runs[1].report.as_deref(), Some(message.as_str()));
}

/// From the page (D194): `ImportLidarr` records its run and stages the
/// artist; its message says the library goes on in the background, and
/// `ImportLibrary` adds the artist as the import itself would.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_lidarr_import_command_leaves_its_artists_to_the_background(pool: PgPool) {
    use std::sync::Arc;

    use denkeeper_db::commands::{self, Priority, Registry, Trigger};
    use denkeeper_server::import_job::library_job::{self, LibraryClients};
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = lidarr_database(folder.path(), LIBRARY_ROWS) else {
        return;
    };
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::lidarr_import::lidarr_run::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
    );
    library_job::register(
        &mut registry,
        pool.clone(),
        LibraryClients {
            tmdb: None,
            musicbrainz: Some(client),
        },
    );
    let new = registry
        .new_command(
            "ImportLidarr",
            json!({"path": path, "dryRun": false}),
            Priority::Normal,
            Trigger::Manual,
        )
        .unwrap();
    let command = commands::push(&pool, &new).await.unwrap().command().clone();
    let import_id = command.id;
    let message = registry
        .get("ImportLidarr")
        .unwrap()
        .start(command)
        .await
        .unwrap()
        .unwrap();
    assert!(
        message
            .contains("1 artists to add from MusicBrainz: they're being added in the background"),
        "{message}"
    );
    assert!(
        music::artist_views(&pool, None).await.unwrap().is_empty(),
        "the artists are added in the background, not by the command"
    );
    let run = denkeeper_db::imports::run_of_command(&pool, import_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (run.program.as_str(), run.stage.as_str()),
        ("lidarr", "library")
    );

    let job = sqlx::query_scalar::<_, i32>(
        "SELECT id FROM commands WHERE name = 'ImportLibrary' AND status = 'queued'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let job = commands::get(&pool, job).await.unwrap().unwrap();
    let summary = registry
        .get("ImportLibrary")
        .unwrap()
        .start(job)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(summary, "Added the import's 1 artists");
    let outcome: String = sqlx::query_scalar("SELECT outcome FROM import_items WHERE run_id = $1")
        .bind(run.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        outcome.contains("Artist Made Up Band: added with 2 albums as in Lidarr and 2 track files"),
        "{outcome}"
    );
    assert_eq!(music::artist_views(&pool, None).await.unwrap().len(), 1);
    let finished = denkeeper_db::imports::import_run(&pool, run.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(finished.stage, "done");
}

/// Stages the Lidarr database at `path` in a new run from the page, as
/// the import command does; the run's id and its report.
async fn stage_page_import(
    pool: &PgPool,
    client: &MusicBrainzClient,
    path: &std::path::Path,
) -> (i32, String) {
    use denkeeper_server::import_job::import_progress::ImportProgress;
    use denkeeper_server::import_job::library_job::after_import;
    use denkeeper_server::lidarr_import::lidarr_run::run_lidarr_import_with;
    let progress = ImportProgress::start(pool, "lidarr", false, None, path.to_str().unwrap())
        .await
        .unwrap();
    let report = run_lidarr_import_with(pool, Some(client), path, "sqlite3", false, &progress)
        .await
        .unwrap();
    let text = after_import(pool, &progress, &report.text(), &report.items)
        .await
        .unwrap();
    (progress.run_id().unwrap(), text)
}

/// The `RefreshArtist` commands queued.
async fn artist_refreshes(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM commands WHERE name = 'RefreshArtist'")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// An artist whose refresh from MusicBrainz failed after its row went
/// in (A1): the item fails, where it counted done before with its
/// albums' monitoring and track files never applied, keeping its step
/// and the artist it made; nothing is queued for it. The next import of
/// Lidarr carries it in and finishes it: Lidarr's album monitoring and
/// track files land and the artist's first refresh is queued.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_artist_whose_refresh_failed_is_finished_by_the_next_import(pool: PgPool) {
    use std::sync::Arc;

    use denkeeper_server::import_job::library_job::{LibraryClients, run_library};
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = lidarr_database(folder.path(), LIBRARY_ROWS) else {
        return;
    };
    let fake = FakeMusicBrainz::start().await;
    // Only the artist answers, so it is added; its albums don't, so its
    // refresh fails.
    fake.serve(
        &format!("/artist/{ARTIST}?inc=aliases+genres+ratings+url-rels"),
        json!({"id": ARTIST, "name": "Made Up Band", "sort-name": "Band, Made Up",
               "type": "Group", "life-span": {"ended": false}}),
    );
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let clients = LibraryClients {
        tmdb: None,
        musicbrainz: Some(client.clone()),
    };
    let (first, _) = stage_page_import(&pool, &client, &path).await;
    let summary = run_library(&pool, &clients, first).await.unwrap();
    assert!(summary.contains("1 failed"), "{summary}");
    let artist_id = music::artist_id_by_foreign(&pool, ARTIST)
        .await
        .unwrap()
        .unwrap();
    let (status, step, created, outcome): (String, String, Option<i32>, String) = sqlx::query_as(
        "SELECT status, step, created_id, outcome FROM import_items WHERE run_id = $1",
    )
    .bind(first)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (status.as_str(), step.as_str(), created),
        ("failed", "added", Some(artist_id)),
        "failed half added, with the artist it made: {outcome}"
    );
    assert!(
        outcome.contains("its refresh from MusicBrainz failed"),
        "{outcome}"
    );
    assert_eq!(artist_refreshes(&pool).await, 0, "no refresh queued yet");

    // MusicBrainz answers again; the next import finishes it.
    serve_artist(&fake);
    let (second, text) = stage_page_import(&pool, &client, &path).await;
    assert!(
        text.contains(
            "1 item(s) an earlier import left half added are finished in the background too"
        ),
        "{text}"
    );
    let summary = run_library(&pool, &clients, second).await.unwrap();
    assert_eq!(summary, "Added the import's 1 artists");
    let (status, step, outcome): (String, String, String) =
        sqlx::query_as("SELECT status, step, outcome FROM import_items WHERE run_id = $1")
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
        outcome.contains("Artist Made Up Band: added with 2 albums as in Lidarr and 2 track files"),
        "{outcome}"
    );
    let albums: Vec<(String, bool, bool)> = sqlx::query_as(
        "SELECT foreign_album_id, monitored, any_release_ok FROM albums ORDER BY foreign_album_id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        albums,
        [
            ("a1".to_owned(), false, false),
            ("a3".to_owned(), true, true)
        ],
        "Lidarr's monitoring applied"
    );
    assert_eq!(artist_refreshes(&pool).await, 1, "its refresh queued once");
    assert_eq!(
        music::artist_views(&pool, None).await.unwrap().len(),
        1,
        "finished on the artist it made"
    );
}
