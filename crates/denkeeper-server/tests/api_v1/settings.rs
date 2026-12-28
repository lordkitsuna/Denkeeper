//! Root folders, media management and other settings, naming and auto tagging.

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use denkeeper_db::commands::Registry;
use denkeeper_fakes::music_brainz::FakeMusicBrainz;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::{ARTIST, command};
use denkeeper_test_support::http::send;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{SPEC, app, app_with_folders, names, serve_artist};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_root_folders_carry_lidarrs_settings(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    let tag = send(
        &app,
        "POST",
        "/api/v1/tag",
        Some(json!({"label": "lossless"})),
    )
    .await;
    assert_eq!(tag.status, StatusCode::CREATED);
    assert!(
        tag.location.unwrap().contains("/api/v1/tag/"),
        "the created tag's Location header points at the tag"
    );
    let tag = tag.body["id"].clone();

    let missing = send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(json!({"path": path, "defaultMetadataProfileId": 99, "defaultQualityProfileId": 0})),
    )
    .await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    let fields: Vec<&str> = missing
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(
        fields,
        [
            "Name",
            "DefaultMetadataProfileId",
            "DefaultQualityProfileId"
        ]
    );

    let created = send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(json!({
            "name": "Music", "path": path, "defaultMetadataProfileId": metadata,
            "defaultQualityProfileId": quality, "defaultMonitorOption": "future",
            "defaultNewItemMonitorOption": "new", "defaultTags": [tag, 999],
        })),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check("post", "/api/v1/rootfolder", created.status, &created.body);
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v1/rootfolder/{id}").as_str())
    );
    assert_eq!(created.body["defaultMonitorOption"], "future");
    assert_eq!(
        created.body["defaultTags"],
        json!([tag]),
        "unknown tags dropped"
    );
    assert_eq!(created.body["accessible"], true);

    // A root folder's default tag holds the tag in use, as Lidarr's
    // `TagDetails.InUse` counts root folders.
    let refused = send(&app, "DELETE", &format!("/api/v1/tag/{tag}"), None).await;
    assert_eq!(
        refused.status,
        StatusCode::CONFLICT,
        "a root folder's default tag can't be deleted: {}",
        refused.body
    );
    let kept = send(&app, "GET", &format!("/api/v1/rootfolder/{id}"), None).await;
    assert_eq!(
        kept.body["defaultTags"],
        json!([tag]),
        "the refused delete left the folder's tags"
    );

    let again = send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Again", "path": path, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    assert_eq!(again.body[0]["errorCode"], "RootFolderValidator");

    let list = send(&app, "GET", "/api/v1/rootfolder", None).await;
    spec.check("get", "/api/v1/rootfolder", list.status, &list.body);
    assert_eq!(names(&list.body), ["Music"]);
    let movies = send(&app, "GET", "/api/v3/rootfolder", None).await;
    assert_eq!(movies.body, json!([]), "a music folder isn't the movies'");

    let edited = send(
        &app,
        "PUT",
        &format!("/api/v1/rootfolder/{id}"),
        Some(json!({"id": id, "name": "Lossless", "path": path,
                    "defaultMetadataProfileId": metadata, "defaultQualityProfileId": quality,
                    "defaultMonitorOption": "none", "defaultTags": []})),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check(
        "put",
        "/api/v1/rootfolder/{id}",
        edited.status,
        &edited.body,
    );
    let got = send(&app, "GET", &format!("/api/v1/rootfolder/{id}"), None).await;
    spec.check("get", "/api/v1/rootfolder/{id}", got.status, &got.body);
    assert_eq!(
        (
            &got.body["name"],
            &got.body["defaultMonitorOption"],
            &got.body["defaultTags"]
        ),
        (&json!("Lossless"), &json!("none"), &json!([]))
    );
    let moved = send(
        &app,
        "PUT",
        &format!("/api/v1/rootfolder/{id}"),
        Some(json!({"id": id, "name": "Lossless", "path": "/elsewhere",
                    "defaultMetadataProfileId": metadata, "defaultQualityProfileId": quality})),
    )
    .await;
    assert_eq!(moved.status, StatusCode::BAD_REQUEST);

    let details = send(&app, "GET", "/api/v1/tag/detail", None).await;
    spec.check("get", "/api/v1/tag/detail", details.status, &details.body);
    assert_eq!(details.body[0]["artistIds"], json!([]));

    let deleted = send(&app, "DELETE", &format!("/api/v1/rootfolder/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(
        send(&app, "GET", &format!("/api/v1/rootfolder/{id}"), None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let removed = send(&app, "DELETE", &format!("/api/v1/tag/{tag}"), None).await;
    assert_eq!(removed.status, StatusCode::OK);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_auto_tagging_has_lidarrs_rules(pool: PgPool) {
    let server_folders = TestFolders::new();
    let spec: &Spec = &SPEC;
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        None,
        server_folders.cloned(),
    );
    let app = app_with_folders(pool.clone(), Some(client), &server_folders);
    let schema = send(&app, "GET", "/api/v1/autotagging/schema", None).await;
    // Lidarr's spec documents no body here.
    assert_eq!(schema.status, StatusCode::OK);
    let names: Vec<&str> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["implementation"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "GenreSpecification",
            "MetadataProfileSpecification",
            "MonitoredSpecification",
            "QualityProfileSpecification",
            "RootFolderSpecification",
            "StatusSpecification",
            "TagSpecification",
        ]
    );
    let tag = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["implementation"] == "TagSpecification")
        .unwrap();
    assert_eq!(tag["fields"][0]["type"], "artistTag");

    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    let tag_id = |label: &'static str| {
        let app = app.clone();
        async move {
            send(&app, "POST", "/api/v1/tag", Some(json!({"label": label})))
                .await
                .body["id"]
                .as_i64()
                .unwrap()
        }
    };
    let rock = tag_id("rock").await;
    let profiled = tag_id("profiled").await;
    let rule = |name: &str, implementation: &str, fields: Value, tag: i64| {
        json!({"name": name, "removeTagsAutomatically": true, "tags": [tag],
               "specifications": [{"name": "c", "implementation": implementation,
                                   "negate": false, "required": false,
                                   "fields": fields}]})
    };
    for refused in [
        rule(
            "Net",
            "NetworkSpecification",
            json!([{"name": "value", "value": ["HBO"]}]),
            rock,
        ),
        rule(
            "Zero",
            "MetadataProfileSpecification",
            json!([{"name": "value", "value": 0}]),
            rock,
        ),
    ] {
        let answer = send(&app, "POST", "/api/v1/autotagging", Some(refused)).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.body);
    }
    let created = send(
        &app,
        "POST",
        "/api/v1/autotagging",
        Some(rule(
            "Rock",
            "GenreSpecification",
            json!([{"name": "value", "value": ["Rock"]}]),
            rock,
        )),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let rock_rule = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v1/autotagging/{rock_rule}").as_str())
    );
    let by_profile = send(
        &app,
        "POST",
        "/api/v1/autotagging",
        Some(rule(
            "Profiled",
            "MetadataProfileSpecification",
            json!([{"name": "value", "value": metadata}]),
            profiled,
        )),
    )
    .await;
    assert_eq!(
        by_profile.status,
        StatusCode::CREATED,
        "{}",
        by_profile.body
    );
    let listed = send(&app, "GET", "/api/v1/autotagging", None).await;
    spec.check("get", "/api/v1/autotagging", listed.status, &listed.body);
    assert_eq!(listed.body.as_array().unwrap().len(), 2);
    assert_eq!(
        send(&app, "GET", "/api/v5/autotagging", None).await.body,
        json!([])
    );
    let got = send(
        &app,
        "GET",
        &format!("/api/v1/autotagging/{rock_rule}"),
        None,
    )
    .await;
    spec.check("get", "/api/v1/autotagging/{id}", got.status, &got.body);
    assert_eq!(
        send(
            &app,
            "GET",
            &format!("/api/v5/autotagging/{rock_rule}"),
            None
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );

    // The artist's refresh gives it the rules' tags (genre rock).
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata,
            "addOptions": {"monitor": "all"},
        })),
    )
    .await;
    let artist = added.body["id"].as_i64().unwrap();
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command("RefreshArtist", json!({"artistIds": [artist]})))
        .await
        .unwrap();
    let tagged = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None).await;
    assert_eq!(tagged.body["tags"], json!([rock, profiled]));

    // A rule that no longer matches takes its tag off.
    let mut changed = got.body.clone();
    changed["specifications"][0]["fields"][0]["value"] = json!(["jazz"]);
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v1/autotagging/{rock_rule}"),
        Some(changed),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command("RefreshArtist", json!({"artistIds": [artist]})))
        .await
        .unwrap();
    let tagged = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None).await;
    assert_eq!(tagged.body["tags"], json!([profiled]));
    let gone = send(
        &app,
        "DELETE",
        &format!("/api/v1/autotagging/{rock_rule}"),
        None,
    )
    .await;
    assert_eq!(gone.status, StatusCode::OK);
    assert_eq!(
        send(&app, "GET", "/api/v1/autotagging", None)
            .await
            .body
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_settings_are_lidarrs(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool.clone());
    for section in ["host", "mediamanagement", "metadataprovider", "ui"] {
        let path = format!("/api/v1/config/{section}");
        let config = send(&app, "GET", &path, None).await;
        spec.check("get", &path, config.status, &config.body);
        let by_id = send(&app, "GET", &format!("{path}/1"), None).await;
        spec.check("get", &format!("{path}/{{id}}"), by_id.status, &by_id.body);
        assert_eq!(by_id.body, config.body, "{section}");
        let saved = send(&app, "PUT", &format!("{path}/1"), Some(config.body.clone())).await;
        assert_eq!(
            saved.status,
            StatusCode::ACCEPTED,
            "{section}: {}",
            saved.body
        );
        spec.check("put", &format!("{path}/{{id}}"), saved.status, &saved.body);
        assert_eq!(saved.body, config.body, "{section}");
    }

    // Lidarr's defaults; Sonarr's own fields left out.
    let media = send(&app, "GET", "/api/v1/config/mediamanagement", None)
        .await
        .body;
    assert_eq!(media["fileDate"], "none");
    assert_eq!(media["watchLibraryForChanges"], true);
    assert_eq!(media["allowFingerprinting"], "newFiles");
    assert!(
        media.get("episodeTitleRequired").is_none(),
        "Lidarr's media settings leave out Sonarr's episode title setting: {}",
        media
    );
    let metadata = send(&app, "GET", "/api/v1/config/metadataprovider", None)
        .await
        .body;
    assert_eq!(
        metadata,
        json!({"id": 1, "metadataSource": "", "writeAudioTags": "no",
               "scrubAudioTags": false, "embedCoverArt": true})
    );

    // Lidarr's own fields are kept apart, the shared ones shared.
    let mut changed = media.clone();
    changed["fileDate"] = json!("albumReleaseDate");
    changed["createEmptyArtistFolders"] = json!(true);
    changed["recycleBinCleanupDays"] = json!(9);
    let saved = send(
        &app,
        "PUT",
        "/api/v1/config/mediamanagement/1",
        Some(changed),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    assert_eq!(saved.body["fileDate"], "albumReleaseDate");
    let shows = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    assert_eq!(shows["fileDate"], "none");
    assert_eq!(shows["recycleBinCleanupDays"], 9);
    let placing = denkeeper_server::media_settings::music_placing(&pool)
        .await
        .unwrap();
    assert_eq!(placing.file_date, "localAirDate");
    let music = denkeeper_server::media_settings::music_media_management(&pool)
        .await
        .unwrap();
    assert!(
        music.create_empty_artist_folders,
        "the music library keeps its own empty artist folders setting"
    );
    let bad = send(
        &app,
        "PUT",
        "/api/v1/config/mediamanagement/1",
        Some(json!({"fileDate": "localAirDate"})),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);

    // The shared rules hold, and Lidarr's own on the metadata source.
    let mut ui = send(&app, "GET", "/api/v1/config/ui", None).await.body;
    ui["expandSingleByDefault"] = json!(true);
    let saved = send(&app, "PUT", "/api/v1/config/ui/1", Some(ui)).await;
    assert_eq!(saved.body["expandSingleByDefault"], true);
    assert!(
        saved.body.get("timeZone").is_none(),
        "Lidarr's UI settings have no time zone: {}",
        saved.body
    );
    let bad = send(
        &app,
        "PUT",
        "/api/v1/config/metadataprovider/1",
        Some(json!({"metadataSource": "not a url", "writeAudioTags": "no"})),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        bad.body[0]["propertyName"], "MetadataSource",
        "{}",
        bad.body
    );
    let saved = send(
        &app,
        "PUT",
        "/api/v1/config/metadataprovider/1",
        Some(
            json!({"metadataSource": "https://musicbrainz.example/", "writeAudioTags": "newFiles"}),
        ),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    assert_eq!(saved.body["writeAudioTags"], "newFiles");
    assert_eq!(saved.body["embedCoverArt"], true);
    let host = send(&app, "GET", "/api/v1/config/host", None).await.body;
    assert!(
        host.get("trustedNetworks").is_none(),
        "Lidarr's host settings have no trusted networks: {}",
        host
    );
    assert_eq!(host["trustCgnatIpAddresses"], false);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_naming_is_lidarrs(pool: PgPool) {
    use chrono::Datelike;
    let spec: &Spec = &SPEC;
    let app = app(pool);
    let year = chrono::Local::now().year();

    let config = send(&app, "GET", "/api/v1/config/naming", None).await;
    spec.check("get", "/api/v1/config/naming", config.status, &config.body);
    assert_eq!(
        config.body,
        json!({"id": 1, "renameTracks": false, "replaceIllegalCharacters": true,
               "colonReplacementFormat": 4,
               "standardTrackFormat": "{Album Title} ({Release Year})/{Artist Name} - {Album Title} - {track:00} - {Track Title}",
               "multiDiscTrackFormat": "{Album Title} ({Release Year})/{Medium Format} {medium:00}/{Artist Name} - {Album Title} - {track:00} - {Track Title}",
               "artistFolderFormat": "{Artist Name}",
               "includeArtistName": false, "includeAlbumTitle": false,
               "includeQuality": false, "replaceSpaces": false})
    );
    let by_id = send(&app, "GET", "/api/v1/config/naming/1", None).await;
    spec.check(
        "get",
        "/api/v1/config/naming/{id}",
        by_id.status,
        &by_id.body,
    );
    assert_eq!(by_id.body, config.body);

    // The saved settings' examples: renaming is off, so the file keeps its
    // scene name.
    // Lidarr's spec gives the examples no body (its action returns
    // `object`); Lidarr sends one.
    let examples = send(&app, "GET", "/api/v1/config/naming/examples", None).await;
    assert_eq!(examples.status, StatusCode::OK);
    assert_eq!(
        examples.body,
        json!({"singleTrackExample": "Artist.Name.Album.Name.TrackNum.Track.Title.MP3256",
               "multiDiscTrackExample": "Artist.Name.Album.Name.TrackNum.Track.Title.MP3256",
               "artistFolderExample": "The Artist Name"})
    );
    let asked = send(
        &app,
        "GET",
        "/api/v1/config/naming/examples?id=1&renameTracks=true&replaceIllegalCharacters=true\
         &colonReplacementFormat=1\
         &standardTrackFormat=%7BArtist.CleanName%7D.%7Btrack:00%7D.%7BTrack.Title%7D\
         &multiDiscTrackFormat=%7BMedium%20Name%7D%2F%7Bmedium%7D-%7Btrack%7D%20%7BTrack%20Title%7D\
         &artistFolderFormat=%7BArtist%20NameThe%7D",
        None,
    )
    .await;
    assert_eq!(
        asked.body,
        json!({"singleTrackExample": "The.Artist.Name.03.Track.Title.(1)",
               "multiDiscTrackExample": "First Years/1-3 Track Title (1)",
               "artistFolderExample": "Artist Name, The"})
    );

    let mut wanted = config.body.clone();
    wanted["renameTracks"] = json!(true);
    wanted["colonReplacementFormat"] = json!(3);
    wanted["standardTrackFormat"] = json!("{Artist Name} - {track:00} - {Track Title}");
    let saved = send(&app, "PUT", "/api/v1/config/naming/1", Some(wanted.clone())).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v1/config/naming/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.body, wanted);
    let again = send(&app, "GET", "/api/v1/config/naming", None).await;
    assert_eq!(again.body, wanted);
    let examples = send(&app, "GET", "/api/v1/config/naming/examples", None).await;
    assert_eq!(
        examples.body["singleTrackExample"],
        "The Artist Name - 03 - Track Title (1)"
    );
    assert_eq!(
        examples.body["multiDiscTrackExample"],
        format!(
            "The Album Title ({year})/CD 01/The Artist Name - The Album Title - 03 - Track Title (1)"
        )
    );

    // Lidarr's rules: each property's chain, every one that fails.
    let refused = send(
        &app,
        "PUT",
        "/api/v1/config/naming/1",
        Some(json!({"renameTracks": true, "colonReplacementFormat": 4,
                    "standardTrackFormat": "{Track Title}",
                    "multiDiscTrackFormat": "",
                    "artistFolderFormat": "{Album Title}"})),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let codes: Vec<(&str, &str)> = refused
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| {
            (
                failure["propertyName"].as_str().unwrap(),
                failure["errorMessage"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        codes,
        [
            (
                "StandardTrackFormat",
                "Must contain Track Title and Track numbers OR Original Title"
            ),
            (
                "MultiDiscTrackFormat",
                "'Multi Disc Track Format' must not be empty."
            ),
            (
                "MultiDiscTrackFormat",
                "Must contain Track Title and Track numbers OR Original Title"
            ),
            ("ArtistFolderFormat", "Must contain Artist name"),
        ]
    );
    let colon = send(
        &app,
        "PUT",
        "/api/v1/config/naming/1",
        Some(json!({"colonReplacementFormat": 9})),
    )
    .await;
    assert_eq!(colon.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        send(&app, "GET", "/api/v1/config/naming", None).await.body,
        wanted,
        "nothing saved"
    );

    // A partial body changes only what it sends (D212).
    let partial = send(
        &app,
        "PUT",
        "/api/v1/config/naming/1",
        Some(json!({"RENAMETRACKS": false})),
    )
    .await;
    assert_eq!(partial.status, StatusCode::ACCEPTED, "{}", partial.body);
    let mut expected = wanted.clone();
    expected["renameTracks"] = json!(false);
    assert_eq!(partial.body, expected, "the rest kept");
    assert_eq!(
        send(&app, "GET", "/api/v1/config/naming", None).await.body,
        expected
    );
}
