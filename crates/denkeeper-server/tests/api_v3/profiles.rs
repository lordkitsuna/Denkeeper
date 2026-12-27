//! Movie quality profiles, definitions, custom formats, delay and release
//! profiles, and auto tagging.

use axum::http::StatusCode;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_test_support::fixtures::{MOVIE, tmdb_client};
use denkeeper_test_support::http::send;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{SPEC, app, movie_details};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_profiles_and_definitions_are_edited(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool.clone(), None);

    let limits = send(&app, "GET", "/api/v3/qualitydefinition/limits", None).await;
    spec.check(
        "get",
        "/api/v3/qualitydefinition/limits",
        limits.status,
        &limits.body,
    );
    assert_eq!(limits.body, json!({"min": 0, "max": 2000}));
    let definitions = send(&app, "GET", "/api/v3/qualitydefinition", None)
        .await
        .body;
    let mut cam = definitions[2].clone();
    let cam_id = cam["id"].as_i64().unwrap();
    cam["title"] = json!("Camcorder");
    cam["maxSize"] = json!(50.0);
    cam["preferredSize"] = json!(40.0);
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v3/qualitydefinition/{cam_id}"),
        Some(cam.clone()),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v3/qualitydefinition/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.body["title"], "Camcorder");
    assert_eq!(saved.body["quality"]["name"], "CAM", "the quality stays");
    cam["minSize"] = json!(60.0);
    let refused = send(
        &app,
        "PUT",
        &format!("/api/v3/qualitydefinition/{cam_id}"),
        Some(cam),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(refused.body[0]["propertyName"], "MinSize");
    let mut all = definitions.as_array().unwrap().clone();
    all[0]["title"] = json!("Mystery");
    let bulk = send(
        &app,
        "PUT",
        "/api/v3/qualitydefinition/update",
        Some(json!(all)),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    spec.check(
        "put",
        "/api/v3/qualitydefinition/update",
        bulk.status,
        &bulk.body,
    );
    assert_eq!(bulk.body[0]["title"], "Mystery");

    // A new profile from the schema.
    let schema = send(&app, "GET", "/api/v3/qualityprofile/schema", None).await;
    spec.check(
        "get",
        "/api/v3/qualityprofile/schema",
        schema.status,
        &schema.body,
    );
    let mut profile = schema.body.clone();
    profile["name"] = json!("Remux only");
    let refused = send(
        &app,
        "POST",
        "/api/v3/qualityprofile",
        Some(profile.clone()),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let messages: Vec<&str> = refused
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorMessage"].as_str().unwrap())
        .collect();
    assert_eq!(
        messages,
        [
            "Must contain at least one allowed quality",
            "Cutoff must be an allowed quality or group"
        ]
    );
    for item in profile["items"].as_array_mut().unwrap() {
        if item["quality"]["id"] == 30 {
            item["allowed"] = json!(true);
        }
    }
    profile["cutoff"] = json!(30);
    let created = send(&app, "POST", "/api/v3/qualityprofile", Some(profile)).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v3/qualityprofile",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v3/qualityprofile/{id}").as_str())
    );

    let mut edit = created.body.clone();
    edit["upgradeAllowed"] = json!(true);
    edit["name"] = json!("Remux");
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v3/qualityprofile/{id}"),
        Some(edit),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check(
        "put",
        "/api/v3/qualityprofile/{id}",
        edited.status,
        &edited.body,
    );
    assert_eq!(
        (
            edited.body["name"].clone(),
            edited.body["upgradeAllowed"].clone()
        ),
        (json!("Remux"), json!(true))
    );

    // In use: refused; then removed.
    sqlx::query(
        "INSERT INTO movies (tmdb_id, title, sort_title, clean_title, title_slug, path, quality_profile_id) \
         VALUES (1, 'A', 'a', 'a', 'a-1', '/m/A', $1)",
    )
    .bind(i32::try_from(id).unwrap())
    .execute(&pool)
    .await
    .unwrap();
    let in_use = send(
        &app,
        "DELETE",
        &format!("/api/v3/qualityprofile/{id}"),
        None,
    )
    .await;
    assert_eq!(in_use.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        in_use.body["message"],
        format!("QualityProfile [{id}] is in use.")
    );
    sqlx::query("DELETE FROM movies")
        .execute(&pool)
        .await
        .unwrap();
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/qualityprofile/{id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(
        send(&app, "GET", &format!("/api/v3/qualityprofile/{id}"), None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_custom_formats_are_their_own_and_score_in_movie_profiles(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool, None);

    let schema = send(&app, "GET", "/api/v3/customformat/schema", None).await;
    spec.check(
        "get",
        "/api/v3/customformat/schema",
        schema.status,
        &schema.body,
    );
    let implementations: Vec<&str> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|template| template["implementation"].as_str().unwrap())
        .collect();
    assert_eq!(implementations.len(), 11);
    assert_eq!(
        implementations.last(),
        Some(&"IndexerSpecification"),
        "D191"
    );
    assert!(
        implementations.contains(&"EditionSpecification"),
        "Radarr's custom format schema has the edition condition: {:?}",
        implementations
    );
    assert!(
        implementations.contains(&"YearSpecification"),
        "Radarr's custom format schema has the year condition: {:?}",
        implementations
    );
    assert!(
        !implementations.contains(&"ReleaseTypeSpecification"),
        "Radarr's custom format schema leaves out Sonarr's release type condition: {:?}",
        implementations
    );

    let extended = json!({
        "name": "Extended",
        "includeCustomFormatWhenRenaming": false,
        "specifications": [
            {"name": "Extended cut", "implementation": "EditionSpecification", "negate": false, "required": true,
             "fields": [{"name": "value", "value": "(?i)extended"}]},
            {"name": "Modern", "implementation": "YearSpecification", "negate": false, "required": false,
             "fields": [{"name": "min", "value": 2000}, {"name": "max", "value": 2030}]}
        ]
    });
    let created = send(&app, "POST", "/api/v3/customformat", Some(extended.clone())).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v3/customformat",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.body["specifications"][1]["fields"][0]["value"],
        2000
    );

    // A series format of the same name lives beside it, in its own list.
    let series = json!({
        "name": "Extended", "includeCustomFormatWhenRenaming": false,
        "specifications": [{"name": "Group", "implementation": "ReleaseGroupSpecification", "negate": false,
            "required": false, "fields": [{"name": "value", "value": "GRP"}]}]
    });
    let series_format = send(&app, "POST", "/api/v5/customformat", Some(series)).await;
    assert_eq!(
        series_format.status,
        StatusCode::CREATED,
        "{}",
        series_format.body
    );
    let series_id = series_format.body["id"].as_i64().unwrap();
    let movie_list = send(&app, "GET", "/api/v3/customformat", None).await;
    spec.check(
        "get",
        "/api/v3/customformat",
        movie_list.status,
        &movie_list.body,
    );
    assert_eq!(movie_list.body.as_array().unwrap().len(), 1);
    assert_eq!(movie_list.body[0]["id"], id);
    let show_list = send(&app, "GET", "/api/v5/customformat", None).await.body;
    assert_eq!(show_list.as_array().unwrap().len(), 1);
    assert_eq!(show_list[0]["id"], series_id);
    let other = send(
        &app,
        "GET",
        &format!("/api/v3/customformat/{series_id}"),
        None,
    )
    .await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);

    // A second movie format of the same name, or a series-only condition, is refused.
    let duplicate = send(&app, "POST", "/api/v3/customformat", Some(extended)).await;
    assert_eq!(
        duplicate.status,
        StatusCode::BAD_REQUEST,
        "{}",
        duplicate.body
    );
    let series_only = json!({
        "name": "Season packs", "includeCustomFormatWhenRenaming": false,
        "specifications": [{"name": "Pack", "implementation": "ReleaseTypeSpecification", "negate": false,
            "required": false, "fields": [{"name": "value", "value": 3}]}]
    });
    let refused = send(&app, "POST", "/api/v3/customformat", Some(series_only)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    let bad_year = json!({
        "name": "Backwards", "includeCustomFormatWhenRenaming": false,
        "specifications": [{"name": "Years", "implementation": "YearSpecification", "negate": false,
            "required": false, "fields": [{"name": "min", "value": 2020}, {"name": "max", "value": 1990}]}]
    });
    let refused = send(&app, "POST", "/api/v3/customformat", Some(bad_year)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);

    // Movie profiles score the movie formats, and only those.
    let profile = send(&app, "GET", "/api/v3/qualityprofile/1", None)
        .await
        .body;
    assert_eq!(
        profile["formatItems"],
        json!([{"format": id, "name": "Extended", "score": 0}])
    );
    let mut scored = profile.clone();
    scored["formatItems"][0]["score"] = json!(25);
    let saved = send(
        &app,
        "PUT",
        "/api/v3/qualityprofile/1",
        Some(scored.clone()),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v3/qualityprofile/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.body["formatItems"][0]["score"], 25);
    let mut missing = scored.clone();
    missing["formatItems"] = json!([]);
    let refused = send(&app, "PUT", "/api/v3/qualityprofile/1", Some(missing)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(refused.body[0]["propertyName"], "FormatItems");
    let mut unreachable = scored;
    unreachable["minFormatScore"] = json!(100);
    let refused = send(&app, "PUT", "/api/v3/qualityprofile/1", Some(unreachable)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        refused.body[0]["errorMessage"],
        "Minimum Custom Format Score can never be satisfied"
    );

    // Bulk rename flag, then delete: Radarr answers 200.
    let bulk = send(
        &app,
        "PUT",
        "/api/v3/customformat/bulk",
        Some(json!({"ids": [id], "includeCustomFormatWhenRenaming": true})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    spec.check("put", "/api/v3/customformat/bulk", bulk.status, &bulk.body);
    assert_eq!(bulk.body[0]["includeCustomFormatWhenRenaming"], true);
    let deleted = send(&app, "DELETE", &format!("/api/v3/customformat/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    let profile = send(&app, "GET", "/api/v3/qualityprofile/1", None)
        .await
        .body;
    assert_eq!(profile["formatItems"], json!([]));
    assert_eq!(
        send(&app, "GET", "/api/v5/customformat", None)
            .await
            .body
            .as_array()
            .unwrap()
            .len(),
        1,
        "the series format stays"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_language_conditions_take_radarrs_languages(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool, None);

    // The schema offers Radarr's list: Any first, Radarr's 45 is Telugu.
    let schema = send(&app, "GET", "/api/v3/customformat/schema", None).await;
    assert_eq!(schema.status, StatusCode::OK, "{}", schema.body);
    let language = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|template| template["implementation"] == "LanguageSpecification")
        .expect("a language template");
    let options = language["fields"][0]["selectOptions"].as_array().unwrap();
    assert_eq!(options.len(), 61, "Radarr's 61 languages");
    assert_eq!(options[0]["value"], -1);
    assert_eq!(options[0]["name"], "Any");
    let named = |value: i64| {
        options
            .iter()
            .find(|option| option["value"] == value)
            .map(|option| option["name"].clone())
    };
    assert_eq!(named(45), Some(json!("Telugu")));
    assert_eq!(named(56), Some(json!("Mongolian")));

    // Mongolian (56) is Radarr's only: the movies take it, the shows don't.
    let format = |value: i64| {
        json!({
            "name": "Mongolian", "includeCustomFormatWhenRenaming": false,
            "specifications": [{"name": "Language", "implementation": "LanguageSpecification",
                "negate": false, "required": false,
                "fields": [{"name": "value", "value": value}, {"name": "exceptLanguage", "value": false}]}]
        })
    };
    let created = send(&app, "POST", "/api/v3/customformat", Some(format(56))).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v3/customformat",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    let read = send(&app, "GET", &format!("/api/v3/customformat/{id}"), None).await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);
    assert_eq!(read.body["specifications"][0]["fields"][0]["value"], 56);
    let series = send(&app, "POST", "/api/v5/customformat", Some(format(56))).await;
    assert_eq!(series.status, StatusCode::BAD_REQUEST, "{}", series.body);
    assert_eq!(
        series.body[0]["errorMessage"],
        "Invalid Language condition value: 56"
    );
    let nobodys = send(&app, "POST", "/api/v3/customformat", Some(format(59))).await;
    assert_eq!(nobodys.status, StatusCode::BAD_REQUEST, "{}", nobodys.body);
    // Sonarr's ids are all Radarr's too: the shows still take theirs.
    let series = send(&app, "POST", "/api/v5/customformat", Some(format(53))).await;
    assert_eq!(series.status, StatusCode::CREATED, "{}", series.body);

    // A Mongolian release matches it, by Radarr's id.
    let parsed = send(
        &app,
        "GET",
        "/api/v3/parse?title=Movie.Title.2025.Mongolian.WEB-DL.h264",
        None,
    )
    .await;
    assert_eq!(parsed.status, StatusCode::OK, "{}", parsed.body);
    assert_eq!(
        parsed.body["languages"],
        json!([{"id": 56, "name": "Mongolian"}])
    );
    assert_eq!(
        parsed.body["customFormats"],
        json!([{"id": id, "name": "Mongolian"}])
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_delay_and_release_profiles_are_their_own(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool, None);
    let tag = send(&app, "POST", "/api/v3/tag", Some(json!({"label": "kids"}))).await;
    let tag_id = tag.body["id"].as_i64().unwrap();

    // Each library has its own default, id 1.
    let defaults = send(&app, "GET", "/api/v3/delayprofile", None).await;
    spec.check(
        "get",
        "/api/v3/delayprofile",
        defaults.status,
        &defaults.body,
    );
    assert_eq!(defaults.body.as_array().unwrap().len(), 1);
    assert_eq!(defaults.body[0]["id"], 1);
    assert_eq!(defaults.body[0]["order"], i32::MAX);
    let refused = send(&app, "DELETE", "/api/v3/delayprofile/1", None).await;
    assert_eq!(refused.status, StatusCode::METHOD_NOT_ALLOWED);

    // A tag may pick one delay profile in each library.
    let delay = json!({"enableUsenet": true, "enableTorrent": false, "preferredProtocol": "usenet",
        "usenetDelay": 60, "torrentDelay": 0, "tags": [tag_id]});
    let shows = send(&app, "POST", "/api/v5/delayprofile", Some(delay.clone())).await;
    assert_eq!(shows.status, StatusCode::CREATED, "{}", shows.body);
    let first = send(&app, "POST", "/api/v3/delayprofile", Some(delay.clone())).await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.body);
    spec.check("post", "/api/v3/delayprofile", first.status, &first.body);
    let first_id = first.body["id"].as_i64().unwrap();
    assert_eq!(first.body["order"], 1);
    let taken = send(&app, "POST", "/api/v3/delayprofile", Some(delay)).await;
    assert_eq!(taken.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        taken.body[0]["errorMessage"],
        "One or more tags is used in another profile"
    );
    let other = send(&app, "POST", "/api/v3/tag", Some(json!({"label": "4k"}))).await;
    let second = send(
        &app,
        "POST",
        "/api/v3/delayprofile",
        Some(
            json!({"enableUsenet": false, "enableTorrent": true, "preferredProtocol": "torrent",
            "usenetDelay": 0, "torrentDelay": 30, "tags": [other.body["id"]]}),
        ),
    )
    .await;
    let second_id = second.body["id"].as_i64().unwrap();
    let reordered = send(
        &app,
        "PUT",
        &format!("/api/v3/delayprofile/reorder/{second_id}"),
        None,
    )
    .await;
    assert_eq!(reordered.status, StatusCode::OK);
    spec.check(
        "put",
        "/api/v3/delayprofile/reorder/{id}",
        reordered.status,
        &reordered.body,
    );
    let order_of = |body: &Value, id: i64| {
        body.as_array()
            .unwrap()
            .iter()
            .find(|profile| profile["id"] == id)
            .unwrap()["order"]
            .clone()
    };
    assert_eq!(order_of(&reordered.body, second_id), 1);
    assert_eq!(order_of(&reordered.body, first_id), 2);
    let mut edited = first.body.clone();
    edited["usenetDelay"] = json!(120);
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v3/delayprofile/{first_id}"),
        Some(edited),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v3/delayprofile/{id}",
        saved.status,
        &saved.body,
    );
    let shows_list = send(&app, "GET", "/api/v5/delayprofile", None).await.body;
    assert_eq!(
        shows_list.as_array().unwrap().len(),
        2,
        "the shows' stay apart"
    );

    // Release profiles: Radarr's shape, terms as a list or one string.
    let created = send(
        &app,
        "POST",
        "/api/v3/releaseprofile",
        Some(
            json!({"enabled": true, "required": "x265, HEVC", "ignored": [],
            "indexerId": 0, "tags": [tag_id]}),
        ),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v3/releaseprofile",
        created.status,
        &created.body,
    );
    assert_eq!(created.body["required"], json!(["x265", "HEVC"]));
    assert!(
        created.body.get("name").is_none(),
        "a null name is left out"
    );
    let release_id = created.body["id"].as_i64().unwrap();
    let empty = send(
        &app,
        "POST",
        "/api/v3/releaseprofile",
        Some(json!({"enabled": true, "required": [], "ignored": []})),
    )
    .await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        empty.body[0]["errorMessage"],
        "'Must contain' or 'Must not contain' is required"
    );
    let no_indexer = send(
        &app,
        "POST",
        "/api/v3/releaseprofile",
        Some(json!({"enabled": true, "ignored": ["cam"], "indexerId": 99})),
    )
    .await;
    assert_eq!(no_indexer.status, StatusCode::BAD_REQUEST);
    assert_eq!(no_indexer.body[0]["propertyName"], "IndexerId");
    let bad = send(
        &app,
        "POST",
        "/api/v3/releaseprofile",
        Some(json!({"enabled": true, "ignored": 5})),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    let list = send(&app, "GET", "/api/v3/releaseprofile", None).await;
    spec.check("get", "/api/v3/releaseprofile", list.status, &list.body);
    assert_eq!(list.body.as_array().unwrap().len(), 1);
    assert_eq!(
        send(&app, "GET", "/api/v5/releaseprofile", None).await.body,
        json!([])
    );

    // The tag's details name the movies' profiles; it can't go while used.
    let details = send(&app, "GET", &format!("/api/v3/tag/detail/{tag_id}"), None).await;
    assert_eq!(details.body["delayProfileIds"], json!([first_id]));
    assert_eq!(details.body["releaseProfileIds"], json!([release_id]));
    let in_use = send(&app, "DELETE", &format!("/api/v3/tag/{tag_id}"), None).await;
    assert_eq!(in_use.status, StatusCode::CONFLICT, "{}", in_use.body);

    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/releaseprofile/{release_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/delayprofile/{second_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    let left = send(&app, "GET", "/api/v3/delayprofile", None).await.body;
    assert_eq!(order_of(&left, first_id), 1);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_auto_tagging_has_radarrs_rules(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let fake = FakeTmdb::start().await;
    fake.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app(pool.clone(), Some(tmdb_client(&fake)));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    let long = send(&app, "POST", "/api/v3/tag", Some(json!({"label": "long"}))).await;
    let long_id = long.body["id"].as_i64().unwrap();
    let crime = send(&app, "POST", "/api/v3/tag", Some(json!({"label": "crime"}))).await;
    let crime_id = crime.body["id"].as_i64().unwrap();

    // Radarr's conditions in its schema.
    let schema = send(&app, "GET", "/api/v3/autotagging/schema", None).await;
    spec.check(
        "get",
        "/api/v3/autotagging/schema",
        schema.status,
        &schema.body,
    );
    let names: Vec<&str> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["implementation"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"KeywordSpecification"),
        "Radarr's auto tagging schema has the keyword condition: {:?}",
        names
    );
    assert!(
        names.contains(&"RuntimeSpecification"),
        "Radarr's auto tagging schema has the runtime condition: {:?}",
        names
    );
    assert!(
        !names.contains(&"NetworkSpecification"),
        "Radarr's auto tagging schema leaves out Sonarr's network condition: {:?}",
        names
    );
    let runtime = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["implementation"] == "RuntimeSpecification")
        .unwrap();
    assert_eq!(runtime["fields"][0]["unit"], "minutes");

    // A shows' rule of the same name doesn't show here or clash.
    let rule = |name: &str, implementation: &str, fields: Value, tag: i64| {
        json!({"name": name, "removeTagsAutomatically": true, "tags": [tag],
               "specifications": [{"name": "c", "implementation": implementation,
                                   "negate": false, "required": false,
                                   "fields": fields}]})
    };
    let shows = send(
        &app,
        "POST",
        "/api/v5/autotagging",
        Some(rule(
            "Long",
            "GenreSpecification",
            json!([{"name": "value", "value": ["Drama"]}]),
            long_id,
        )),
    )
    .await;
    assert_eq!(shows.status, StatusCode::CREATED, "{}", shows.body);
    let refused = send(
        &app,
        "POST",
        "/api/v3/autotagging",
        Some(rule(
            "Long",
            "NetworkSpecification",
            json!([{"name": "value", "value": ["HBO"]}]),
            long_id,
        )),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    let created = send(
        &app,
        "POST",
        "/api/v3/autotagging",
        Some(rule(
            "Long",
            "RuntimeSpecification",
            json!([{"name": "min", "value": 100}, {"name": "max", "value": 200}]),
            long_id,
        )),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check("post", "/api/v3/autotagging", created.status, &created.body);
    let rule_id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v3/autotagging/{rule_id}").as_str())
    );
    let crime_rule = send(
        &app,
        "POST",
        "/api/v3/autotagging",
        Some(rule(
            "Crime",
            "GenreSpecification",
            json!([{"name": "value", "value": ["crime"]}]),
            crime_id,
        )),
    )
    .await;
    assert_eq!(
        crime_rule.status,
        StatusCode::CREATED,
        "{}",
        crime_rule.body
    );
    let listed = send(&app, "GET", "/api/v3/autotagging", None).await;
    spec.check("get", "/api/v3/autotagging", listed.status, &listed.body);
    assert_eq!(
        listed.body.as_array().unwrap().len(),
        2,
        "the movies' rules only"
    );
    let shows_listed = send(&app, "GET", "/api/v5/autotagging", None).await;
    assert_eq!(shows_listed.body.as_array().unwrap().len(), 1);
    let other_library = send(&app, "GET", &format!("/api/v5/autotagging/{rule_id}"), None).await;
    assert_eq!(other_library.status, StatusCode::NOT_FOUND);

    // An added movie gets the rules' tags (runtime 118, Crime).
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": movies_path,
                    "addOptions": {"searchForMovie": false}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    assert_eq!(added.body["tags"], json!([long_id, crime_id]));
    let movie_id = added.body["id"].as_i64().unwrap();

    // A rule no longer matching takes its tag off at the next edit.
    let changed = send(
        &app,
        "PUT",
        &format!("/api/v3/autotagging/{rule_id}"),
        Some(rule(
            "Long",
            "RuntimeSpecification",
            json!([{"name": "min", "value": 150}, {"name": "max", "value": 200}]),
            long_id,
        )),
    )
    .await;
    assert_eq!(changed.status, StatusCode::ACCEPTED, "{}", changed.body);
    spec.check(
        "put",
        "/api/v3/autotagging/{id}",
        changed.status,
        &changed.body,
    );
    let mut movie = added.body.clone();
    movie["monitored"] = json!(false);
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v3/movie/{movie_id}"),
        Some(movie),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    assert_eq!(edited.body["tags"], json!([crime_id]));

    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/autotagging/{rule_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    let gone = send(&app, "GET", &format!("/api/v3/autotagging/{rule_id}"), None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}
