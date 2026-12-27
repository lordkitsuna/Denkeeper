//! Qualities, quality profiles, custom formats, languages and parsing.

use axum::http::StatusCode;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{
    app, automatic_setup, episode_id, first_validation_failure, group_format, library_with_show,
    magnet_item, send, torznab_feed,
};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn parse_matches_releases_to_the_library(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let spec = &spec;
    let parse = |query: String| {
        let app = app.clone();
        async move {
            let reply = send(&app, "GET", &format!("/api/v5/parse?{query}"), None).await;
            assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
            spec.check("get", "/api/v5/parse", reply.status, &reply.body);
            reply.body
        }
    };
    let episode_ids = |body: &Value| -> Vec<i64> {
        body["episodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["id"].as_i64().unwrap())
            .collect()
    };
    let numbers = |body: &Value| -> Vec<(i64, i64)> {
        body["episodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                (
                    e["seasonNumber"].as_i64().unwrap(),
                    e["episodeNumber"].as_i64().unwrap(),
                )
            })
            .collect()
    };

    // S01E03 is the same episode in the aired and DVD orders.
    let agreed = parse("title=Possible.Agents.S01E03.720p.HDTV.x264-GRP".to_owned()).await;
    assert_eq!(agreed["series"]["id"], show.series);
    assert_eq!(numbers(&agreed), vec![(1, 3)]);
    let info = &agreed["parsedEpisodeInfo"];
    assert_eq!(info["seriesTitle"], "Possible Agents");
    assert_eq!(info["releaseGroup"], "GRP");
    assert_eq!(info["quality"]["quality"]["name"], "HDTV-720p");
    assert_eq!(info["releaseType"], "singleEpisode");
    assert_eq!(agreed["customFormats"], json!([]));
    assert_eq!(agreed["customFormatScore"], 0);

    // S01E01 differs (aired: 1101, DVD: 1102); the display (aired) order wins.
    let differing = parse("title=Possible.Agents.S01E01.720p.HDTV.x264-GRP".to_owned()).await;
    assert_eq!(episode_ids(&differing), vec![i64::from(show.first)]);

    // Absolute 4 is S02E01 in both the aired order and the absolute group.
    let absolute =
        parse("title=%5BGrp%5D%20Possible%20Agents%20-%2004%20%5B1080p%5D".to_owned()).await;
    assert_eq!(numbers(&absolute), vec![(2, 1)]);
    assert_eq!(
        absolute["parsedEpisodeInfo"]["absoluteEpisodeNumbers"],
        json!([4])
    );

    // A season pack: the whole season, in order.
    let pack = parse("title=Possible.Agents.S01.1080p.BluRay.x264-GRP".to_owned()).await;
    assert_eq!(numbers(&pack), vec![(1, 1), (1, 2), (1, 3)]);
    assert_eq!(pack["parsedEpisodeInfo"]["releaseType"], "seasonPack");

    // A path wins over the title.
    let by_path = parse(
        "title=x&path=%2Ftv%2FPossible%20Agents%2FSeason%202%2FPossible.Agents.S02E02.mkv"
            .to_owned(),
    )
    .await;
    assert_eq!(numbers(&by_path), vec![(2, 2)]);

    // An unknown series: what was parsed, no series, no episodes.
    let unknown = parse("title=Unknown.Show.S01E01.720p.HDTV-GRP".to_owned()).await;
    assert!(unknown.get("series").is_none(), "{unknown}");
    assert_eq!(unknown["episodes"], json!([]));
    assert_eq!(unknown["parsedEpisodeInfo"]["seriesTitle"], "Unknown Show");

    // Nothing parsable, or no title: the title alone, as upstream.
    // (`!!!` would parse as a season title: upstream's ParseSeasonTitle
    // takes anything without brackets.)
    let nothing = parse("title=%5Bnothing%5D".to_owned()).await;
    assert_eq!(
        nothing,
        json!({"id": 0, "title": "[nothing]", "customFormatScore": 0})
    );
    let empty = parse(String::new()).await;
    assert_eq!(empty, json!({"id": 0, "customFormatScore": 0}));

    // Custom formats are matched and scored by the series' profile; a
    // release of no series lists its formats with a score of 0.
    let created = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(group_format("Good groups", "^GRP$")),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let good = created.body["id"].as_i64().unwrap();
    let mut profile = send(&app, "GET", "/api/v5/qualityprofile/1", None)
        .await
        .body;
    profile["formatItems"][0]["score"] = json!(25);
    let saved = send(&app, "PUT", "/api/v5/qualityprofile/1", Some(profile)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let scored = parse("title=Possible.Agents.S01E03.720p.HDTV.x264-GRP".to_owned()).await;
    assert_eq!(
        scored["customFormats"],
        json!([{"id": good, "name": "Good groups"}])
    );
    assert_eq!(scored["customFormatScore"], 25);
    let other = parse("title=Possible.Agents.S01E03.720p.HDTV.x264-OTHER".to_owned()).await;
    assert_eq!(other["customFormats"], json!([]));
    assert_eq!(other["customFormatScore"], 0);
    let no_series = parse("title=Unknown.Show.S01E01.720p.HDTV-GRP".to_owned()).await;
    assert_eq!(
        no_series["customFormats"],
        json!([{"id": good, "name": "Good groups"}])
    );
    assert_eq!(no_series["customFormatScore"], 0);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn quality_definitions_list_and_retitle(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool);
    let listed = send(&app, "GET", "/api/v5/qualitydefinition", None).await;
    assert_eq!(listed.status, StatusCode::OK);
    spec.check(
        "get",
        "/api/v5/qualitydefinition",
        listed.status,
        &listed.body,
    );
    let all = listed.body.as_array().unwrap();
    assert_eq!(all.len(), 22, "every quality");
    assert_eq!(all[2]["quality"]["name"], "WEBRip-480p", "weight order");
    assert_eq!(all[2]["weight"], 3);
    assert_eq!(all[2]["quality"]["source"], "webRip");

    let mut one = all[1].clone();
    one["title"] = json!("Standard TV");
    one["weight"] = json!(99);
    let id = one["id"].as_i64().unwrap();
    let path = format!("/api/v5/qualitydefinition/{id}");
    let updated = send(&app, "PUT", &path, Some(one.clone())).await;
    assert_eq!(updated.status, StatusCode::ACCEPTED);
    spec.check(
        "put",
        "/api/v5/qualitydefinition/{id}",
        updated.status,
        &updated.body,
    );
    assert_eq!(updated.body["title"], "Standard TV");
    assert_eq!(updated.body["weight"], 2, "weights are upstream's");

    one["title"] = json!(" ");
    let blank = send(&app, "PUT", &path, Some(one)).await;
    assert_eq!(blank.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        first_validation_failure(spec, &blank.body)["propertyName"],
        "Title"
    );

    let many = json!([{"id": 1, "title": "Mystery"}, {"id": 999, "title": "Nope"}]);
    let refused = send(&app, "PUT", "/api/v5/qualitydefinition", Some(many)).await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND, "unknown id");
    let many = json!([{"id": 1, "title": "Mystery"}]);
    let renamed = send(&app, "PUT", "/api/v5/qualitydefinition", Some(many)).await;
    assert_eq!(renamed.status, StatusCode::OK);
    spec.check(
        "put",
        "/api/v5/qualitydefinition",
        renamed.status,
        &renamed.body,
    );
    assert_eq!(renamed.body[0]["title"], "Mystery");
    assert_eq!(renamed.body[1]["title"], "Standard TV", "kept from before");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn quality_profiles_are_validated_and_kept_while_used(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool.clone());
    let listed = send(&app, "GET", "/api/v5/qualityprofile", None).await;
    assert_eq!(listed.status, StatusCode::OK);
    spec.check("get", "/api/v5/qualityprofile", listed.status, &listed.body);
    let names: Vec<&str> = listed
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|profile| profile["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "Any",
            "SD",
            "HD-720p",
            "HD-1080p",
            "Ultra-HD",
            "HD - 720p/1080p"
        ]
    );

    let schema = send(&app, "GET", "/api/v5/qualityprofile/schema", None).await;
    assert_eq!(schema.status, StatusCode::OK);
    spec.check(
        "get",
        "/api/v5/qualityprofile/schema",
        schema.status,
        &schema.body,
    );
    assert_eq!(schema.body["cutoff"], 0, "Unknown");
    assert_eq!(schema.body["items"][2]["name"], "WEB 480p");
    assert_eq!(schema.body["items"][2]["id"], 1000);

    // The schema as it comes allows nothing, so its cutoff isn't allowed.
    let mut profile = schema.body.clone();
    profile["name"] = json!("Mine");
    let refused = send(
        &app,
        "POST",
        "/api/v5/qualityprofile",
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
            "Cutoff must be an allowed quality or group",
            "Must contain at least one allowed quality"
        ]
    );
    first_validation_failure(spec, &refused.body);

    // Allow the WEB 720p group and make it the cutoff.
    let web = profile["items"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|item| item["name"] == "WEB 720p")
        .unwrap();
    web["allowed"] = json!(true);
    profile["cutoff"] = json!(web["id"].clone());
    profile["upgradeAllowed"] = json!(true);
    let created = send(
        &app,
        "POST",
        "/api/v5/qualityprofile",
        Some(profile.clone()),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v5/qualityprofile",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(id, 7, "after the six defaults");
    assert_eq!(
        created.location.as_deref(),
        Some("/api/v5/qualityprofile/7")
    );
    assert_eq!(created.body["cutoff"], 1001);

    let mut changed = created.body.clone();
    changed["items"][1]["maxSize"] = json!(1001);
    let path = format!("/api/v5/qualityprofile/{id}");
    let too_big = send(&app, "PUT", &path, Some(changed.clone())).await;
    assert_eq!(too_big.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        first_validation_failure(spec, &too_big.body)["propertyName"],
        "Items[1].MaxSize"
    );

    changed["items"][1]["maxSize"] = json!(150.5);
    changed["name"] = json!("Mine, renamed");
    let updated = send(&app, "PUT", &path, Some(changed)).await;
    assert_eq!(updated.status, StatusCode::ACCEPTED);
    spec.check(
        "put",
        "/api/v5/qualityprofile/{id}",
        updated.status,
        &updated.body,
    );
    let read = send(&app, "GET", &path, None).await;
    spec.check(
        "get",
        "/api/v5/qualityprofile/{id}",
        read.status,
        &read.body,
    );
    assert_eq!(read.body["name"], "Mine, renamed");
    assert_eq!(read.body["items"][1]["maxSize"], 150.5);
    assert_eq!(
        send(&app, "GET", "/api/v5/qualityprofile/99", None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // A profile a series uses stays.
    sqlx::query("INSERT INTO series (title, sort_title, clean_title, title_slug, path, metadata_provider, series_type, quality_profile_id, monitored, season_folder) VALUES ('X', 'x', 'x', 'x', '/tv/X', 'tmdb', 'standard', $1, true, true)")
        .bind(i32::try_from(id).unwrap())
        .execute(&pool)
        .await
        .unwrap();
    let in_use = send(&app, "DELETE", &path, None).await;
    assert_eq!(in_use.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        in_use.body["message"],
        "QualityProfile [Mine, renamed] is in use."
    );
    let unused = send(&app, "DELETE", "/api/v5/qualityprofile/2", None).await;
    assert_eq!(unused.status, StatusCode::NO_CONTENT);
    spec.check(
        "delete",
        "/api/v5/qualityprofile/{id}",
        unused.status,
        &unused.body,
    );
    assert_eq!(
        send(&app, "GET", "/api/v5/qualityprofile/2", None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn custom_formats_are_validated_and_scored_in_profiles(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool.clone());
    let schema = send(&app, "GET", "/api/v5/customformat/schema", None).await;
    assert_eq!(schema.status, StatusCode::OK);
    spec.check(
        "get",
        "/api/v5/customformat/schema",
        schema.status,
        &schema.body,
    );
    let implementations: Vec<&str> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["implementation"].as_str().unwrap())
        .collect();
    assert_eq!(
        implementations,
        [
            "ReleaseTitleSpecification",
            "LanguageSpecification",
            "IndexerFlagSpecification",
            "SourceSpecification",
            "ResolutionSpecification",
            "SizeSpecification",
            "ReleaseGroupSpecification",
            "ReleaseTypeSpecification",
            // Denkeeper's own (D191).
            "IndexerSpecification"
        ]
    );
    assert_eq!(schema.body[0]["presets"][0]["name"], "x264");
    assert_eq!(
        schema.body[3]["fields"][0]["selectOptions"][3]["name"],
        "Web"
    );
    let language = &schema.body[1]["fields"];
    assert_eq!(
        language[0]["selectOptions"][0],
        json!({"value": -2, "name": "Original", "order": 0})
    );
    assert_eq!(
        (
            language[1]["name"].clone(),
            language[1]["type"].clone(),
            language[1]["value"].clone()
        ),
        (json!("exceptLanguage"), json!("checkbox"), json!(false))
    );
    assert_eq!(
        schema.body[2]["fields"][0]["selectOptions"][2],
        json!({"value": 4, "name": "DoubleUpload", "order": 4})
    );

    let created = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(group_format("Good groups", "^(NTb|FLUX)$")),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v5/customformat",
        created.status,
        &created.body,
    );
    let good = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.body["specifications"][0]["fields"][0]["value"],
        "^(NTb|FLUX)$"
    );
    assert_eq!(
        created.body["specifications"][0]["implementationName"],
        "Release Group"
    );

    let taken = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(group_format("Good groups", "x")),
    )
    .await;
    assert_eq!(taken.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        first_validation_failure(spec, &taken.body)["errorMessage"],
        "Must be unique."
    );
    let broken = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(group_format("Broken", "(")),
    )
    .await;
    assert_eq!(broken.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        first_validation_failure(spec, &broken.body)["propertyName"],
        "Value"
    );
    let empty = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(json!({"name": "Empty", "specifications": []})),
    )
    .await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);

    let mut renamed = created.body.clone();
    renamed["name"] = json!("Preferred groups");
    let path = format!("/api/v5/customformat/{good}");
    let updated = send(&app, "PUT", &path, Some(renamed)).await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    spec.check(
        "put",
        "/api/v5/customformat/{id}",
        updated.status,
        &updated.body,
    );
    let read = send(&app, "GET", &path, None).await;
    spec.check("get", "/api/v5/customformat/{id}", read.status, &read.body);
    assert_eq!(read.body["name"], "Preferred groups");
    let bulk = send(
        &app,
        "PUT",
        "/api/v5/customformat/bulk",
        Some(json!({"ids": [good], "includeCustomFormatWhenRenaming": true})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK);
    spec.check("put", "/api/v5/customformat/bulk", bulk.status, &bulk.body);
    assert_eq!(bulk.body[0]["includeCustomFormatWhenRenaming"], true);

    // Profiles list every format; a profile must send them all back.
    let profile = send(&app, "GET", "/api/v5/qualityprofile/1", None).await;
    assert_eq!(
        profile.body["formatItems"],
        json!([{"format": good, "name": "Preferred groups", "score": 0}])
    );
    let mut scored = profile.body.clone();
    scored["formatItems"][0]["score"] = json!(50);
    scored["minFormatScore"] = json!(60);
    let unreachable = send(
        &app,
        "PUT",
        "/api/v5/qualityprofile/1",
        Some(scored.clone()),
    )
    .await;
    assert_eq!(unreachable.status, StatusCode::BAD_REQUEST);
    scored["minFormatScore"] = json!(0);
    let saved = send(
        &app,
        "PUT",
        "/api/v5/qualityprofile/1",
        Some(scored.clone()),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    assert_eq!(saved.body["formatItems"][0]["score"], 50);
    scored["formatItems"] = json!([]);
    let missing = send(&app, "PUT", "/api/v5/qualityprofile/1", Some(scored)).await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        first_validation_failure(spec, &missing.body)["propertyName"],
        "FormatItems"
    );

    // Deleting the last format resets the profiles' format scores.
    let deleted = send(&app, "DELETE", &path, None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    spec.check(
        "delete",
        "/api/v5/customformat/{id}",
        deleted.status,
        &deleted.body,
    );
    let profile = send(&app, "GET", "/api/v5/qualityprofile/1", None).await;
    assert_eq!(profile.body["formatItems"], json!([]));
    let another = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(group_format("Other", "^X$")),
    )
    .await;
    let bulk = send(
        &app,
        "DELETE",
        "/api/v5/customformat/bulk",
        Some(json!({"ids": [another.body["id"]]})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::NO_CONTENT);
    spec.check(
        "delete",
        "/api/v5/customformat/bulk",
        bulk.status,
        &bulk.body,
    );
    let listed = send(&app, "GET", "/api/v5/customformat", None).await;
    spec.check("get", "/api/v5/customformat", listed.status, &listed.body);
    assert_eq!(listed.body, json!([]));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn preferred_groups_win_and_avoided_groups_are_rejected(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let preferred = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(group_format("Preferred", "^GOOD$")),
    )
    .await;
    let avoided = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(group_format("Avoided", "^BAD$")),
    )
    .await;
    let mut profile = send(&app, "GET", "/api/v5/qualityprofile/1", None)
        .await
        .body;
    for item in profile["formatItems"].as_array_mut().unwrap() {
        item["score"] = if item["format"] == preferred.body["id"] {
            json!(100)
        } else {
            json!(-1000)
        };
    }
    let saved = send(&app, "PUT", "/api/v5/qualityprofile/1", Some(profile)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let _ = avoided;

    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("bad", "Possible.Agents.S01E03.1080p.WEB-DL-BAD", 1),
            magnet_item("plain", "Possible.Agents.S01E03.1080p.WEB-DL-PLAIN", 2),
            magnet_item("good", "Possible.Agents.S01E03.1080p.WEB-DL-GOOD", 3),
        ]);
    });
    let episode = episode_id(&app, show.series, 1, 3).await;
    let reply = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    let order: Vec<&str> = reply
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["release"]["guid"].as_str().unwrap())
        .collect();
    assert_eq!(
        order,
        ["good", "plain", "bad"],
        "same quality: score decides"
    );
    let good = &reply.body[0];
    assert_eq!(good["customFormatScore"], 100);
    assert_eq!(good["customFormats"][0]["name"], "Preferred");
    let bad = &reply.body[2];
    assert_eq!(
        bad["decision"]["rejections"][0]["reason"],
        "customFormatMinimumScore"
    );
    assert_eq!(
        bad["decision"]["rejections"][0]["message"],
        "Custom Formats Avoided have score -1000 below Series profile minimum 0"
    );

    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let added = transmission.calls("torrent-add");
    assert_eq!(added.len(), 1);
    assert!(
        added[0]["filename"]
            .as_str()
            .unwrap()
            .contains(&format!("{:040x}", 3)),
        "{added:?}"
    );
    let history = send(
        &app,
        "GET",
        &format!("/api/v5/history/series?seriesId={}", show.series),
        None,
    )
    .await;
    assert_eq!(
        history.body[0]["customFormatScore"], 100,
        "{}",
        history.body
    );
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(
        queue.body["records"][0]["customFormatScore"], 100,
        "{}",
        queue.body
    );
}

