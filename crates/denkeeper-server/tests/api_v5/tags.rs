//! Tags, auto tagging and release profiles.

use axum::http::StatusCode;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{app, delay_profile, first_validation_failure, library_with_show, send};

fn auto_tag_rule(name: &str, tag: i32, remove: bool, condition: Value) -> Value {
    json!({
        "name": name, "removeTagsAutomatically": remove, "tags": [tag],
        "specifications": [condition],
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn auto_tagging_rules_are_validated_and_tag_series(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let mut tags = Vec::new();
    for label in ["anime", "hq"] {
        let created = send(&app, "POST", "/api/v5/tag", Some(json!({"label": label}))).await;
        tags.push(i32::try_from(created.body["id"].as_i64().unwrap()).unwrap());
    }
    let (anime, hq) = (tags[0], tags[1]);

    let schema = send(&app, "GET", "/api/v5/autotagging/schema", None).await;
    spec.check(
        "get",
        "/api/v5/autotagging/schema",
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
    assert_eq!(implementations.len(), 11);
    assert_eq!(implementations.last(), Some(&"SeriesTypeSpecification"));
    let status = &schema.body[7];
    assert_eq!(status["implementationName"], "Status");
    assert_eq!(status["fields"][0]["name"], "status");
    assert_eq!(
        status["fields"][0]["selectOptions"][0],
        json!({"value": -1, "name": "Deleted", "order": -1})
    );
    assert_eq!(schema.body[9]["fields"][1]["label"], "Maximum Year");

    // Upstream's shared validators, then the condition's.
    let refused = send(&app, "POST", "/api/v5/autotagging", Some(json!({}))).await;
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
            "'Name' must not be empty.",
            "'Tags' must not be empty.",
            "Must contain at least one Condition"
        ]
    );
    let empty_genre = json!({"name": "g", "implementation": "GenreSpecification", "fields": []});
    let refused = send(
        &app,
        "POST",
        "/api/v5/autotagging",
        Some(auto_tag_rule("Dramas", anime, false, empty_genre)),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        refused.body[0]["errorMessage"],
        "'Value' must not be empty."
    );

    let anime_type = json!({
        "name": "Anime", "implementation": "SeriesTypeSpecification",
        "fields": [{"name": "value", "value": 2}],
    });
    let created = send(
        &app,
        "POST",
        "/api/v5/autotagging",
        Some(auto_tag_rule("Anime", anime, false, anime_type)),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check("post", "/api/v5/autotagging", created.status, &created.body);
    assert_eq!(created.body["specifications"][0]["fields"][0]["value"], 2);
    let taken = send(
        &app,
        "POST",
        "/api/v5/autotagging",
        Some(auto_tag_rule(
            "Anime",
            anime,
            false,
            json!({"name": "m", "implementation": "MonitoredSpecification"}),
        )),
    )
    .await;
    assert_eq!(taken.body[0]["errorMessage"], "Must be unique.");
    let profile_two = json!({
        "name": "Two", "implementation": "QualityProfileSpecification",
        "fields": [{"name": "value", "value": "2"}],
    });
    let second = send(
        &app,
        "POST",
        "/api/v5/autotagging",
        Some(auto_tag_rule("Better", hq, true, profile_two)),
    )
    .await;
    assert_eq!(second.status, StatusCode::CREATED, "{}", second.body);
    let second_id = second.body["id"].as_i64().unwrap();
    let list = send(&app, "GET", "/api/v5/autotagging", None).await;
    spec.check("get", "/api/v5/autotagging", list.status, &list.body);
    assert_eq!(list.body.as_array().unwrap().len(), 2);

    // A series edit applies the rules: both match...
    let uri = format!("/api/v5/series/{}", show.series);
    let mut body = send(&app, "GET", &uri, None).await.body;
    body["seriesType"] = json!("anime");
    body["qualityProfileId"] = json!(2);
    let updated = send(&app, "PUT", &uri, Some(body.clone())).await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    assert_eq!(updated.body["tags"], json!([anime, hq]));
    // ...then neither: the second rule takes its tag off, the first keeps
    // its own.
    body["seriesType"] = json!("standard");
    body["qualityProfileId"] = json!(1);
    body["tags"] = json!([anime, hq]);
    let updated = send(&app, "PUT", &uri, Some(body)).await;
    assert_eq!(updated.body["tags"], json!([anime]));

    // The tag's details name the rule, and it can't be deleted.
    let detail = send(&app, "GET", &format!("/api/v5/tag/detail/{hq}"), None).await;
    assert_eq!(detail.body["autoTagIds"], json!([second_id]));
    let refused = send(&app, "DELETE", &format!("/api/v5/tag/{hq}"), None).await;
    assert_eq!(refused.status, StatusCode::CONFLICT);

    let rule_uri = format!("/api/v5/autotagging/{second_id}");
    let mut rule = send(&app, "GET", &rule_uri, None).await;
    spec.check("get", "/api/v5/autotagging/{id}", rule.status, &rule.body);
    rule.body["name"] = json!("Profile two");
    let saved = send(&app, "PUT", &rule_uri, Some(rule.body)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v5/autotagging/{id}", saved.status, &saved.body);
    assert_eq!(saved.body["name"], "Profile two");
    let deleted = send(&app, "DELETE", &rule_uri, None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let gone = send(&app, "GET", &rule_uri, None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    let freed = send(&app, "DELETE", &format!("/api/v5/tag/{hq}"), None).await;
    assert_eq!(freed.status, StatusCode::NO_CONTENT);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn tags_are_lower_case_reused_and_kept_while_used(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool.clone());
    let created = send(&app, "POST", "/api/v5/tag", Some(json!({"label": "Anime"}))).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check("post", "/api/v5/tag", created.status, &created.body);
    assert_eq!(created.body["label"], "anime");
    let id = created.body["id"].as_i64().unwrap();
    let again = send(&app, "POST", "/api/v5/tag", Some(json!({"label": "ANIME"}))).await;
    assert_eq!(again.body["id"], id, "the same tag");
    let bad = send(
        &app,
        "POST",
        "/api/v5/tag",
        Some(json!({"label": "kids tv"})),
    )
    .await;
    assert_eq!(
        first_validation_failure(spec, &bad.body)["errorMessage"],
        "Allowed characters a-z, 0-9 and -"
    );
    let empty = send(&app, "POST", "/api/v5/tag", Some(json!({"label": ""}))).await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);

    let renamed = send(
        &app,
        "PUT",
        &format!("/api/v5/tag/{id}"),
        Some(json!({"id": id, "label": "Cartoons"})),
    )
    .await;
    assert_eq!(renamed.status, StatusCode::ACCEPTED, "{}", renamed.body);
    spec.check("put", "/api/v5/tag/{id}", renamed.status, &renamed.body);
    assert_eq!(renamed.body["label"], "cartoons");
    let listed = send(&app, "GET", "/api/v5/tag", None).await;
    spec.check("get", "/api/v5/tag", listed.status, &listed.body);
    assert_eq!(listed.body, json!([{"id": id, "label": "cartoons"}]));

    // A delay profile uses it: details say so and it can't go.
    let profile = send(
        &app,
        "POST",
        "/api/v5/delayprofile",
        Some(delay_profile(&[i32::try_from(id).unwrap()], 30)),
    )
    .await;
    assert_eq!(profile.status, StatusCode::CREATED, "{}", profile.body);
    let detail = send(&app, "GET", &format!("/api/v5/tag/detail/{id}"), None).await;
    spec.check(
        "get",
        "/api/v5/tag/detail/{id}",
        detail.status,
        &detail.body,
    );
    assert_eq!(detail.body["delayProfileIds"], json!([profile.body["id"]]));
    let all = send(&app, "GET", "/api/v5/tag/detail", None).await;
    spec.check("get", "/api/v5/tag/detail", all.status, &all.body);
    let refused = send(&app, "DELETE", &format!("/api/v5/tag/{id}"), None).await;
    assert_eq!(refused.status, StatusCode::CONFLICT);
    assert_eq!(
        refused.body["message"],
        "'cartoons' cannot be deleted since it's still in use"
    );
    let gone = send(
        &app,
        "DELETE",
        &format!("/api/v5/delayprofile/{}", profile.body["id"]),
        None,
    )
    .await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT);
    let deleted = send(&app, "DELETE", &format!("/api/v5/tag/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let missing = send(&app, "GET", &format!("/api/v5/tag/{id}"), None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn release_profiles_are_validated_and_show_in_tag_details(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool.clone());
    let mut tags = Vec::new();
    for label in ["hd", "kids"] {
        let id: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ($1) RETURNING id")
            .bind(label)
            .fetch_one(&pool)
            .await
            .unwrap();
        tags.push(id);
    }
    let listed = send(&app, "GET", "/api/v5/releaseprofile", None).await;
    spec.check("get", "/api/v5/releaseprofile", listed.status, &listed.body);
    assert_eq!(listed.body, json!([]));

    // Upstream's rules, in its order.
    let invalid = send(
        &app,
        "POST",
        "/api/v5/releaseprofile",
        Some(
            json!({"enabled": true, "required": [" "], "indexerIds": [42],
                    "tags": [tags[0]], "excludedTags": [tags[0]]}),
        ),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    first_validation_failure(spec, &invalid.body);
    let messages: Vec<&str> = invalid
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorMessage"].as_str().unwrap())
        .collect();
    assert_eq!(
        messages,
        [
            "'Must contain' should not contain whitespaces or an empty string",
            "Indexer does not exist: 42",
            "'Air Date Grace Period' must not be empty.",
            "'hd' cannot be in both 'Tags' and 'Excluded Tags'",
        ]
    );
    let nothing = send(
        &app,
        "POST",
        "/api/v5/releaseprofile",
        Some(json!({"enabled": true, "airDateGracePeriod": 0})),
    )
    .await;
    assert_eq!(
        first_validation_failure(spec, &nothing.body)["errorMessage"],
        "'Must contain' or 'Must not contain' is required"
    );

    let profile = json!({"name": "HD", "enabled": true, "required": ["1080p", "/x26[45]/i"],
                         "ignored": ["CAM"], "airDateRestriction": true,
                         "airDateGracePeriod": 6, "allowSeasonPackWithoutAllEpisodesAired": false,
                         "indexerIds": [], "tags": [tags[0]], "excludedTags": [tags[1]]});
    let created = send(
        &app,
        "POST",
        "/api/v5/releaseprofile",
        Some(profile.clone()),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v5/releaseprofile",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    let mut expected = profile.clone();
    expected["id"] = json!(id);
    assert_eq!(created.body, expected);
    let fetched = send(&app, "GET", &format!("/api/v5/releaseprofile/{id}"), None).await;
    spec.check(
        "get",
        "/api/v5/releaseprofile/{id}",
        fetched.status,
        &fetched.body,
    );
    assert_eq!(fetched.body, expected);

    let detail = send(
        &app,
        "GET",
        &format!("/api/v5/tag/detail/{}", tags[1]),
        None,
    )
    .await;
    assert_eq!(detail.body["excludedReleaseProfileIds"], json!([id]));
    let detail = send(
        &app,
        "GET",
        &format!("/api/v5/tag/detail/{}", tags[0]),
        None,
    )
    .await;
    assert_eq!(detail.body["restrictionIds"], json!([id]));
    let refused = send(&app, "DELETE", &format!("/api/v5/tag/{}", tags[1]), None).await;
    assert_eq!(refused.status, StatusCode::CONFLICT);

    let mut changed = expected.clone();
    changed["excludedTags"] = json!([]);
    changed["enabled"] = json!(false);
    let updated = send(
        &app,
        "PUT",
        &format!("/api/v5/releaseprofile/{id}"),
        Some(changed.clone()),
    )
    .await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    spec.check(
        "put",
        "/api/v5/releaseprofile/{id}",
        updated.status,
        &updated.body,
    );
    assert_eq!(updated.body, changed);
    let missing = send(&app, "PUT", "/api/v5/releaseprofile/999", Some(changed)).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/releaseprofile/{id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let gone = send(&app, "GET", &format!("/api/v5/releaseprofile/{id}"), None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

/// The clean library's tag can't be deleted while it tags with it
/// (`keepAndTag`): the delete would turn the setting into `keep` without a
/// word. Our own guard; another level leaves the tag free.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_list_sync_tag_isnt_deleted_while_it_tags(pool: PgPool) {
    let app = app(pool.clone());
    let created = send(
        &app,
        "POST",
        "/api/v5/tag",
        Some(json!({"label": "unlisted"})),
    )
    .await;
    let tag = created.body["id"].as_i64().unwrap();
    let settings = json!({"id": 1, "listSyncLevel": "keepAndTag", "listSyncTag": tag});
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/importlist/1",
        Some(settings.clone()),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let refused = send(&app, "DELETE", &format!("/api/v5/tag/{tag}"), None).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(
        refused.body["message"],
        "'unlisted' cannot be deleted since it's still in use"
    );
    let kept = send(&app, "GET", "/api/v5/settings/importlist", None).await;
    assert_eq!(kept.body, settings, "the clean library still tags");

    let changed = send(
        &app,
        "PUT",
        "/api/v5/settings/importlist/1",
        Some(json!({"id": 1, "listSyncLevel": "logOnly", "listSyncTag": tag})),
    )
    .await;
    assert_eq!(changed.status, StatusCode::ACCEPTED, "{}", changed.body);
    let deleted = send(&app, "DELETE", &format!("/api/v5/tag/{tag}"), None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
}
