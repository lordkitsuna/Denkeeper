//! Providers shared by the libraries (D129 to D131): connections,
//! indexers, and remote path mappings.

use axum::Router;
use axum::http::StatusCode;
use denkeeper_db::sqlx::PgPool;
use denkeeper_fakes::webhook::FakeReceiver;
use denkeeper_test_support::html;
use denkeeper_test_support::page::sign_in;
use serde_json::{Value, json};

use crate::{api_json, app, setup, signed_in};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn connections_are_added_through_the_connect_page(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let receiver = FakeReceiver::start().await;

    let page = signed_in(&app, "GET", "/settings/connect", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains("Add Connection") && page.body.contains("Webhook"),
        "the connections page offers to add a webhook: {}",
        page.body
    );
    assert!(
        html::has_link(&page.body, "/settings/connect"),
        "in the sidebar"
    );

    let form = signed_in(
        &app,
        "GET",
        "/settings/connect/new?implementation=Webhook",
        &cookie,
        None,
    )
    .await;
    assert!(
        form.body.contains("On Grab")
            && form.body.contains("Include Health Warnings")
            && html::textarea_value(&form.body, "field.headers").is_some()
            && !form.body.contains(r#"name="priority""#),
        "{}",
        form.body
    );
    // A secret is a new password to the browser: "off" doesn't stop it
    // filling in the saved Denkeeper sign-in, which the save would store.
    assert!(
        form.body
            .contains(r#"name="field.password" value="" autocomplete="new-password""#),
        "{}",
        form.body
    );

    let url = form_urlencoded::byte_serialize(receiver.url("/hook").as_bytes()).collect::<String>();
    let posted = format!(
        "id=0&implementation=Webhook&intent=save&name=Hook&onGrab=on&onHealthIssue=on\
         &field.url={url}&field.method=2&field.username=&field.password=secret\
         &field.headers=X-Token%3A+abc"
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/connect/save",
        &cookie,
        Some(&posted),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/connect?notice=saved"),
        "{}",
        saved.body
    );
    let received = receiver.received();
    assert_eq!(received.len(), 1, "saving sends the test");
    assert_eq!(received[0].method, "PUT");
    assert_eq!(received[0].headers["x-token"], "abc");

    let listed = api_json(&app, "/api/v5/connection").await;
    let hook = &listed[0];
    assert_eq!(
        (hook["onGrab"].clone(), hook["onDownload"].clone()),
        (json!(true), json!(false))
    );
    assert_eq!(hook["onHealthIssue"], true);
    let page = signed_in(&app, "GET", "/settings/connect", &cookie, None).await;
    assert!(
        page.body.contains("On Grab") && page.body.contains(">Hook<"),
        "{}",
        page.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_connection_is_kept_for_both_libraries_from_one_form(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let receiver = FakeReceiver::start().await;
    let url = form_urlencoded::byte_serialize(receiver.url("/hook").as_bytes()).collect::<String>();
    let form = |id: i64, other: bool| {
        format!(
            "id={id}&implementation=Webhook&library=series&intent=save&name=Hook&onGrab=on\
             &field.url={url}&field.method=1&field.username=&field.password=secret\
             &field.headers={}",
            if other { "&copy.movies=on" } else { "" }
        )
    };

    // Ticking Movies adds the movies' copy, linked, with the secret as stored.
    let saved = signed_in(
        &app,
        "POST",
        "/settings/connect/save",
        &cookie,
        Some(&form(0, true)),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/connect?notice=saved"),
        "{}",
        saved.body
    );
    let shows = api_json(&app, "/api/v5/connection").await;
    let movies = api_json(&app, "/api/v3/notification").await;
    assert_eq!(
        (shows[0]["name"].clone(), movies[0]["name"].clone()),
        (json!("Hook"), json!("Hook"))
    );
    assert_eq!(movies[0]["onGrab"], true);
    let (show_id, movie_id) = (
        shows[0]["id"].as_i64().unwrap(),
        movies[0]["id"].as_i64().unwrap(),
    );
    let stored = denkeeper_db::connections::connection(
        &pool,
        denkeeper_profiles::Library::Movies,
        i32::try_from(movie_id).unwrap(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(stored.definition.settings["password"], "secret");

    // Listed once, with both libraries; each copy's form links the other.
    let page = signed_in(&app, "GET", "/settings/connect", &cookie, None).await;
    assert_eq!(page.body.matches(">Hook<").count(), 1, "{}", page.body);
    assert!(
        html::has_text(&page.body, "span", "badge", "Movies"),
        "{}",
        page.body
    );
    let movie_form = signed_in(
        &app,
        "GET",
        &format!("/settings/connect/{movie_id}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        movie_form.body.contains("On Movie Added")
            && html::has_link(&movie_form.body, &format!("/settings/connect/{show_id}"))
            && movie_form.body.contains(r#"value="movies""#),
        "{}",
        movie_form.body
    );

    // Unticking removes the movies' copy the form showed as linked;
    // deleting the entry removes both.
    let show_form = signed_in(
        &app,
        "GET",
        &format!("/settings/connect/{show_id}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(
        html::input_value(&show_form.body, "linked.movies"),
        Some(movie_id.to_string()),
        "the form names the movies' copy it shows: {}",
        show_form.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/connect/save",
        &cookie,
        Some(&format!(
            "{}&linked.movies={movie_id}",
            form(show_id, false)
        )),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/connect?notice=saved"),
        "{}",
        saved.body
    );
    assert_eq!(api_json(&app, "/api/v3/notification").await, json!([]));
    signed_in(
        &app,
        "POST",
        "/settings/connect/save",
        &cookie,
        Some(&form(show_id, true)),
    )
    .await;
    assert_eq!(
        api_json(&app, "/api/v3/notification")
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/settings/connect/{show_id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some("/settings/connect?notice=deleted"),
        "{} {}",
        deleted.status,
        deleted.body
    );
    assert_eq!(api_json(&app, "/api/v5/connection").await, json!([]));
    assert_eq!(api_json(&app, "/api/v3/notification").await, json!([]));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_indexer_is_kept_for_all_three_libraries_from_one_form(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    // No switch is on, so saving doesn't test it.
    let form = |id: i64, library: &str, copies: &[&str]| {
        let mut body = format!(
            "id={id}&implementation=Torznab&library={library}&intent=save&name=Tracker\
             &priority=25&downloadClientId=0&field.baseUrl=http%3A%2F%2F127.0.0.1%3A1%2F7%2F\
             &field.apiPath=%2Fapi&field.apiKey=secret&field.categories=3000%2C+3010"
        );
        for copy in copies {
            body.push_str(&format!("&copy.{copy}=on"));
        }
        body
    };

    // Saved for the music with both other boxes ticked: three copies,
    // linked, each with its library's categories.
    let saved = signed_in(
        &app,
        "POST",
        "/settings/indexers/save",
        &cookie,
        Some(&form(0, "music", &["series", "movies"])),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/indexers?notice=saved"),
        "{}",
        saved.body
    );
    let music = api_json(&app, "/api/v1/indexer").await;
    let shows = api_json(&app, "/api/v5/indexer").await;
    let movies = api_json(&app, "/api/v3/indexer").await;
    let categories = |resource: &Value| {
        resource["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|field| field["name"] == "categories")
            .unwrap()["value"]
            .clone()
    };
    assert_eq!(categories(&music[0]), json!([3000, 3010]));
    assert_eq!(categories(&shows[0]), json!([5030, 5040]));
    assert_eq!(categories(&movies[0])[0], 2000);
    let music_id = music[0]["id"].as_i64().unwrap();
    let show_id = shows[0]["id"].as_i64().unwrap();
    let stored = denkeeper_db::indexers::indexer(
        &pool,
        denkeeper_profiles::Library::Series,
        i32::try_from(show_id).unwrap(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(stored.definition.settings["apiKey"], "secret");

    // A bare add link, with no implementation, goes back to the list.
    let bare = signed_in(&app, "GET", "/settings/indexers/new", &cookie, None).await;
    assert_eq!(bare.location.as_deref(), Some("/settings/indexers"));
    // Listed once with three libraries; Add offers each library; the
    // music copy's form ticks and links the other two.
    let page = signed_in(&app, "GET", "/settings/indexers", &cookie, None).await;
    assert_eq!(page.body.matches(">Tracker<").count(), 1, "{}", page.body);
    assert!(
        html::has_text(&page.body, "span", "badge", "Music")
            && page.body.contains("library=music\">Music</a>"),
        "{}",
        page.body
    );
    let music_form = signed_in(
        &app,
        "GET",
        &format!("/settings/indexers/{music_id}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        ["copy.series", "copy.movies"].iter().all(|name| {
            html::input_value(&music_form.body, name).as_deref() == Some("on")
                && html::checkbox_checked(&music_form.body, name) == Some(true)
        }) && html::has_link(&music_form.body, &format!("/settings/indexers/{show_id}"))
            && music_form.body.contains("Early Download Limit"),
        "{}",
        music_form.body
    );

    // Unticking Movies on the music's form removes only the movies' copy.
    let mut shown = String::new();
    for name in ["linked.series", "linked.movies"] {
        let id = html::input_value(&music_form.body, name)
            .unwrap_or_else(|| panic!("the form names its {name} copy: {}", music_form.body));
        shown.push_str(&format!("&{name}={id}"));
    }
    let saved = signed_in(
        &app,
        "POST",
        "/settings/indexers/save",
        &cookie,
        Some(&format!("{}{shown}", form(music_id, "music", &["series"]))),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/indexers?notice=saved"),
        "{}",
        saved.body
    );
    assert_eq!(api_json(&app, "/api/v3/indexer").await, json!([]));
    assert_eq!(
        api_json(&app, "/api/v5/indexer")
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Deleting the entry removes every copy.
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/settings/indexers/{music_id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some("/settings/indexers?notice=deleted"),
        "{} {}",
        deleted.status,
        deleted.body
    );
    assert_eq!(api_json(&app, "/api/v5/indexer").await, json!([]));
    assert_eq!(api_json(&app, "/api/v1/indexer").await, json!([]));
}

/// How many resources `path` lists.
async fn count(app: &Router, path: &str) -> usize {
    api_json(app, path).await.as_array().map_or(0, Vec::len)
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn unticking_removes_only_a_copy_the_form_showed(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    // No switch is on, so saving doesn't test it.
    let form = |id: i64, library: &str| {
        format!(
            "id={id}&implementation=Torznab&library={library}&intent=save&name=Tracker\
             &priority=25&downloadClientId=0&field.baseUrl=http%3A%2F%2F127.0.0.1%3A1%2F7%2F\
             &field.apiPath=%2Fapi&field.apiKey=secret&field.categories=3000%2C+3010"
        )
    };
    let save = "/settings/indexers/save";

    // The movies have the tracker, on its own.
    let saved = signed_in(&app, "POST", save, &cookie, Some(&form(0, "movies"))).await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/indexers?notice=saved"),
        "{}",
        saved.body
    );
    let movie_id = api_json(&app, "/api/v3/indexer").await[0]["id"]
        .as_i64()
        .unwrap();

    // A new form for the shows shows no copy elsewhere, so it names none.
    let new_form = signed_in(
        &app,
        "GET",
        "/settings/indexers/new?implementation=Torznab",
        &cookie,
        None,
    )
    .await;
    assert_eq!(
        (
            html::checkbox_checked(&new_form.body, "copy.movies"),
            html::input_value(&new_form.body, "linked.movies"),
        ),
        (Some(false), None),
        "{}",
        new_form.body
    );

    // Saved with Movies unticked: the API links the new copy to the movies'
    // (same name and connection settings, D129), and that copy stays.
    let saved = signed_in(&app, "POST", save, &cookie, Some(&form(0, "series"))).await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/indexers?notice=savedlinked"),
        "{}",
        saved.body
    );
    assert_eq!(
        count(&app, "/api/v3/indexer").await,
        1,
        "the movies' existing copy is kept"
    );
    let listed = signed_in(
        &app,
        "GET",
        "/settings/indexers?notice=savedlinked",
        &cookie,
        None,
    )
    .await;
    assert!(
        listed.body.contains("is linked to it now and was kept"),
        "the list says so: {}",
        listed.body
    );
    let show_id = api_json(&app, "/api/v5/indexer").await[0]["id"]
        .as_i64()
        .unwrap();
    let show_form = signed_in(
        &app,
        "GET",
        &format!("/settings/indexers/{show_id}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(
        (
            html::checkbox_checked(&show_form.body, "copy.movies"),
            html::input_value(&show_form.body, "linked.movies"),
            html::input_value(&show_form.body, "linked.music"),
        ),
        (Some(true), Some(movie_id.to_string()), None),
        "the shows' form shows the movies' copy, linked: {}",
        show_form.body
    );

    // A form rendered before a copy was linked doesn't remove it either:
    // the music's copy, added after the shows' form above, stays when that
    // form is saved as it was rendered.
    let saved = signed_in(&app, "POST", save, &cookie, Some(&form(0, "music"))).await;
    assert!(
        saved.location.is_some(),
        "the music's copy is added: {}",
        saved.body
    );
    assert_eq!(count(&app, "/api/v1/indexer").await, 1);
    let as_rendered = format!(
        "{}&copy.movies=on&linked.movies={movie_id}",
        form(show_id, "series")
    );
    let saved = signed_in(&app, "POST", save, &cookie, Some(&as_rendered)).await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/indexers?notice=savedlinked"),
        "{}",
        saved.body
    );
    assert_eq!(
        (
            count(&app, "/api/v3/indexer").await,
            count(&app, "/api/v1/indexer").await
        ),
        (1, 1),
        "neither copy goes: the music's was never shown on that form"
    );

    // Unticking a copy the form showed still removes it (D132).
    let unticked = format!("{}&linked.movies={movie_id}", form(show_id, "series"));
    let saved = signed_in(&app, "POST", save, &cookie, Some(&unticked)).await;
    assert!(saved.location.is_some(), "saved: {}", saved.body);
    assert_eq!(
        count(&app, "/api/v3/indexer").await,
        0,
        "the shown copy goes"
    );
    assert_eq!(
        count(&app, "/api/v1/indexer").await,
        1,
        "the unshown one stays"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn remote_path_mappings_are_added_and_removed(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/downloadclients", &cookie, None).await;
    assert!(page.body.contains("No mappings."), "{}", page.body);
    let form = signed_in(
        &app,
        "GET",
        "/settings/downloadclients/remotepath/new",
        &cookie,
        None,
    )
    .await;
    assert!(form.body.contains(r#"name="remotePath""#), "{}", form.body);
    let refused = signed_in(
        &app,
        "POST",
        "/settings/downloadclients/remotepath/save",
        &cookie,
        Some("id=0&host=seedbox&remotePath=%2Fdownloads&localPath=%2Fno%2Fsuch"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(refused.body.contains("does not exist"), "{}", refused.body);
    let folder = tempfile::tempdir().unwrap();
    let local = folder.path().to_str().unwrap();
    let saved = signed_in(
        &app,
        "POST",
        "/settings/downloadclients/remotepath/save",
        &cookie,
        Some(&format!(
            "id=0&host=seedbox&remotePath=%2Fdownloads&localPath={}",
            local.replace('/', "%2F")
        )),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/downloadclients?notice=saved"),
        "{}",
        saved.body
    );
    let page = signed_in(&app, "GET", "/settings/downloadclients", &cookie, None).await;
    assert!(page.body.contains("/downloads/"), "{}", page.body);
    let id: i32 = sqlx::query_scalar("SELECT id FROM remote_path_mappings")
        .fetch_one(&pool)
        .await
        .unwrap();
    let edit = signed_in(
        &app,
        "GET",
        &format!("/settings/downloadclients/remotepath/{id}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(
        html::input_value(&edit.body, "host").as_deref(),
        Some("seedbox"),
        "{}",
        edit.body
    );
    // A delete the API refuses says so, not "Removed.".
    for statement in [
        "CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN RAISE EXCEPTION 'refused for the test'; END $$",
        "CREATE TRIGGER refuse BEFORE DELETE ON remote_path_mappings \
         FOR EACH ROW EXECUTE FUNCTION refuse()",
    ] {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }
    let refused = signed_in(
        &app,
        "POST",
        &format!("/settings/downloadclients/remotepath/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(refused.location, None, "not sent on to the notice");
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM remote_path_mappings")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(kept, 1, "still there");
    sqlx::query("DROP TRIGGER refuse ON remote_path_mappings")
        .execute(&pool)
        .await
        .unwrap();
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/downloadclients/remotepath/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/downloadclients?notice=deleted")
    );
}