/// D191's Indexer condition: releases from the indexer score, and so do
/// the grab's history and queue rows and a file grabbed from it, so the
/// file doesn't look worse than the releases it came from.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_indexer_format_scores_its_releases_grabs_and_files(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let format = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(json!({
            "name": "Trusted tracker",
            "includeCustomFormatWhenRenaming": false,
            "specifications": [{
                "name": "Jackett",
                "implementation": "IndexerSpecification",
                "negate": false,
                "required": false,
                "fields": [{"name": "value", "value": "^jackett tracker$"}]
            }]
        })),
    )
    .await;
    assert_eq!(format.status, StatusCode::CREATED, "{}", format.body);
    let mut profile = send(&app, "GET", "/api/v5/qualityprofile/1", None)
        .await
        .body;
    profile["formatItems"][0]["score"] = json!(30);
    let saved = send(&app, "PUT", "/api/v5/qualityprofile/1", Some(profile)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let file = send(
        &app,
        "GET",
        &format!("/api/v5/episodefile/{}", show.file),
        None,
    )
    .await;
    assert_eq!(
        file.body["customFormatScore"], 0,
        "no indexer known: {}",
        file.body
    );
    sqlx::query("UPDATE episode_files SET indexer = 'Jackett tracker' WHERE id = $1")
        .bind(show.file)
        .execute(&pool)
        .await
        .unwrap();
    let file = send(
        &app,
        "GET",
        &format!("/api/v5/episodefile/{}", show.file),
        None,
    )
    .await;
    assert_eq!(file.body["customFormatScore"], 30, "{}", file.body);
    assert_eq!(file.body["customFormats"][0]["name"], "Trusted tracker");

    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item(
            "one",
            "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
            1,
        )]);
    });
    let episode = episode_id(&app, show.series, 1, 3).await;
    let reply = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    assert_eq!(reply.body[0]["customFormatScore"], 30, "{}", reply.body);
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 1);
    let history = send(
        &app,
        "GET",
        &format!("/api/v5/history/series?seriesId={}", show.series),
        None,
    )
    .await;
    assert_eq!(history.body[0]["customFormatScore"], 30, "{}", history.body);
}

