//! Settings > Profiles, Quality and Custom Formats for the three
//! libraries: quality, delay and release profiles, quality sizes and
//! custom formats.

use axum::http::StatusCode;
use denkeeper_db::sqlx::PgPool;
use denkeeper_test_support::html;
use denkeeper_test_support::page::sign_in;
use serde_json::json;

use crate::{api_json, app, setup, signed_in};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn profile_and_quality_settings_save_through_the_api(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/profiles", &cookie, None).await;
    assert!(
        html::has_text(&page.body, "a", "", "HD-720p"),
        "the default profiles: {}",
        page.body
    );

    // A new profile from the schema: nothing allowed is refused.
    let page = signed_in(&app, "GET", "/settings/profiles/new", &cookie, None).await;
    assert!(page.body.contains(r#"name="q4.allowed""#), "{}", page.body);
    let refused = signed_in(
        &app,
        "POST",
        "/settings/profiles/save",
        &cookie,
        Some("id=0&name=Mine"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused.body.contains("alert danger")
            && html::input_value(&refused.body, "name").as_deref() == Some("Mine"),
        "{}",
        refused.body
    );
    let saved = signed_in(&app, "POST", "/settings/profiles/save", &cookie,
        Some("id=0&name=Mine&upgradeAllowed=on&q4.allowed=on&q4.max=&q6.allowed=on&q6.position=1&cutoff=4&minUpgradeFormatScore=1")).await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/profiles?notice=saved"),
        "{}",
        saved.body
    );
    let profiles = api_json(&app, "/api/v5/qualityprofile").await;
    let mine = profiles
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Mine")
        .unwrap()
        .clone();
    assert_eq!(
        (mine["upgradeAllowed"].clone(), mine["cutoff"].clone()),
        (json!(true), json!(4))
    );
    let allowed: Vec<i64> = mine["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["allowed"] == true)
        .map(|item| item["quality"]["id"].as_i64().unwrap())
        .collect();
    assert_eq!(
        allowed,
        [4, 6],
        "lowest first; Bluray-720p (6) moved to the top"
    );
    let id = mine["id"].as_i64().unwrap();
    let page = signed_in(
        &app,
        "GET",
        &format!("/settings/profiles/{id}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(
        html::selected_option(&page.body, "cutoff"),
        Some(("4".to_owned(), "HDTV-720p".to_owned())),
        "{}",
        page.body
    );
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/profiles/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/profiles?notice=deleted")
    );

    // Quality titles.
    let page = signed_in(&app, "GET", "/settings/quality", &cookie, None).await;
    let definitions = api_json(&app, "/api/v5/qualitydefinition").await;
    let first = definitions[1]["id"].as_i64().unwrap();
    assert!(
        page.body.contains(&format!(r#"name="title.{first}""#)),
        "{}",
        page.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/quality",
        &cookie,
        Some(&format!("title.{first}=Standard+TV")),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/quality?notice=saved"),
        "{}",
        saved.body
    );
    let definitions = api_json(&app, "/api/v5/qualitydefinition").await;
    let changed = definitions
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == first)
        .unwrap();
    assert_eq!(changed["title"], "Standard TV");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn custom_formats_are_built_condition_by_condition(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/customformats/new", &cookie, None).await;
    assert!(
        html::option(&page.body, "addImplementation", "ReleaseTitleSpecification")
            .is_some_and(|choice| !choice.selected),
        "{}",
        page.body
    );

    // Adding a condition shows the form again with it, nothing saved yet.
    let added = signed_in(&app, "POST", "/settings/customformats/save", &cookie,
        Some("id=0&name=x265&conditionCount=0&addImplementation=ReleaseTitleSpecification&intent=add")).await;
    assert_eq!(added.status, StatusCode::OK, "{}", added.body);
    assert!(
        added.body.contains(r#"name="spec.0.field.value""#),
        "{}",
        added.body
    );
    assert_eq!(
        html::input_value(&added.body, "name").as_deref(),
        Some("x265"),
        "the name is kept"
    );
    assert_eq!(api_json(&app, "/api/v5/customformat").await, json!([]));

    // A bad pattern is the API's to refuse.
    let refused = signed_in(&app, "POST", "/settings/customformats/save", &cookie,
        Some("id=0&name=x265&conditionCount=1&spec.0.implementation=ReleaseTitleSpecification&spec.0.name=x265&spec.0.field.value=%28unclosed&intent=save")).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert!(
        refused.body.contains("alert danger") && refused.body.contains("(unclosed"),
        "{}",
        refused.body
    );

    let saved = signed_in(&app, "POST", "/settings/customformats/save", &cookie,
        Some("id=0&name=x265&conditionCount=1&spec.0.implementation=ReleaseTitleSpecification&spec.0.name=x265&spec.0.required=on&spec.0.field.value=%28x%7Ch%29%5C.%3F265&intent=save")).await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/customformats?notice=saved"),
        "{}",
        saved.body
    );
    let formats = api_json(&app, "/api/v5/customformat").await;
    let format = &formats[0];
    assert_eq!(format["specifications"][0]["required"], true);
    assert_eq!(
        format["specifications"][0]["fields"][0]["value"],
        r"(x|h)\.?265"
    );
    let list = signed_in(&app, "GET", "/settings/customformats", &cookie, None).await;
    assert!(list.body.contains("x265*"), "{}", list.body);

    // Edit: add a size condition, then remove the title one and save.
    let id = format["id"].as_i64().unwrap();
    let page = signed_in(
        &app,
        "GET",
        &format!("/settings/customformats/{id}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(
        html::input_value(&page.body, "conditionCount").as_deref(),
        Some("1"),
        "{}",
        page.body
    );
    let replaced = signed_in(&app, "POST", "/settings/customformats/save", &cookie, Some(&format!(
        "id={id}&name=Small&conditionCount=2&spec.0.implementation=ReleaseTitleSpecification&spec.0.name=x265&spec.0.remove=on&spec.0.field.value=x\
         &spec.1.implementation=SizeSpecification&spec.1.name=Under+1+GB&spec.1.field.min=0&spec.1.field.max=1&intent=save"))).await;
    assert_eq!(
        replaced.location.as_deref(),
        Some("/settings/customformats?notice=saved"),
        "{}",
        replaced.body
    );
    let format = api_json(&app, &format!("/api/v5/customformat/{id}")).await;
    assert_eq!(format["name"], "Small");
    let kinds: Vec<&str> = format["specifications"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["implementation"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["SizeSpecification"]);

    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/customformats/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/customformats?notice=deleted")
    );
    assert_eq!(api_json(&app, "/api/v5/customformat").await, json!([]));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn release_profiles_are_added_edited_and_removed(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/profiles", &cookie, None).await;
    assert!(page.body.contains("No release profiles."), "{}", page.body);
    let form = signed_in(&app, "GET", "/settings/profiles/release/new", &cookie, None).await;
    assert!(form.body.contains(r#"name="required""#), "{}", form.body);

    // Nothing to restrict: the API's message.
    let refused = signed_in(
        &app,
        "POST",
        "/settings/profiles/release/save",
        &cookie,
        Some("id=0&name=Empty&enabled=on&airDateGracePeriod=0"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(refused.body.contains("is required"), "{}", refused.body);

    let saved = signed_in(
        &app,
        "POST",
        "/settings/profiles/release/save",
        &cookie,
        Some("id=0&name=HD&enabled=on&required=1080p%0D%0A%0D%0A720p&ignored=CAM&airDateGracePeriod=0&tags=hd&excludedTags=kids"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/profiles?notice=saved"),
        "{}",
        saved.body
    );
    let (id, required): (i32, Vec<String>) =
        sqlx::query_as("SELECT id, required FROM release_profiles")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(required, ["1080p", "720p"]);
    let page = signed_in(&app, "GET", "/settings/profiles", &cookie, None).await;
    assert!(
        html::has_text(&page.body, "span", "", "720p") && page.body.contains("not kids"),
        "{}",
        page.body
    );
    let edit = signed_in(
        &app,
        "GET",
        &format!("/settings/profiles/release/{id}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        html::input_value(&edit.body, "excludedTags").as_deref() == Some("kids")
            && html::textarea_value(&edit.body, "required").as_deref() == Some("1080p\n720p"),
        "{}",
        edit.body
    );
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/profiles/release/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/profiles?notice=deleted")
    );
    let missing = signed_in(
        &app,
        "GET",
        &format!("/settings/profiles/release/{id}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn delay_profiles_are_listed_added_moved_and_removed(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/profiles", &cookie, None).await;
    assert!(
        page.body.contains("Prefer Usenet") && page.body.contains("No Delay"),
        "{}",
        page.body
    );

    let form = signed_in(&app, "GET", "/settings/profiles/delay/new", &cookie, None).await;
    assert!(form.body.contains(r#"name="tags""#), "{}", form.body);
    // No tags: refused with the API's message.
    let refused = signed_in(
        &app,
        "POST",
        "/settings/profiles/delay/save",
        &cookie,
        Some("id=0&enableTorrent=on&preferredProtocol=torrent&torrentDelay=60"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused.body.contains("&#39;Tags&#39; must not be empty.")
            || refused.body.contains("'Tags' must not be empty."),
        "{}",
        refused.body
    );
    for tags in ["anime", "kids, docs"] {
        let saved = signed_in(
            &app,
            "POST",
            "/settings/profiles/delay/save",
            &cookie,
            Some(&format!(
                "id=0&enableTorrent=on&preferredProtocol=torrent&torrentDelay=120&tags={tags}"
            )),
        )
        .await;
        assert_eq!(
            saved.location.as_deref(),
            Some("/settings/profiles?notice=saved"),
            "{}",
            saved.body
        );
    }
    let ids: Vec<i32> =
        sqlx::query_scalar("SELECT id FROM delay_profiles WHERE id <> 1 ORDER BY sort_order")
            .fetch_all(&pool)
            .await
            .unwrap();
    let page = signed_in(&app, "GET", "/settings/profiles", &cookie, None).await;
    assert!(
        page.body.contains("Only Torrent") && page.body.contains("2 hours"),
        "{}",
        page.body
    );
    assert!(
        html::has_text(&page.body, "span", "", "kids"),
        "{}",
        page.body
    );

    // The second moves up.
    let moved = signed_in(
        &app,
        "POST",
        &format!("/settings/profiles/delay/{}/up", ids[1]),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(moved.location.as_deref(), Some("/settings/profiles"));
    let order: Vec<i32> =
        sqlx::query_scalar("SELECT id FROM delay_profiles WHERE id <> 1 ORDER BY sort_order")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(order, [ids[1], ids[0]]);

    let edit = signed_in(
        &app,
        "GET",
        &format!("/settings/profiles/delay/{}", ids[1]),
        &cookie,
        None,
    )
    .await;
    assert_eq!(
        html::input_value(&edit.body, "tags").as_deref(),
        Some("kids, docs"),
        "{}",
        edit.body
    );
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/profiles/delay/{}/delete", ids[0]),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/profiles?notice=deleted")
    );
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM delay_profiles")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 2);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_profiles_and_quality_sizes_save_through_the_api(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    // A tab of Profiles (D269).
    let settings = signed_in(&app, "GET", "/settings/profiles", &cookie, None).await;
    assert!(
        html::has_link(&settings.body, "/settings/movies/profiles"),
        "{}",
        settings.body
    );

    let list = signed_in(&app, "GET", "/settings/movies/profiles", &cookie, None).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    assert!(
        html::has_text(&list.body, "h1", "", "Movie Profiles"),
        "{}",
        list.body
    );
    assert!(
        list.body.contains("Ultra-HD"),
        "the movie profiles include Radarr's Ultra-HD: {}",
        list.body
    );
    assert!(
        html::has_link(&list.body, "/settings/movies/profiles/delay/1"),
        "the movies' own delay profiles (D105)"
    );

    let form = signed_in(&app, "GET", "/settings/movies/profiles/4", &cookie, None).await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(
        form.body.contains("Remux-1080p"),
        "the Remux-1080p profile lists its qualities: {}",
        form.body
    );
    assert!(
        !form.body.contains("Preferred</th>"),
        "Radarr's profiles carry no sizes"
    );

    // A new profile: nothing allowed is refused with upstream's messages.
    let refused = signed_in(
        &app,
        "POST",
        "/settings/movies/profiles/save",
        &cookie,
        Some("id=0&name=Remux&cutoff=30"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused
            .body
            .contains("Must contain at least one allowed quality"),
        "{}",
        refused.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/movies/profiles/save",
        &cookie,
        Some("id=0&name=Remux&upgradeAllowed=on&cutoff=31&q30.allowed=on&q31.allowed=on&minUpgradeFormatScore=1"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/movies/profiles?notice=saved"),
        "{}",
        saved.body
    );
    let profiles = api_json(&app, "/api/v3/qualityprofile").await;
    let remux = profiles
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["name"] == "Remux")
        .unwrap();
    assert_eq!(remux["cutoff"], 31);
    assert_eq!(remux["upgradeAllowed"], true);
    let id = remux["id"].as_i64().unwrap();
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/movies/profiles/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/movies/profiles?notice=deleted")
    );

    // Quality titles and sizes.
    let quality = signed_in(&app, "GET", "/settings/movies/quality", &cookie, None).await;
    assert!(
        quality.body.contains("TELESYNC"),
        "the movie quality page lists the movie qualities: {}",
        quality.body
    );
    let definitions = api_json(&app, "/api/v3/qualitydefinition").await;
    let cam = definitions
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["quality"]["name"] == "CAM")
        .unwrap();
    let cam_id = cam["id"].as_i64().unwrap();
    let saved = signed_in(
        &app,
        "POST",
        "/settings/movies/quality",
        &cookie,
        Some(&format!(
            "title.{cam_id}=Camcorder&min.{cam_id}=1&preferred.{cam_id}=20&max.{cam_id}="
        )),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/movies/quality?notice=saved"),
        "{}",
        saved.body
    );
    let definitions = api_json(&app, "/api/v3/qualitydefinition").await;
    let cam = definitions
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == cam_id)
        .unwrap();
    assert_eq!(cam["title"], "Camcorder");
    assert_eq!(cam["preferredSize"], 20.0);
    assert!(cam.get("maxSize").is_none(), "empty is no limit");
    let refused = signed_in(
        &app,
        "POST",
        "/settings/movies/quality",
        &cookie,
        Some(&format!("min.{cam_id}=50&preferred.{cam_id}=20")),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused
            .body
            .contains("&#39;Min Size&#39; must be less than or equal to"),
        "{}",
        refused.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_profiles_and_quality_sizes_save_through_lidarrs_api(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    // Tabs of Profiles and Quality (D269); the metadata profiles from the
    // music's profiles.
    let settings = signed_in(&app, "GET", "/settings/profiles", &cookie, None).await;
    assert!(
        html::has_link(&settings.body, "/settings/music/profiles"),
        "{}",
        settings.body
    );
    let music = signed_in(&app, "GET", "/settings/music/profiles", &cookie, None).await;
    assert!(
        html::has_link(&music.body, "/settings/music/profiles/metadata"),
        "{}",
        music.body
    );
    let quality = signed_in(&app, "GET", "/settings/quality", &cookie, None).await;
    assert!(
        html::has_link(&quality.body, "/settings/music/quality"),
        "{}",
        quality.body
    );

    // Quality profiles: Lidarr's, without delay or release profiles yet.
    let list = signed_in(&app, "GET", "/settings/music/profiles", &cookie, None).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    assert!(
        html::has_text(&list.body, "h1", "", "Music Profiles"),
        "{}",
        list.body
    );
    assert!(
        list.body.contains("Lossless"),
        "the music profiles include Lidarr's Lossless: {}",
        list.body
    );
    assert!(
        html::has_link(&list.body, "/settings/music/profiles/delay/1"),
        "{}",
        list.body
    );
    let form = signed_in(&app, "GET", "/settings/music/profiles/1", &cookie, None).await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(
        form.body.contains("FLAC"),
        "the music profile lists its qualities: {}",
        form.body
    );
    assert!(
        !form.body.contains("Preferred</th>"),
        "sizes are the definitions'"
    );
    assert!(
        !form.body.contains("minUpgradeFormatScore"),
        "Lidarr has none"
    );
    let refused = signed_in(
        &app,
        "POST",
        "/settings/music/profiles/save",
        &cookie,
        Some("id=0&name=Wave&cutoff=13"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused
            .body
            .contains("Must contain at least one allowed quality"),
        "a profile with no allowed quality is refused with a reason: {}",
        refused.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/music/profiles/save",
        &cookie,
        Some("id=0&name=Wave&upgradeAllowed=on&cutoff=13&q13.allowed=on"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/music/profiles?notice=saved"),
        "{}",
        saved.body
    );
    let profiles = api_json(&app, "/api/v1/qualityprofile").await;
    let wave = profiles
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["name"] == "Wave")
        .unwrap();
    assert_eq!(wave["cutoff"], 13);
    let id = wave["id"].as_i64().unwrap();
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/music/profiles/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/music/profiles?notice=deleted")
    );

    // Delay and release profiles: the music library's own.
    let saved = signed_in(&app, "POST", "/settings/music/profiles/delay/save", &cookie,
        Some("id=0&enableTorrent=on&preferredProtocol=torrent&usenetDelay=0&torrentDelay=45&minimumCustomFormatScore=0&tags=vinyl")).await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/music/profiles?notice=saved"),
        "{}",
        saved.body
    );
    let delays = api_json(&app, "/api/v1/delayprofile").await;
    assert_eq!(delays[1]["torrentDelay"], 45);
    assert_eq!(
        api_json(&app, "/api/v3/delayprofile")
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let form = signed_in(
        &app,
        "GET",
        "/settings/music/profiles/release/new",
        &cookie,
        None,
    )
    .await;
    assert_eq!(form.status, StatusCode::OK, "{}", form.body);
    assert!(
        !form.body.contains(r#"name="name""#),
        "Lidarr's have no name"
    );
    assert!(
        form.body.contains("artists with any of these tags"),
        "the release profile form explains its tags: {}",
        form.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/music/profiles/release/save",
        &cookie,
        Some("id=0&enabled=on&required=flac&ignored=mp3&indexerId=0&tags=vinyl"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/music/profiles?notice=saved"),
        "{}",
        saved.body
    );
    let releases = api_json(&app, "/api/v1/releaseprofile").await;
    assert_eq!(releases[0]["required"], json!(["flac"]));
    assert_eq!(releases[0]["tags"], delays[1]["tags"]);
    let release = releases[0]["id"].as_i64().unwrap();
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/music/profiles/release/{release}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/music/profiles?notice=deleted")
    );
    assert_eq!(api_json(&app, "/api/v1/releaseprofile").await, json!([]));

    // Quality titles and sizes, in kilobits a second.
    let quality = signed_in(&app, "GET", "/settings/music/quality", &cookie, None).await;
    assert!(
        quality.body.contains("kilobits a second"),
        "the music quality page gives sizes in kilobits a second: {}",
        quality.body
    );
    assert!(
        !quality.body.contains(r#"max="2000""#),
        "Lidarr sets no bound"
    );
    let definitions = api_json(&app, "/api/v1/qualitydefinition").await;
    let wav = definitions
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["quality"]["name"] == "WAV")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let saved = signed_in(
        &app,
        "POST",
        "/settings/music/quality",
        &cookie,
        Some(&format!(
            "title.{wav}=Wave&min.{wav}=0&preferred.{wav}=1400&max.{wav}=3000"
        )),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/music/quality?notice=saved"),
        "{}",
        saved.body
    );
    let wav = api_json(&app, &format!("/api/v1/qualitydefinition/{wav}")).await;
    assert_eq!(wav["title"], "Wave");
    assert_eq!(wav["maxSize"], 3000.0);

    // Metadata profiles: None is listed, not edited.
    let metadata = api_json(&app, "/api/v1/metadataprofile").await;
    let none = metadata
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["name"] == "None")
        .unwrap()["id"]
        .clone();
    let list = signed_in(
        &app,
        "GET",
        "/settings/music/profiles/metadata",
        &cookie,
        None,
    )
    .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    assert!(
        list.body.contains("Standard"),
        "the metadata profiles include Standard: {}",
        list.body
    );
    assert!(
        !html::has_link(
            &list.body,
            &format!("/settings/music/profiles/metadata/{none}")
        ),
        "{}",
        list.body
    );
    let form = signed_in(
        &app,
        "GET",
        "/settings/music/profiles/metadata/new",
        &cookie,
        None,
    )
    .await;
    assert!(form.body.contains("Audio drama"), "{}", form.body);
    let refused = signed_in(
        &app,
        "POST",
        "/settings/music/profiles/metadata/save",
        &cookie,
        Some("id=0&name=Live"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused
            .body
            .contains("Must have at least one allowed primary type"),
        "a metadata profile with no primary type is refused with a reason: {}",
        refused.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/music/profiles/metadata/save",
        &cookie,
        Some("id=0&name=Live&primary.0=on&secondary.6=on&status.0=on"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/music/profiles/metadata?notice=saved"),
        "{}",
        saved.body
    );
    let metadata = api_json(&app, "/api/v1/metadataprofile").await;
    let live = metadata
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["name"] == "Live")
        .unwrap()["id"]
        .clone();
    let form = signed_in(
        &app,
        "GET",
        &format!("/settings/music/profiles/metadata/{live}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        html::input_value(&form.body, "secondary.6").as_deref() == Some("on")
            && html::checkbox_checked(&form.body, "secondary.6") == Some(true),
        "{}",
        form.body
    );
    assert_ne!(
        html::checkbox_checked(&form.body, "secondary.0"),
        Some(true),
        "{}",
        form.body
    );
    let kept = signed_in(
        &app,
        "POST",
        &format!("/settings/music/profiles/metadata/{none}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(kept.status, StatusCode::BAD_REQUEST);
    assert!(
        kept.body.contains("Metadata profile [None] is in use."),
        "a metadata profile in use is kept, with a reason: {}",
        kept.body
    );
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/music/profiles/metadata/{live}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/music/profiles/metadata?notice=deleted")
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_custom_formats_have_their_own_pages(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    // A tab of Custom Formats (D269).
    let settings = signed_in(&app, "GET", "/settings/customformats", &cookie, None).await;
    assert!(
        html::has_link(&settings.body, "/settings/music/customformats"),
        "{}",
        settings.body
    );
    let page = signed_in(
        &app,
        "GET",
        "/settings/music/customformats/new",
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        html::option(&page.body, "addImplementation", "IndexerFlagSpecification")
            .is_some_and(|choice| !choice.selected),
        "{}",
        page.body
    );
    assert!(
        !html::has_option_value(&page.body, "LanguageSpecification"),
        "Lidarr's four kinds only"
    );
    let saved = signed_in(&app, "POST", "/settings/music/customformats/save", &cookie,
        Some("id=0&name=Scene&conditionCount=1&spec.0.implementation=IndexerFlagSpecification&spec.0.name=Scene&spec.0.field.value=16&intent=save")).await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/music/customformats?notice=saved"),
        "{}",
        saved.body
    );
    let formats = api_json(&app, "/api/v1/customformat").await;
    assert_eq!(formats[0]["specifications"][0]["fields"][0]["value"], 16);
    assert_eq!(api_json(&app, "/api/v3/customformat").await, json!([]));
    let list = signed_in(&app, "GET", "/settings/music/customformats", &cookie, None).await;
    assert!(
        list.body.contains("Music Custom Formats") && list.body.contains("Scene"),
        "the music custom formats list the saved format: {}",
        list.body
    );
    let profile = signed_in(&app, "GET", "/settings/music/profiles/1", &cookie, None).await;
    assert!(profile.body.contains("Score for Scene"), "{}", profile.body);
    let profile = signed_in(&app, "GET", "/settings/movies/profiles/1", &cookie, None).await;
    assert!(
        !profile.body.contains("Score for Scene"),
        "the movie profiles don't score a music format: {}",
        profile.body
    );
    let id = formats[0]["id"].as_i64().unwrap();
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/settings/music/customformats/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some("/settings/music/customformats?notice=deleted")
    );
    assert_eq!(api_json(&app, "/api/v1/customformat").await, json!([]));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_custom_formats_have_their_own_pages(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    // A tab of Custom Formats (D269).
    let settings = signed_in(&app, "GET", "/settings/customformats", &cookie, None).await;
    assert!(
        settings.body.contains("/settings/movies/customformats"),
        "{}",
        settings.body
    );
    let page = signed_in(
        &app,
        "GET",
        "/settings/movies/customformats/new",
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        html::option(&page.body, "addImplementation", "YearSpecification")
            .is_some_and(|choice| !choice.selected)
            && html::option(&page.body, "addImplementation", "EditionSpecification")
                .is_some_and(|choice| !choice.selected),
        "{}",
        page.body
    );
    assert!(
        !html::has_option_value(&page.body, "ReleaseTypeSpecification"),
        "{}",
        page.body
    );

    let added = signed_in(
        &app,
        "POST",
        "/settings/movies/customformats/save",
        &cookie,
        Some("id=0&name=Modern&conditionCount=0&addImplementation=YearSpecification&intent=add"),
    )
    .await;
    assert_eq!(added.status, StatusCode::OK, "{}", added.body);
    assert!(
        added.body.contains(r#"name="spec.0.field.min""#),
        "{}",
        added.body
    );
    let saved = signed_in(&app, "POST", "/settings/movies/customformats/save", &cookie,
        Some("id=0&name=Modern&conditionCount=1&spec.0.implementation=YearSpecification&spec.0.name=Years&spec.0.field.min=2000&spec.0.field.max=2030&intent=save")).await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/movies/customformats?notice=saved"),
        "{}",
        saved.body
    );
    let formats = api_json(&app, "/api/v3/customformat").await;
    assert_eq!(formats[0]["specifications"][0]["fields"][1]["value"], 2030);
    assert_eq!(api_json(&app, "/api/v5/customformat").await, json!([]));
    let list = signed_in(&app, "GET", "/settings/movies/customformats", &cookie, None).await;
    assert!(
        list.body.contains("Movie Custom Formats") && list.body.contains("Modern"),
        "{}",
        list.body
    );

    // The movie profiles score it; the series profiles don't see it.
    let profile = signed_in(&app, "GET", "/settings/movies/profiles/1", &cookie, None).await;
    assert!(
        profile.body.contains("Score for Modern"),
        "{}",
        profile.body
    );
    let profile = signed_in(&app, "GET", "/settings/profiles/1", &cookie, None).await;
    assert!(
        !profile.body.contains("Score for Modern"),
        "the series profiles don't score a movie format: {}",
        profile.body
    );

    let id = formats[0]["id"].as_i64().unwrap();
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/settings/movies/customformats/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some("/settings/movies/customformats?notice=deleted"),
        "{} {}",
        deleted.status,
        deleted.body
    );
    assert_eq!(api_json(&app, "/api/v3/customformat").await, json!([]));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_delay_and_release_profiles_have_their_own_forms(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/movies/profiles", &cookie, None).await;
    assert!(
        page.body.contains("/settings/movies/profiles/delay/1")
            && page.body.contains("/settings/movies/profiles/release/new"),
        "{}",
        page.body
    );

    let saved = signed_in(&app, "POST", "/settings/movies/profiles/delay/save", &cookie,
        Some("id=0&enableUsenet=on&preferredProtocol=usenet&usenetDelay=90&torrentDelay=0&minimumCustomFormatScore=0&tags=kids")).await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/movies/profiles?notice=saved"),
        "{}",
        saved.body
    );
    let delays = api_json(&app, "/api/v3/delayprofile").await;
    assert_eq!(delays.as_array().unwrap().len(), 2);
    assert_eq!(delays[1]["usenetDelay"], 90);
    assert_eq!(
        api_json(&app, "/api/v5/delayprofile")
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let form = signed_in(
        &app,
        "GET",
        "/settings/movies/profiles/release/new",
        &cookie,
        None,
    )
    .await;
    assert!(
        form.body.contains(r#"name="indexerId""#) && !form.body.contains("airDateRestriction"),
        "{}",
        form.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/movies/profiles/release/save",
        &cookie,
        Some("id=0&name=No+cams&enabled=on&required=&ignored=cam%0Ats&indexerId=0&tags=kids"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/movies/profiles?notice=saved"),
        "{}",
        saved.body
    );
    let releases = api_json(&app, "/api/v3/releaseprofile").await;
    assert_eq!(releases[0]["ignored"], json!(["cam", "ts"]));
    assert_eq!(releases[0]["tags"], delays[1]["tags"]);
    let page = signed_in(&app, "GET", "/settings/movies/profiles", &cookie, None).await;
    assert!(page.body.contains("No cams"), "{}", page.body);

    let id = releases[0]["id"].as_i64().unwrap();
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/settings/movies/profiles/release/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some("/settings/movies/profiles?notice=deleted")
    );
    assert_eq!(api_json(&app, "/api/v3/releaseprofile").await, json!([]));
}
