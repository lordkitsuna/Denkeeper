//! Quality, metadata, delay and release profiles, quality definitions and custom formats.

use axum::http::StatusCode;
use denkeeper_test_support::http::send;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{SPEC, app, messages, names};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn status_says_lidarr_and_the_profiles_are_lidarrs(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool);
    let status = send(&app, "GET", "/api/v1/system/status", None).await;
    spec.check("get", "/api/v1/system/status", status.status, &status.body);
    assert_eq!(status.body["appName"], "Lidarr");
    assert_eq!(status.body["version"], "4.0.0.0");
    let movies = send(&app, "GET", "/api/v3/system/status", None).await;
    assert_eq!(
        movies.body["appName"], "Radarr",
        "the movies' API is untouched"
    );

    let definitions = send(&app, "GET", "/api/v1/qualitydefinition", None).await;
    spec.check(
        "get",
        "/api/v1/qualitydefinition",
        definitions.status,
        &definitions.body,
    );
    let list = definitions.body.as_array().unwrap();
    assert_eq!(list.len(), 39, "Lidarr's 38 and DSD (D191)");
    assert_eq!(list[0]["quality"]["name"], "Unknown");
    assert_eq!(list[38]["quality"], json!({"id": 38, "name": "DSD"}));
    let first = list[1]["id"].as_i64().unwrap();
    let one = send(
        &app,
        "GET",
        &format!("/api/v1/qualitydefinition/{first}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v1/qualitydefinition/{id}",
        one.status,
        &one.body,
    );
    assert_eq!(one.body["title"], list[1]["title"]);

    let profiles = send(&app, "GET", "/api/v1/qualityprofile", None).await;
    spec.check(
        "get",
        "/api/v1/qualityprofile",
        profiles.status,
        &profiles.body,
    );
    assert_eq!(names(&profiles.body), ["Any", "Lossless", "Standard"]);
    let id = profiles.body[2]["id"].as_i64().unwrap();
    let standard = send(&app, "GET", &format!("/api/v1/qualityprofile/{id}"), None).await;
    spec.check(
        "get",
        "/api/v1/qualityprofile/{id}",
        standard.status,
        &standard.body,
    );
    assert_eq!(standard.body["cutoff"], 1002);
    assert_eq!(
        send(&app, "GET", "/api/v1/qualityprofile/99", None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None).await;
    spec.check(
        "get",
        "/api/v1/metadataprofile",
        metadata.status,
        &metadata.body,
    );
    // Lidarr's two, then Denkeeper's for Library Import (D198).
    assert_eq!(names(&metadata.body), ["Standard", "None", "Everything"]);
    let id = metadata.body[0]["id"].as_i64().unwrap();
    let standard = send(&app, "GET", &format!("/api/v1/metadataprofile/{id}"), None).await;
    spec.check(
        "get",
        "/api/v1/metadataprofile/{id}",
        standard.status,
        &standard.body,
    );
    let allowed = |field: &str, kind: &str| -> Vec<String> {
        standard.body[field]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["allowed"] == true)
            .map(|item| item[kind]["name"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(allowed("primaryAlbumTypes", "albumType"), ["Album"]);
    assert_eq!(allowed("secondaryAlbumTypes", "albumType"), ["Studio"]);
    assert_eq!(
        allowed("releaseStatuses", "releaseStatus"),
        ["Unknown", "Official"],
        "Unknown as Official, in Lidarr's order by name descending (D191)"
    );
    assert_eq!(
        standard.body["primaryAlbumTypes"][0]["albumType"]["name"], "Single",
        "Lidarr's order: by name descending"
    );
}

/// Allows the item holding `quality` (a quality or its group, with the
/// group's members) and returns the id a cutoff names it by.
fn allow(profile: &mut Value, quality: &str) -> i64 {
    for item in profile["items"].as_array_mut().unwrap() {
        let holds = item["quality"]["name"] == quality
            || item["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|member| member["quality"]["name"] == quality);
        if holds {
            item["allowed"] = json!(true);
            for member in item["items"].as_array_mut().unwrap() {
                member["allowed"] = json!(true);
            }
            return item["quality"]["id"]
                .as_i64()
                .unwrap_or_else(|| item["id"].as_i64().unwrap());
        }
    }
    panic!("no {quality}");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn profiles_and_definitions_are_edited_as_lidarrs(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool);

    // Definitions: Lidarr checks no sizes; an empty title keeps the old.
    let definitions = send(&app, "GET", "/api/v1/qualitydefinition", None).await;
    let mut sent = definitions.body.clone();
    sent[0]["title"] = json!("Mystery");
    sent[1]["title"] = json!("");
    sent[1]["maxSize"] = json!(500.0);
    let updated = send(&app, "PUT", "/api/v1/qualitydefinition/update", Some(sent)).await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    // The spec has no body here; Lidarr's `UpdateMany` returns them all.
    assert_eq!(updated.body[0]["title"], "Mystery");
    assert_eq!(updated.body[1]["title"], definitions.body[1]["title"]);
    assert_eq!(updated.body[1]["maxSize"], 500.0);
    let id = definitions.body[2]["id"].clone();
    let mut one = definitions.body[2].clone();
    one["minSize"] = json!(10.0);
    let single = send(
        &app,
        "PUT",
        &format!("/api/v1/qualitydefinition/{id}"),
        Some(one),
    )
    .await;
    assert_eq!(single.status, StatusCode::ACCEPTED);
    spec.check(
        "put",
        "/api/v1/qualitydefinition/{id}",
        single.status,
        &single.body,
    );
    assert_eq!(single.body["minSize"], 10.0);
    let missing = send(
        &app,
        "PUT",
        "/api/v1/qualitydefinition/9999",
        Some(json!({"title": "x"})),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    // Quality profiles: Lidarr's validators, then a lossless profile.
    let schema = send(&app, "GET", "/api/v1/qualityprofile/schema", None).await;
    spec.check(
        "get",
        "/api/v1/qualityprofile/schema",
        schema.status,
        &schema.body,
    );
    let refused = send(
        &app,
        "POST",
        "/api/v1/qualityprofile",
        Some(schema.body.clone()),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        messages(&refused.body),
        [
            "'Name' must not be empty.",
            "Must contain at least one allowed quality",
            "Cutoff must be an allowed quality or group",
        ]
    );
    let mut profile = schema.body.clone();
    profile["name"] = json!("Lossless");
    profile["cutoff"] = json!(allow(&mut profile, "FLAC"));
    let created = send(
        &app,
        "POST",
        "/api/v1/qualityprofile",
        Some(profile.clone()),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v1/qualityprofile",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v1/qualityprofile/{id}").as_str())
    );
    profile["name"] = json!("Lossless Only");
    profile["upgradeAllowed"] = json!(true);
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v1/qualityprofile/{id}"),
        Some(profile),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check(
        "put",
        "/api/v1/qualityprofile/{id}",
        edited.status,
        &edited.body,
    );
    assert_eq!(edited.body["name"], "Lossless Only");
    assert_eq!(edited.body["upgradeAllowed"], true);
    // A Lidarr client lists its 38 qualities, not DSD: added, not
    // allowed, ranked highest as the defaults rank it (D192).
    let mut lidarrs = schema.body.clone();
    lidarrs["name"] = json!("From Lidarr");
    lidarrs["cutoff"] = json!(allow(&mut lidarrs, "FLAC"));
    lidarrs["items"]
        .as_array_mut()
        .unwrap()
        .retain(|item| item["quality"]["name"] != "DSD");
    let from_lidarr = send(&app, "POST", "/api/v1/qualityprofile", Some(lidarrs)).await;
    assert_eq!(
        from_lidarr.status,
        StatusCode::CREATED,
        "{}",
        from_lidarr.body
    );
    let items = from_lidarr.body["items"].as_array().unwrap();
    let last = items.last().unwrap();
    assert_eq!(
        (&last["quality"]["name"], &last["allowed"]),
        (&json!("DSD"), &json!(false))
    );

    // Metadata profiles.
    let schema = send(&app, "GET", "/api/v1/metadataprofile/schema", None).await;
    spec.check(
        "get",
        "/api/v1/metadataprofile/schema",
        schema.status,
        &schema.body,
    );
    assert_eq!(
        schema.body["primaryAlbumTypes"][0]["albumType"]["name"],
        "Other"
    );
    let mut metadata = schema.body.clone();
    metadata["name"] = json!("None");
    let refused = send(
        &app,
        "POST",
        "/api/v1/metadataprofile",
        Some(metadata.clone()),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        messages(&refused.body),
        [
            "'None' is a reserved profile name",
            "Must have at least one allowed primary type",
            "Must have at least one allowed secondary type",
            "Must have at least one allowed release status",
        ]
    );
    metadata["name"] = json!("Albums and EPs");
    for (list, kind, names) in [
        ("primaryAlbumTypes", "albumType", &["Album", "EP"][..]),
        ("secondaryAlbumTypes", "albumType", &["Studio"][..]),
        ("releaseStatuses", "releaseStatus", &["Official"][..]),
    ] {
        for item in metadata[list].as_array_mut().unwrap() {
            let wanted = names.contains(&item[kind]["name"].as_str().unwrap());
            item["allowed"] = json!(wanted);
        }
    }
    let created = send(
        &app,
        "POST",
        "/api/v1/metadataprofile",
        Some(metadata.clone()),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v1/metadataprofile",
        created.status,
        &created.body,
    );
    let metadata_id = created.body["id"].as_i64().unwrap();
    let twice = send(
        &app,
        "POST",
        "/api/v1/metadataprofile",
        Some(metadata.clone()),
    )
    .await;
    assert_eq!(messages(&twice.body), ["'Name' must be unique."]);
    metadata["name"] = json!("EPs too");
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v1/metadataprofile/{metadata_id}"),
        Some(metadata.clone()),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check(
        "put",
        "/api/v1/metadataprofile/{id}",
        edited.status,
        &edited.body,
    );
    assert_eq!(edited.body["name"], "EPs too");
    let all = send(&app, "GET", "/api/v1/metadataprofile", None).await;
    let none = all
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["name"] == "None")
        .unwrap()["id"]
        .clone();
    let altered = send(
        &app,
        "PUT",
        &format!("/api/v1/metadataprofile/{none}"),
        Some(metadata),
    )
    .await;
    assert_eq!(altered.status, StatusCode::BAD_REQUEST);
    let kept = send(
        &app,
        "DELETE",
        &format!("/api/v1/metadataprofile/{none}"),
        None,
    )
    .await;
    assert_eq!(kept.status, StatusCode::BAD_REQUEST);
    assert_eq!(kept.body["message"], "Metadata profile [None] is in use.");

    // Profiles a root folder uses stay until it goes.
    let folder = tempfile::tempdir().unwrap();
    let root = send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": folder.path().to_str().unwrap(),
                    "defaultMetadataProfileId": metadata_id, "defaultQualityProfileId": id}),
        ),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    let in_use = send(
        &app,
        "DELETE",
        &format!("/api/v1/qualityprofile/{id}"),
        None,
    )
    .await;
    assert_eq!(in_use.status, StatusCode::BAD_REQUEST);
    assert_eq!(in_use.body["message"], "Profile [Lossless Only] is in use.");
    let in_use = send(
        &app,
        "DELETE",
        &format!("/api/v1/metadataprofile/{metadata_id}"),
        None,
    )
    .await;
    assert_eq!(
        in_use.body["message"],
        "Metadata profile [EPs too] is in use."
    );
    let root = root.body["id"].clone();
    send(&app, "DELETE", &format!("/api/v1/rootfolder/{root}"), None).await;
    for path in [
        format!("/api/v1/qualityprofile/{id}"),
        format!("/api/v1/metadataprofile/{metadata_id}"),
    ] {
        assert_eq!(
            send(&app, "DELETE", &path, None).await.status,
            StatusCode::OK
        );
        assert_eq!(
            send(&app, "GET", &path, None).await.status,
            StatusCode::NOT_FOUND
        );
    }
}