/// History stores a quality as its id and revision and rebuilds the JSON
/// from the `qualities` table (migration 23): that table must be upstream's
/// quality list exactly as `denkeeper_parser` serializes it.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_qualities_table_is_upstreams(pool: PgPool) {
    let stored: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('id', id, 'name', name, 'source', source,
                                   'resolution', resolution)
         FROM qualities ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let mut expected: Vec<Value> = denkeeper_parser::quality::Quality::ALL
        .iter()
        .map(|quality| serde_json::to_value(quality).unwrap())
        .collect();
    expected.sort_by_key(|quality| quality["id"].as_i64());
    assert_eq!(stored, expected);
}

/// A format of one condition.
fn one_condition_format(name: &str, implementation: &str, fields: Value) -> Value {
    json!({
        "name": name,
        "includeCustomFormatWhenRenaming": false,
        "specifications": [{
            "name": name,
            "implementation": implementation,
            "negate": false,
            "required": false,
            "fields": fields
        }]
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn language_and_indexer_flag_conditions_score_releases(pool: PgPool) {
    let (show, app, _transmission, fake) = automatic_setup(&pool).await;
    sqlx::query("UPDATE series SET original_language = 'en' WHERE id = $1")
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    for format in [
        one_condition_format(
            "Freeleech",
            "IndexerFlagSpecification",
            json!([{"name": "value", "value": 1}]),
        ),
        one_condition_format(
            "Original",
            "LanguageSpecification",
            json!([{"name": "value", "value": -2}, {"name": "exceptLanguage", "value": false}]),
        ),
    ] {
        let created = send(&app, "POST", "/api/v5/customformat", Some(format)).await;
        assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    }
    let broken = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(one_condition_format(
            "Broken",
            "LanguageSpecification",
            json!([{"name": "value", "value": 999}]),
        )),
    )
    .await;
    assert_eq!(broken.status, StatusCode::BAD_REQUEST, "{}", broken.body);

    let freeleech = magnet_item("free", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 1).replace(
        "</item>",
        r#"<torznab:attr name="downloadvolumefactor" value="0"/></item>"#,
    );
    let french = magnet_item(
        "french",
        "Possible.Agents.S01E03.FRENCH.1080p.WEB-DL-GRP",
        2,
    );
    fake.with(|state| state.feed = torznab_feed(&[freeleech, french]));
    let episode = episode_id(&app, show.series, 1, 3).await;
    let reply = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let summary: Vec<(String, Vec<String>, Vec<String>)> = reply
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|release| {
            let names = |list: &Value| -> Vec<String> {
                list.as_array()
                    .unwrap()
                    .iter()
                    .map(|item| item["name"].as_str().unwrap().to_owned())
                    .collect()
            };
            (
                release["release"]["guid"].as_str().unwrap().to_owned(),
                names(&release["languages"]),
                names(&release["customFormats"]),
            )
        })
        .collect();
    let find = |guid: &str| summary.iter().find(|(g, _, _)| g == guid).unwrap().clone();
    assert_eq!(
        find("free"),
        (
            "free".to_owned(),
            vec!["English".to_owned()],
            vec!["Freeleech".to_owned(), "Original".to_owned()]
        ),
        "no language in the title: the series' own; flagged freeleech"
    );
    assert_eq!(
        find("french"),
        ("french".to_owned(), vec!["French".to_owned()], Vec::new())
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn languages_are_listed_as_upstream(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool);
    let all = send(&app, "GET", "/api/v5/language", None).await;
    spec.check("get", "/api/v5/language", all.status, &all.body);
    let languages = all.body.as_array().unwrap();
    assert_eq!(languages.len(), 55);
    assert_eq!(
        languages[0],
        json!({"id": -2, "name": "Original", "nameLower": "original"})
    );
    assert_eq!(languages[1]["name"], "Unknown");
    assert_eq!(languages[2]["name"], "Arabic");
    let one = send(&app, "GET", "/api/v5/language/1", None).await;
    spec.check("get", "/api/v5/language/{id}", one.status, &one.body);
    assert_eq!(
        one.body,
        json!({"id": 1, "name": "English", "nameLower": "english"})
    );
    let missing = send(&app, "GET", "/api/v5/language/999", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}
