//! Settings > Tags: what uses each tag, and auto tags.

use axum::http::StatusCode;
use denkeeper_db::sqlx::PgPool;
use denkeeper_test_support::html;
use denkeeper_test_support::page::sign_in;
use serde_json::{Value, json};

use crate::{api_json, api_post, app, setup, signed_in};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_tags_page_shows_what_uses_each_tag_and_deletes_unused_ones(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let page = signed_in(&app, "GET", "/settings/tags", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("No tags have been added yet."),
        "{}",
        page.body
    );

    let saved = signed_in(&app, "POST", "/settings/profiles/delay/save", &cookie,
        Some("id=0&enableUsenet=on&enableTorrent=on&preferredProtocol=torrent&usenetDelay=120&torrentDelay=0&minimumCustomFormatScore=0&tags=kids")).await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    let saved = signed_in(
        &app,
        "POST",
        "/settings/profiles/release/save",
        &cookie,
        Some(
            "id=0&name=HD&enabled=on&required=1080p&airDateGracePeriod=0&tags=hd&excludedTags=kids",
        ),
    )
    .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    let (status, spare) = api_post(&app, "/api/v5/tag", &json!({"label": "spare"})).await;
    assert_eq!(status, StatusCode::CREATED);
    let tags = api_json(&app, "/api/v5/tag").await;
    let kids = tags
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["label"] == "kids")
        .unwrap()["id"]
        .as_i64()
        .unwrap();

    let page = signed_in(&app, "GET", "/settings/tags", &cookie, None).await;
    let body = &page.body;
    // Cards by label, with upstream's counts and the details.
    let (hd, rest) = body.split_once(">kids<").unwrap();
    assert!(
        hd.contains(">hd<") && hd.contains("1 release profile"),
        "{body}"
    );
    let (kids_card, spare_card) = rest.split_once(">spare<").unwrap();
    assert!(
        kids_card.contains("1 delay profile")
            && kids_card.contains("1 release profile")
            && kids_card.contains("Prefer Torrent · Usenet: 2 hours · Torrent: No Delay")
            && html::has_link_text(kids_card, "/settings/profiles/release/1", "HD")
            && kids_card.contains("can't be deleted"),
        "{kids_card}"
    );
    assert!(!kids_card.contains("/delete"), "{kids_card}");
    assert!(
        spare_card.contains("No links")
            && spare_card.contains(&format!("/settings/tags/{}/delete", spare["id"])),
        "{spare_card}"
    );
    assert!(
        html::has_link(body, "/settings/tags"),
        "the sidebar links the page"
    );

    // A tag in use stays; an unused one goes.
    let reply = signed_in(
        &app,
        "POST",
        &format!("/settings/tags/{kids}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/settings/tags?notice=inuse")
    );
    let reply = signed_in(
        &app,
        "POST",
        &format!("/settings/tags/{}/delete", spare["id"]),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/settings/tags?notice=deleted")
    );
    let labels: Vec<Value> = api_json(&app, "/api/v5/tag")
        .await
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["label"].clone())
        .collect();
    assert_eq!(labels, vec![json!("hd"), json!("kids")]);
    let page = signed_in(&app, "GET", "/settings/tags?notice=deleted", &cookie, None).await;
    assert!(
        page.body.contains("Tag deleted."),
        "the page confirms the deletion: {}",
        page.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn auto_tags_are_built_and_listed_on_the_tags_page(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let page = signed_in(&app, "GET", "/settings/tags", &cookie, None).await;
    assert!(page.body.contains("No auto tags yet."), "{}", page.body);
    let page = signed_in(&app, "GET", "/settings/tags/autotagging/new", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        html::option(
            &page.body,
            "addImplementation",
            "QualityProfileSpecification"
        )
        .is_some_and(|choice| !choice.selected && choice.label == "Quality Profile"),
        "{}",
        page.body
    );

    // Adding a condition shows it with its fields, keeping what was typed.
    let form = "id=0&name=Dramas&tags=drama&conditionCount=0&addImplementation=GenreSpecification&intent=add";
    let page = signed_in(
        &app,
        "POST",
        "/settings/tags/autotagging/save",
        &cookie,
        Some(form),
    )
    .await;
    assert!(
        page.body.contains(r#"name="spec.0.field.value""#)
            && html::input_value(&page.body, "tags").as_deref() == Some("drama"),
        "{}",
        page.body
    );
    // The API's refusals show on the form.
    let form = "id=0&name=Dramas&tags=&conditionCount=1&spec.0.implementation=GenreSpecification&spec.0.name=Genre&spec.0.field.value=&intent=save";
    let page = signed_in(
        &app,
        "POST",
        "/settings/tags/autotagging/save",
        &cookie,
        Some(form),
    )
    .await;
    assert_eq!(page.status, StatusCode::BAD_REQUEST);
    assert!(
        page.body.contains("&#39;Tags&#39; must not be empty."),
        "{}",
        page.body
    );

    let form = "id=0&name=Dramas&tags=drama&removeTagsAutomatically=on&conditionCount=2&spec.0.implementation=GenreSpecification&spec.0.name=Genre&spec.0.field.value=Drama%2C+Crime&spec.1.implementation=QualityProfileSpecification&spec.1.name=Profile&spec.1.required=on&spec.1.field.value=1&intent=save";
    let saved = signed_in(
        &app,
        "POST",
        "/settings/tags/autotagging/save",
        &cookie,
        Some(form),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/tags?notice=ruleSaved"),
        "{}",
        saved.body
    );
    let rules = api_json(&app, "/api/v5/autotagging").await;
    let rule = &rules[0];
    let id = rule["id"].as_i64().unwrap();
    assert_eq!(rule["removeTagsAutomatically"], true);
    assert_eq!(
        rule["specifications"][0]["fields"][0]["value"],
        json!(["Drama", "Crime"])
    );
    assert_eq!(rule["specifications"][1]["fields"][0]["value"], 1);
    assert_eq!(rule["specifications"][1]["required"], true);

    // The page lists the rule; its tag's card counts and links it.
    let page = signed_in(
        &app,
        "GET",
        "/settings/tags?notice=ruleSaved",
        &cookie,
        None,
    )
    .await;
    let body = &page.body;
    assert!(body.contains("Auto tag saved."), "{body}");
    assert!(
        html::has_link(body, &format!("/settings/tags/autotagging/{id}"))
            && body.contains("2 conditions")
            && html::has_text(body, "span", "badge info", "drama")
            && html::has_text(body, "span", "badge success", "Profile")
            && body.contains("1 auto tagging")
            && html::has_link_text(body, &format!("/settings/tags/autotagging/{id}"), "Dramas"),
        "{body}"
    );

    // Editing shows the stored values; the profile is a select.
    let page = signed_in(
        &app,
        "GET",
        &format!("/settings/tags/autotagging/{id}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains(r#"value="Drama, Crime""#)
            && page
                .body
                .contains(r#"<select name="spec.1.field.value" id="control-spec.1.field.value">"#)
            && html::selected_option(&page.body, "spec.1.field.value")
                .is_some_and(|(value, _)| value == "1")
            && html::input_value(&page.body, "tags").as_deref() == Some("drama"),
        "{}",
        page.body
    );

    // The movies' rules have their own forms with Radarr's conditions
    // (D174) and share the tags.
    let page = signed_in(
        &app,
        "GET",
        "/settings/tags/movieautotagging/new",
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        html::option(&page.body, "addImplementation", "KeywordSpecification")
            .is_some_and(|choice| !choice.selected && choice.label == "Keyword")
            && !page.body.contains("NetworkSpecification")
            && page.body.contains("A movie matches when"),
        "{}",
        page.body
    );
    let form = "id=0&name=Long&tags=drama&conditionCount=1&spec.0.implementation=RuntimeSpecification&spec.0.name=Runtime&spec.0.field.min=150&spec.0.field.max=400&intent=save";
    let saved = signed_in(
        &app,
        "POST",
        "/settings/tags/movieautotagging/save",
        &cookie,
        Some(form),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/tags?notice=ruleSaved"),
        "{}",
        saved.body
    );
    let movie_rules = api_json(&app, "/api/v3/autotagging").await;
    let movie_rule = movie_rules[0]["id"].as_i64().unwrap();
    assert_eq!(
        movie_rules[0]["specifications"][0]["fields"][1]["value"],
        400
    );
    assert_eq!(
        api_json(&app, "/api/v5/autotagging")
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let page = signed_in(&app, "GET", "/settings/tags", &cookie, None).await;
    assert!(
        page.body.contains("Movie Auto Tagging")
            && html::has_link(
                &page.body,
                &format!("/settings/tags/movieautotagging/{movie_rule}")
            )
            && page.body.contains("2 auto tagging")
            && html::has_link_text(
                &page.body,
                &format!("/settings/tags/movieautotagging/{movie_rule}"),
                "Long"
            ),
        "{}",
        page.body
    );
    let page = signed_in(
        &app,
        "GET",
        &format!("/settings/tags/movieautotagging/{movie_rule}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains(r#"name="spec.0.field.max""#)
            && page.body.contains(&format!(
                r#"action="/settings/tags/movieautotagging/{movie_rule}/delete""#
            )),
        "{}",
        page.body
    );
    // The music's rules too, with Lidarr's conditions (D177).
    let page = signed_in(
        &app,
        "GET",
        "/settings/tags/musicautotagging/new",
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        html::option(
            &page.body,
            "addImplementation",
            "MetadataProfileSpecification"
        )
        .is_some_and(|choice| !choice.selected && choice.label == "Metadata Profile")
            && !page.body.contains("NetworkSpecification")
            && page.body.contains("An artist matches when"),
        "{}",
        page.body
    );
    let metadata = api_json(&app, "/api/v1/metadataprofile").await[0]["id"].clone();
    let form = format!(
        "id=0&name=Profiled&tags=drama&conditionCount=1&spec.0.implementation=MetadataProfileSpecification&spec.0.name=Profile&spec.0.field.value={metadata}&intent=save"
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/tags/musicautotagging/save",
        &cookie,
        Some(&form),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/tags?notice=ruleSaved"),
        "{}",
        saved.body
    );
    let music_rules = api_json(&app, "/api/v1/autotagging").await;
    let music_rule = music_rules[0]["id"].as_i64().unwrap();
    assert_eq!(
        music_rules[0]["specifications"][0]["fields"][0]["value"],
        metadata
    );
    let page = signed_in(&app, "GET", "/settings/tags", &cookie, None).await;
    assert!(
        page.body.contains("Music Auto Tagging")
            && html::has_link(
                &page.body,
                &format!("/settings/tags/musicautotagging/{music_rule}")
            ),
        "{}",
        page.body
    );
    let page = signed_in(
        &app,
        "GET",
        &format!("/settings/tags/musicautotagging/{music_rule}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body
            .contains(r#"<select name="spec.0.field.value" id="control-spec.0.field.value">"#),
        "{}",
        page.body
    );
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/settings/tags/musicautotagging/{music_rule}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::SEE_OTHER);
    assert_eq!(api_json(&app, "/api/v1/autotagging").await, json!([]));
    let missing = signed_in(
        &app,
        "GET",
        &format!("/settings/tags/movieautotagging/{id}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "a shows' rule");
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/settings/tags/movieautotagging/{movie_rule}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some("/settings/tags?notice=ruleDeleted")
    );
    assert_eq!(api_json(&app, "/api/v3/autotagging").await, json!([]));

    let deleted = signed_in(
        &app,
        "POST",
        &format!("/settings/tags/autotagging/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some("/settings/tags?notice=ruleDeleted")
    );
    assert_eq!(api_json(&app, "/api/v5/autotagging").await, json!([]));
}