fn scene_format(name: &str, flag: i64) -> Value {
    json!({
        "name": name, "includeCustomFormatWhenRenaming": false,
        "specifications": [{"name": "Scene", "implementation": "IndexerFlagSpecification",
                            "negate": false, "required": false,
                            "fields": [{"name": "value", "value": flag}]}],
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_custom_formats_are_lidarrs_and_scored_by_music_profiles(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool);
    let schema = send(&app, "GET", "/api/v1/customformat/schema", None).await;
    // The spec has no body here: Lidarr's `GetTemplates` returns `object`.
    let kinds: Vec<&str> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|kind| kind["implementationName"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        ["Release Title", "Indexer Flag", "Size", "Release Group"]
    );
    assert_eq!(names(&schema.body[0]["presets"]), ["Preferred Words"]);
    let flags = schema.body[1]["fields"][0]["selectOptions"]
        .as_array()
        .unwrap();
    assert_eq!(flags.len(), 7, "Lidarr's flags");

    let refused = send(
        &app,
        "POST",
        "/api/v1/customformat",
        Some(scene_format("Nuked", 128)),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        messages(&refused.body),
        ["Invalid indexer flag condition value: 128"]
    );
    let created = send(
        &app,
        "POST",
        "/api/v1/customformat",
        Some(scene_format("Scene", 16)),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v1/customformat",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v1/customformat/{id}").as_str())
    );
    let twice = send(
        &app,
        "POST",
        "/api/v1/customformat",
        Some(scene_format("Scene", 16)),
    )
    .await;
    assert_eq!(messages(&twice.body), ["Must be unique."]);
    let shows = send(&app, "GET", "/api/v5/customformat", None).await;
    assert_eq!(shows.body, json!([]), "the shows' formats are their own");
    let list = send(&app, "GET", "/api/v1/customformat", None).await;
    spec.check("get", "/api/v1/customformat", list.status, &list.body);
    assert_eq!(names(&list.body), ["Scene"]);

    let mut edited = scene_format("Scene Release", 16);
    edited["id"] = json!(id);
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v1/customformat/{id}"),
        Some(edited),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check(
        "put",
        "/api/v1/customformat/{id}",
        edited.status,
        &edited.body,
    );
    let got = send(&app, "GET", &format!("/api/v1/customformat/{id}"), None).await;
    spec.check("get", "/api/v1/customformat/{id}", got.status, &got.body);
    assert_eq!(got.body["name"], "Scene Release");
    let bulk = send(
        &app,
        "PUT",
        "/api/v1/customformat/bulk",
        Some(json!({"ids": [id], "includeCustomFormatWhenRenaming": true})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::ACCEPTED, "{}", bulk.body);
    assert_eq!(bulk.body[0]["includeCustomFormatWhenRenaming"], true);
    let schema = send(&app, "GET", "/api/v1/customformat/schema", None).await;
    assert_eq!(names(&schema.body[1]["presets"]), ["Scene Release: Scene"]);

    // A music profile scores every music format.
    let profiles = send(&app, "GET", "/api/v1/qualityprofile", None).await;
    let mut profile = profiles.body[0].clone();
    let profile_id = profile["id"].clone();
    assert_eq!(
        profile["formatItems"],
        json!([{"format": id, "name": "Scene Release", "score": 0}])
    );
    profile["formatItems"][0]["score"] = json!(25);
    let scored = send(
        &app,
        "PUT",
        &format!("/api/v1/qualityprofile/{profile_id}"),
        Some(profile.clone()),
    )
    .await;
    assert_eq!(scored.status, StatusCode::ACCEPTED, "{}", scored.body);
    assert_eq!(scored.body["formatItems"][0]["score"], 25);
    profile["formatItems"] = json!([]);
    let missing = send(
        &app,
        "PUT",
        &format!("/api/v1/qualityprofile/{profile_id}"),
        Some(profile),
    )
    .await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);

    let deleted = send(&app, "DELETE", &format!("/api/v1/customformat/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    let profile = send(
        &app,
        "GET",
        &format!("/api/v1/qualityprofile/{profile_id}"),
        None,
    )
    .await;
    assert_eq!(
        profile.body["formatItems"],
        json!([]),
        "its scores went with it"
    );
    let other = send(
        &app,
        "POST",
        "/api/v1/customformat",
        Some(scene_format("Free", 1)),
    )
    .await;
    let other = other.body["id"].clone();
    let gone = send(
        &app,
        "DELETE",
        "/api/v1/customformat/bulk",
        Some(json!({"ids": [other]})),
    )
    .await;
    assert_eq!(gone.status, StatusCode::OK);
    assert_eq!(gone.body, json!({}));
    let list = send(&app, "GET", "/api/v1/customformat", None).await;
    assert_eq!(list.body, json!([]));
}

fn delay(tags: Value, usenet_delay: i64) -> Value {
    json!({
        "enableUsenet": true, "enableTorrent": true, "preferredProtocol": "torrent",
        "usenetDelay": usenet_delay, "torrentDelay": 0, "bypassIfHighestQuality": false,
        "bypassIfAboveCustomFormatScore": false, "minimumCustomFormatScore": 0, "tags": tags,
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_delay_and_release_profiles_are_the_music_librarys(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool);
    let tag = |label: &'static str| {
        let app = app.clone();
        async move {
            send(&app, "POST", "/api/v1/tag", Some(json!({"label": label})))
                .await
                .body["id"]
                .clone()
        }
    };
    let (lossless, vinyl) = (tag("lossless").await, tag("vinyl").await);

    // Delay profiles: the music library's own default, then one per tag.
    let list = send(&app, "GET", "/api/v1/delayprofile", None).await;
    spec.check("get", "/api/v1/delayprofile", list.status, &list.body);
    assert_eq!(list.body.as_array().unwrap().len(), 1);
    let untagged = send(
        &app,
        "POST",
        "/api/v1/delayprofile",
        Some(delay(json!([]), 60)),
    )
    .await;
    assert_eq!(untagged.status, StatusCode::BAD_REQUEST);
    let created = send(
        &app,
        "POST",
        "/api/v1/delayprofile",
        Some(delay(json!([lossless]), 60)),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v1/delayprofile",
        created.status,
        &created.body,
    );
    let first = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v1/delayprofile/{first}").as_str())
    );
    let taken = send(
        &app,
        "POST",
        "/api/v1/delayprofile",
        Some(delay(json!([lossless]), 30)),
    )
    .await;
    assert_eq!(taken.status, StatusCode::BAD_REQUEST, "one profile a tag");
    let movies = send(
        &app,
        "POST",
        "/api/v3/delayprofile",
        Some(delay(json!([lossless]), 30)),
    )
    .await;
    assert_eq!(movies.status, StatusCode::CREATED, "the movies' are apart");
    let second = send(
        &app,
        "POST",
        "/api/v1/delayprofile",
        Some(delay(json!([vinyl]), 120)),
    )
    .await
    .body["id"]
        .as_i64()
        .unwrap();
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v1/delayprofile/{first}"),
        Some(delay(json!([lossless]), 90)),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check(
        "put",
        "/api/v1/delayprofile/{id}",
        edited.status,
        &edited.body,
    );
    assert_eq!(edited.body["usenetDelay"], 90);
    let got = send(&app, "GET", &format!("/api/v1/delayprofile/{first}"), None).await;
    spec.check("get", "/api/v1/delayprofile/{id}", got.status, &got.body);
    // Lidarr's query is `afterId`; none moves to the top.
    let moved = send(
        &app,
        "PUT",
        &format!("/api/v1/delayprofile/reorder/{second}"),
        None,
    )
    .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    let order = |body: &Value, id: i64| {
        body.as_array()
            .unwrap()
            .iter()
            .find(|profile| profile["id"] == id)
            .unwrap()["order"]
            .as_i64()
            .unwrap()
    };
    assert!(
        order(&moved.body, second) < order(&moved.body, first),
        "a reorder with no afterId moves the profile to the top: {}",
        moved.body
    );
    let moved = send(
        &app,
        "PUT",
        &format!("/api/v1/delayprofile/reorder/{second}?afterId={first}"),
        None,
    )
    .await;
    assert!(
        order(&moved.body, second) > order(&moved.body, first),
        "the profile moves to just after the one afterId names: {}",
        moved.body
    );
    let default = send(&app, "DELETE", "/api/v1/delayprofile/1", None).await;
    assert_eq!(default.status, StatusCode::METHOD_NOT_ALLOWED);

    // Release profiles: Lidarr's, without a name.
    let empty = send(
        &app,
        "POST",
        "/api/v1/releaseprofile",
        Some(json!({"enabled": true, "required": [], "ignored": [], "indexerId": 0, "tags": []})),
    )
    .await;
    assert_eq!(
        messages(&empty.body),
        ["Either 'Must contain' or 'Must not contain' is required"]
    );
    let unknown = send(
        &app,
        "POST",
        "/api/v1/releaseprofile",
        Some(
            json!({"enabled": true, "required": ["flac"], "ignored": [], "indexerId": 99,
                    "tags": []}),
        ),
    )
    .await;
    assert_eq!(messages(&unknown.body), ["Indexer does not exist"]);
    let release = send(
        &app,
        "POST",
        "/api/v1/releaseprofile",
        Some(
            json!({"enabled": true, "required": ["flac"], "ignored": ["mp3"], "indexerId": 0,
                    "tags": [vinyl]}),
        ),
    )
    .await;
    assert_eq!(release.status, StatusCode::CREATED, "{}", release.body);
    spec.check(
        "post",
        "/api/v1/releaseprofile",
        release.status,
        &release.body,
    );
    let release_id = release.body["id"].as_i64().unwrap();
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v1/releaseprofile/{release_id}"),
        Some(
            json!({"id": release_id, "enabled": false, "required": ["flac", "24bit"],
                    "ignored": [], "indexerId": 0, "tags": [vinyl]}),
        ),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check(
        "put",
        "/api/v1/releaseprofile/{id}",
        edited.status,
        &edited.body,
    );
    let list = send(&app, "GET", "/api/v1/releaseprofile", None).await;
    spec.check("get", "/api/v1/releaseprofile", list.status, &list.body);
    assert_eq!(list.body[0]["required"], json!(["flac", "24bit"]));
    let one = send(
        &app,
        "GET",
        &format!("/api/v1/releaseprofile/{release_id}"),
        None,
    )
    .await;
    spec.check("get", "/api/v1/releaseprofile/{id}", one.status, &one.body);
    assert_eq!(
        send(&app, "GET", "/api/v3/releaseprofile", None).await.body,
        json!([])
    );

    // Tags count them, and stay while they're used.
    let details = send(&app, "GET", &format!("/api/v1/tag/detail/{vinyl}"), None).await;
    assert_eq!(details.body["delayProfileIds"], json!([second]));
    assert_eq!(details.body["restrictionIds"], json!([release_id]));
    let kept = send(&app, "DELETE", &format!("/api/v1/tag/{vinyl}"), None).await;
    assert_eq!(kept.status, StatusCode::CONFLICT);
    for path in [
        format!("/api/v1/releaseprofile/{release_id}"),
        format!("/api/v1/delayprofile/{second}"),
    ] {
        assert_eq!(
            send(&app, "DELETE", &path, None).await.status,
            StatusCode::OK
        );
    }
    let gone = send(&app, "DELETE", &format!("/api/v1/tag/{vinyl}"), None).await;
    assert_eq!(gone.status, StatusCode::OK);
}
