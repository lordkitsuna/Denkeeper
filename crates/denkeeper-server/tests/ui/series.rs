//! The series pages: the index, its views, filters, columns and select
//! mode, a series added, viewed, edited and deleted, organizing, and
//! Library Import's series.

use axum::http::StatusCode;
use denkeeper_db::sqlx::PgPool;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_test_support::fixtures::{SHOW, tmdb_client};
use denkeeper_test_support::html;
use denkeeper_test_support::page::{Call, send, sign_in};
use serde_json::json;

use crate::{add_series, api_json, api_post, app, app_with_tmdb, serve_show, setup, signed_in};

/// Whether the checkbox labelled `label` (select mode's box for one
/// series) is checked.
fn box_checked(body: &str, label: &str) -> bool {
    html::elements(body, "input")
        .iter()
        .any(|input| input.attribute("aria-label") == Some(label) && input.has_attribute("checked"))
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn organize_shows_the_renames_and_queues_them(pool: PgPool) {
    setup(&pool).await;
    add_series(&pool, "Kim Possible", true).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let details = signed_in(&app, "GET", "/series/kim-possible", &cookie, None).await;
    assert!(
        html::has_link(&details.body, "/series/kim-possible/organize"),
        "{}",
        details.body
    );
    let page = signed_in(&app, "GET", "/series/kim-possible/organize", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("Renaming is off") && page.body.contains("already named"),
        "{}",
        page.body
    );
    let queued = signed_in(
        &app,
        "POST",
        "/series/kim-possible/organize",
        &cookie,
        Some("files=4&files=5"),
    )
    .await;
    assert_eq!(
        queued.location.as_deref(),
        Some("/series/kim-possible?notice=RenameFiles"),
        "{}",
        queued.body
    );
    let body: serde_json::Value =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'RenameFiles'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(body["files"], serde_json::json!([4, 5]), "{body}");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_series_index_lists_and_searches(pool: PgPool) {
    setup(&pool).await;
    add_series(&pool, "Zebra <Show>", true).await;
    add_series(&pool, "Alpha & Omega", false).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let mut call = Call::get("/series");
    call.cookie = Some(&cookie);
    let page = send(&app, call).await;
    let alpha = page.body.find("Alpha &#38; Omega").expect("escaped title");
    let zebra = page
        .body
        .find("Zebra &#60;Show&#62;")
        .expect("escaped title");
    assert!(alpha < zebra, "by sort title");
    assert!(
        page.body.contains(r#"class="unmonitored""#),
        "an unmonitored series is marked as such: {}",
        page.body
    );
    assert!(
        html::has_text(&page.body, "td", "hide-small", "Any"),
        "profile name: {}",
        page.body
    );

    let mut call = Call::get("/series?q=ZEBRA");
    call.cookie = Some(&cookie);
    let page = send(&app, call).await;
    assert!(
        page.body.contains("Zebra"),
        "the search finds Zebra whatever the case: {}",
        page.body
    );
    assert!(
        !page.body.contains("Alpha &#38; Omega"),
        "the search leaves out the series that don't match: {}",
        page.body
    );
    assert_eq!(
        html::input_value(&page.body, "q").as_deref(),
        Some("ZEBRA"),
        "the search box keeps the term"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_series_index_views_filters_and_sorts(pool: PgPool) {
    setup(&pool).await;
    add_series(&pool, "Zebra Show", true).await;
    add_series(&pool, "Alpha Show", false).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let get = |uri: &'static str, cookie: String| {
        let app = app.clone();
        async move { signed_in(&app, "GET", uri, &cookie, None).await }
    };

    let page = get("/series?filter=unmonitored", cookie.clone()).await;
    assert!(
        page.body.contains("Alpha Show") && !page.body.contains("Zebra Show"),
        "the unmonitored filter lists only the unmonitored series: {}",
        page.body
    );
    assert!(
        page.body.contains("Filter: Unmonitored Only"),
        "the page names the active filter: {}",
        page.body
    );
    let page = get("/series?filter=monitored", cookie.clone()).await;
    assert!(
        page.body.contains("Zebra Show") && !page.body.contains("Alpha Show"),
        "the monitored filter lists only the monitored series: {}",
        page.body
    );
    assert_eq!(
        html::description(&page.body, "Series").as_deref(),
        Some("1"),
        "the footer counts what is shown: {}",
        page.body
    );

    let page = get("/series?sort=sortTitle&dir=desc", cookie.clone()).await;
    assert!(
        page.body.find("Zebra Show").unwrap() < page.body.find("Alpha Show").unwrap(),
        "descending"
    );
    assert!(
        page.body.contains("▼"),
        "the sorted column shows its direction"
    );

    // Choosing a view keeps it (all four options) for the next visit.
    let page = get("/series?view=posters", cookie.clone()).await;
    assert!(page.body.contains("poster-card"), "{}", page.body);
    let kept = page
        .set_cookie
        .iter()
        .find(|value| value.starts_with("denkeeper-series-index="))
        .expect("the choice is kept")
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    assert_eq!(
        kept,
        "denkeeper-series-index=view=posters&filter=all&sort=sortTitle&dir=asc"
    );
    let page = get("/series", format!("{cookie}; {kept}")).await;
    assert!(page.body.contains("poster-card"), "the kept view");
    assert!(page.set_cookie.is_empty(), "nothing new to keep");
    let page = get("/series?view=overview", cookie.clone()).await;
    assert!(
        page.body.contains("overview-item"),
        "the overview view lists the series as overview items: {}",
        page.body
    );
    let page = get("/series?view=nonsense", cookie.clone()).await;
    assert!(
        page.body.contains(r#"id="series-table""#),
        "unknown views fall back"
    );

    for (name, notice) in [
        ("RssSync", "RSS sync queued."),
        ("RefreshSeries", "Update of every series queued."),
    ] {
        let reply = signed_in(
            &app,
            "POST",
            "/series/command",
            &cookie,
            Some(&format!("name={name}")),
        )
        .await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
        let back = reply.location.unwrap();
        assert_eq!(back, format!("/series?notice={name}"));
        let page = signed_in(&app, "GET", &back, &cookie, None).await;
        assert!(page.body.contains(notice), "{name}");
    }
    let commands = api_json(&app, "/api/v5/command").await;
    for name in ["RssSync", "RefreshSeries"] {
        assert!(
            commands
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["name"] == name),
            "{name} queued: {commands}"
        );
    }
    let reply = signed_in(&app, "POST", "/series/command", &cookie, Some("name=Nope")).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_series_table_columns_can_be_chosen(pool: PgPool) {
    setup(&pool).await;
    add_series(&pool, "Zebra Show", true).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let head = |body: &str| {
        let start = body.find("<thead>").expect("a table");
        body[start..body[start..].find("</thead>").unwrap() + start].to_owned()
    };
    let page = signed_in(&app, "GET", "/series", &cookie, None).await;
    let columns = head(&page.body);
    assert!(
        columns.contains("Size on Disk") && !columns.contains("Path"),
        "the default columns show size on disk but not the path: {columns}"
    );
    assert_eq!(
        html::choice_checked(&page.body, "col", "path"),
        Some(false),
        "offered, off"
    );

    let form =
        "options=view%3Dtable%26filter%3Dmonitored%26sort%3Dyear%26dir%3Ddesc&col=path&col=network";
    let reply = signed_in(&app, "POST", "/series/columns", &cookie, Some(form)).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    let back = reply.location.unwrap();
    assert_eq!(
        back, "/series?view=table&filter=monitored&sort=year&dir=desc&cols=network,path",
        "the other options kept"
    );
    let page = signed_in(&app, "GET", &back, &cookie, None).await;
    let columns = head(&page.body);
    assert!(
        html::has_text(&columns, "a", "", "Path"),
        "a sortable header: {columns}"
    );
    assert!(
        html::has_cell(&page.body, "/tv/Zebra Show"),
        "{}",
        page.body
    );
    assert!(!columns.contains("Size on Disk"), "turned off");
    assert!(
        page.set_cookie
            .iter()
            .any(|value| value.contains("cols=network,path")),
        "kept for next time"
    );

    // None at all leaves the title.
    let reply = signed_in(
        &app,
        "POST",
        "/series/columns",
        &cookie,
        Some("options=view%3Dtable"),
    )
    .await;
    let back = reply.location.unwrap();
    assert!(back.ends_with("&cols="), "{back}");
    let page = signed_in(&app, "GET", &back, &cookie, None).await;
    assert!(
        page.body.contains("Zebra Show") && !head(&page.body).contains("Network"),
        "with no columns chosen the table still lists the series, without the network: {}",
        page.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn select_mode_edits_tags_monitors_renames_and_deletes(pool: PgPool) {
    setup(&pool).await;
    add_series(&pool, "Zebra Show", true).await;
    add_series(&pool, "Alpha Show", true).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let all = api_json(&app, "/api/v5/series").await;
    let id_of = |title: &str| {
        all.as_array()
            .unwrap()
            .iter()
            .find(|s| s["title"] == title)
            .unwrap()["id"]
            .as_i64()
            .unwrap()
    };
    let (zebra, alpha) = (id_of("Zebra Show"), id_of("Alpha Show"));
    let post = |uri: &'static str, form: String| {
        let app = app.clone();
        let cookie = cookie.clone();
        async move { signed_in(&app, "POST", uri, &cookie, Some(&form)).await }
    };

    let page = signed_in(&app, "GET", "/series?select=1", &cookie, None).await;
    assert!(
        html::input_values(&page.body, "ids").contains(&zebra.to_string()),
        "{}",
        page.body
    );
    assert!(
        page.body.contains(r#"id="series-select""#)
            && !box_checked(&page.body, "Select Zebra Show"),
        "select mode's form, nothing picked: {}",
        page.body
    );
    let page = signed_in(
        &app,
        "GET",
        "/series?select=1&all=1&view=posters",
        &cookie,
        None,
    )
    .await;
    assert!(
        html::elements(&page.body, "label")
            .iter()
            .any(|label| label.has_classes("poster-card"))
            && box_checked(&page.body, "Select Zebra Show"),
        "posters to pick, all picked: {}",
        page.body
    );
    assert!(
        !page.set_cookie.iter().any(|c| c.contains("select")),
        "select mode isn't remembered"
    );

    let reloaded = signed_in(&app, "GET", "/series/select", &cookie, None).await;
    assert_eq!(reloaded.location.as_deref(), Some("/series?select=1"));
    let reply = post("/series/select", "action=edit".to_owned()).await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/series?select=1&notice=noneSelected")
    );
    let page = post(
        "/series/select",
        format!("action=edit&ids={zebra}&ids={alpha}"),
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("Edit Selected Series") && page.body.contains("Alpha Show"),
        "the bulk edit form lists the selected series: {}",
        page.body
    );

    let reply = post(
        "/series/select/apply",
        format!(
            "action=edit&ids={zebra}&ids={alpha}&monitored=false&qualityProfileId=&seriesType=anime"
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(
        reply.location.as_deref(),
        Some("/series?select=1&notice=edited")
    );
    let series = api_json(&app, &format!("/api/v5/series/{zebra}")).await;
    assert_eq!(series["monitored"], false);
    assert_eq!(series["seriesType"], "anime");

    let reply = post(
        "/series/select/apply",
        format!("action=tags&ids={alpha}&tags=anime%2C+4k&applyTags=add"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/series?select=1&notice=tagged")
    );
    let series = api_json(&app, &format!("/api/v5/series/{alpha}")).await;
    assert_eq!(series["tags"].as_array().unwrap().len(), 2, "{series}");
    let reply = post(
        "/series/select/apply",
        format!("action=tags&ids={alpha}&tags=4k%2C+nope&applyTags=remove"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/series?select=1&notice=tagged")
    );
    let series = api_json(&app, &format!("/api/v5/series/{alpha}")).await;
    assert_eq!(
        series["tags"].as_array().unwrap().len(),
        1,
        "4k removed: {series}"
    );
    let tags = api_json(&app, "/api/v5/tag").await;
    assert_eq!(
        tags.as_array().unwrap().len(),
        2,
        "removing made no tag: {tags}"
    );

    let reply = post(
        "/series/select/apply",
        format!("action=monitoring&ids={alpha}&monitor=none"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/series?select=1&notice=monitoring")
    );
    assert_eq!(
        api_json(&app, &format!("/api/v5/series/{alpha}")).await["monitored"],
        false
    );

    let preview = post(
        "/series/select",
        format!("action=rename&ids={zebra}&ids={alpha}"),
    )
    .await;
    assert!(
        preview.body.contains("nothing to rename"),
        "no files yet (D191): {}",
        preview.body
    );
    let reply = post(
        "/series/select/apply",
        format!("action=rename&ids={zebra}&ids={alpha}"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/series?select=1&notice=renaming"),
        "{}",
        reply.body
    );
    let commands = api_json(&app, "/api/v5/command").await;
    let rename = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "RenameSeries")
        .expect("queued");
    assert_eq!(rename["body"]["seriesIds"], json!([zebra, alpha]));

    let reply = post("/series/select/apply", format!("action=delete&ids={zebra}")).await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/series?select=1&notice=deleted")
    );
    let left = api_json(&app, "/api/v5/series").await;
    assert_eq!(left.as_array().unwrap().len(), 1);
    assert_eq!(left[0]["title"], "Alpha Show");
    let page = signed_in(
        &app,
        "GET",
        "/series?select=1&notice=deleted",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("Selected series deleted."),
        "the page confirms the deletion: {}",
        page.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn series_custom_filters_are_built_and_applied(pool: PgPool) {
    setup(&pool).await;
    add_series(&pool, "Zebra Show", true).await;
    add_series(&pool, "Alpha Show", false).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let page = signed_in(&app, "GET", "/series/filters", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("No custom filters yet"),
        "the filters page says none are saved yet: {}",
        page.body
    );
    let page = signed_in(&app, "GET", "/series/filters/new", &cookie, None).await;
    assert!(page.body.contains(r#"name="key_0""#), "{}", page.body);

    // Add Row keeps what was typed and adds a row.
    let form = "id=0&label=Zebras&key_0=title&type_0=contains&value_0=zebra&key_1=&type_1=equal&value_1=&action=add";
    let page = signed_in(&app, "POST", "/series/filters/save", &cookie, Some(form)).await;
    assert!(
        page.body.contains(r#"name="key_1""#) && page.body.contains(r#"value="zebra""#),
        "Add Row keeps the typed row and adds an empty one: {}",
        page.body
    );

    // A type the field can't use is refused.
    let form = "id=0&label=Bad&key_0=title&type_0=greaterThan&value_0=x&action=save";
    let page = signed_in(&app, "POST", "/series/filters/save", &cookie, Some(form)).await;
    assert_eq!(page.status, StatusCode::BAD_REQUEST);
    assert!(page.body.contains("Title can&#39;t use"), "{}", page.body);

    let form = "id=0&label=Zebras&key_0=title&type_0=contains&value_0=zebra&key_1=monitored&type_1=equal&value_1=true&key_2=&type_2=equal&value_2=&action=save";
    let reply = signed_in(&app, "POST", "/series/filters/save", &cookie, Some(form)).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let shown = reply.location.unwrap();
    let saved = api_json(&app, "/api/v5/customfilter").await;
    let id = saved[0]["id"].as_i64().unwrap();
    assert_eq!(shown, format!("/series?filter={id}"));
    assert_eq!(
        saved[0]["filters"],
        json!([
            {"key": "title", "value": ["zebra"], "type": "contains"},
            {"key": "monitored", "value": [true], "type": "equal"}
        ])
    );
    let page = signed_in(&app, "GET", &shown, &cookie, None).await;
    assert!(
        page.body.contains("Zebra Show") && !page.body.contains("Alpha Show"),
        "the saved filter lists only the series that match: {}",
        page.body
    );
    assert!(page.body.contains("Filter: Zebras"), "its label");

    let page = signed_in(&app, "GET", "/series/filters", &cookie, None).await;
    assert!(page.body.contains("Title contains zebra"), "{}", page.body);
    let page = signed_in(&app, "GET", &format!("/series/filters/{id}"), &cookie, None).await;
    assert!(page.body.contains(r#"value="true""#), "the rows read back");

    let reply = signed_in(
        &app,
        "POST",
        &format!("/series/filters/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(api_json(&app, "/api/v5/customfilter").await, json!([]));
    let page = signed_in(&app, "GET", &shown, &cookie, None).await;
    assert!(
        page.body.contains("Alpha Show") && page.body.contains("Filter: All"),
        "a deleted filter falls back to all"
    );

    // OR (D189): (title contains zebra and monitored) or title contains
    // alpha keeps both; rows after an "or" carry its group.
    let form = "id=0&label=Either&key_0=title&type_0=contains&value_0=zebra\
                &join_1=and&key_1=monitored&type_1=equal&value_1=true\
                &join_2=or&key_2=title&type_2=contains&value_2=alpha\
                &join_3=and&key_3=&type_3=equal&value_3=&action=save";
    let reply = signed_in(&app, "POST", "/series/filters/save", &cookie, Some(form)).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let saved = api_json(&app, "/api/v5/customfilter").await;
    assert_eq!(
        saved[0]["filters"],
        json!([
            {"key": "title", "value": ["zebra"], "type": "contains"},
            {"key": "monitored", "value": [true], "type": "equal"},
            {"key": "title", "value": ["alpha"], "type": "contains", "group": 1}
        ])
    );
    let shown = reply.location.unwrap();
    let page = signed_in(&app, "GET", &shown, &cookie, None).await;
    assert!(
        page.body.contains("Zebra Show") && page.body.contains("Alpha Show"),
        "either group"
    );
    let page = signed_in(&app, "GET", "/series/filters", &cookie, None).await;
    assert!(
        page.body.contains("or Title contains alpha"),
        "{}",
        page.body
    );
    let id = saved[0]["id"].as_i64().unwrap();
    let page = signed_in(&app, "GET", &format!("/series/filters/{id}"), &cookie, None).await;
    assert_eq!(
        html::selected_option(&page.body, "join_2"),
        Some(("or".to_owned(), "or (starts a new group)".to_owned())),
        "the third row starts the second group: {}",
        page.body
    );

    // D192: the Movies list's forms can't delete or retype a series
    // filter.
    let reply = signed_in(
        &app,
        "POST",
        &format!("/movies/filters/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    let form = format!("id={id}&label=Taken&key_0=title&type_0=contains&value_0=x&action=save");
    let reply = signed_in(&app, "POST", "/movies/filters/save", &cookie, Some(&form)).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    let saved = api_json(&app, "/api/v5/customfilter").await;
    assert_eq!(saved[0]["type"], "series", "untouched: {saved}");
    assert_eq!(saved[0]["label"], "Either");

    // At most 100 rows, in the form and through the API.
    let mut form = "id=0&label=Long&action=save".to_owned();
    for at in 0..=100 {
        form.push_str(&format!("&key_{at}=title&type_{at}=contains&value_{at}=x"));
    }
    let page = signed_in(&app, "POST", "/series/filters/save", &cookie, Some(&form)).await;
    assert_eq!(page.status, StatusCode::BAD_REQUEST);
    assert!(page.body.contains("at most 100 rows"), "{}", page.body);
    let rows = vec![json!({"key": "title", "value": ["x"], "type": "contains"}); 101];
    let (status, _) = api_post(
        &app,
        "/api/v5/customfilter",
        &json!({"type": "series", "label": "Long", "filters": rows}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        api_json(&app, "/api/v5/customfilter")
            .await
            .as_array()
            .unwrap()
            .len(),
        1,
        "neither was saved"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_series_is_added_viewed_edited_and_deleted_through_the_pages(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let tmdb = tmdb_client(&fake);
    let app = app_with_tmdb(&pool, "", Some(tmdb.clone()));
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    denkeeper_db::library::insert_root_folder(&pool, &root)
        .await
        .unwrap();
    let cookie = sign_in(&app, false).await;

    // Look up, then add.
    let page = signed_in(&app, "GET", "/add/new?term=possible+agents", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("Possible Agents"), "{}", page.body);
    assert_eq!(
        html::selected_option(&page.body, "rootFolderPath").map(|(value, _)| value),
        Some(root.clone()),
        "{}",
        page.body
    );
    assert!(
        page.body
            .contains("https://image.tmdb.org/t/p/w185/poster.jpg"),
        "small posters"
    );
    let refused = signed_in(
        &app,
        "POST",
        "/add/new",
        &cookie,
        Some(&format!("term=possible&tmdbId={SHOW}&title=Possible+Agents&rootFolderPath=&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on")),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        html::elements(&refused.body, "details")
            .iter()
            .any(|details| details.has_attribute("open")),
        "the failed form stays open"
    );
    assert!(refused.body.contains("alert danger"), "{}", refused.body);
    let form = format!(
        "term=possible&tmdbId={SHOW}&title=Possible+Agents&rootFolderPath={}&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on",
        root.replace('/', "%2F")
    );
    let added = signed_in(&app, "POST", "/add/new", &cookie, Some(&form)).await;
    assert_eq!(added.status, StatusCode::SEE_OTHER, "{}", added.body);
    assert_eq!(
        added.location.as_deref(),
        Some("/series/possible-agents?notice=added")
    );
    let series = api_json(&app, "/api/v5/series").await[0].clone();
    let id = i32::try_from(series["id"].as_i64().unwrap()).unwrap();
    denkeeper_metadata::refresh_series(&pool, &tmdb, id)
        .await
        .unwrap();
    denkeeper_test_support::fixtures::apply_add_choices(&pool, id).await;

    // The details page.
    let page = signed_in(
        &app,
        "GET",
        "/series/possible-agents?notice=added",
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    // Pages are found by slug; an unknown slug is a 404 on every page.
    for path in [
        "/series/no-such-series",
        "/series/no-such-series/edit",
        "/series/no-such-series/delete",
        "/series/no-such-series/organize",
    ] {
        let missing = signed_in(&app, "GET", path, &cookie, None).await;
        assert_eq!(missing.status, StatusCode::NOT_FOUND, "{path}");
    }
    for text in [
        "Series added.",
        "Possible Agents",
        "Imaginary Channel",
        "Season 1",
        "Mission 2",
        "Missing",
        "0 / 2",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    let mission_two = page.body.find("Mission 2").unwrap();
    assert!(
        mission_two < page.body.find("Mission 1").unwrap(),
        "newest episode first"
    );
    let found = signed_in(&app, "GET", "/series", &cookie, None).await;
    assert!(
        html::has_link(&found.body, "/series/possible-agents"),
        "the index links here"
    );

    // Monitoring toggles go through the API.
    let episodes = api_json(&app, &format!("/api/v5/episode?seriesId={id}")).await;
    let first = episodes
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["episodeNumber"] == 1)
        .unwrap()["id"]
        .clone();
    let reply = signed_in(
        &app,
        "POST",
        &format!("/series/possible-agents/episode/{first}/monitor"),
        &cookie,
        Some("monitored=false"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/series/possible-agents?notice=saved")
    );
    let episode = api_json(&app, &format!("/api/v5/episode/{first}")).await;
    assert_eq!(episode["monitored"], false);

    // A file shows its quality and size; links and seasons fold.
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::library::insert_episode_file(
        &mut connection,
        &denkeeper_db::library::NewEpisodeFile {
            series_id: id,
            relative_path: "Season 1/Possible Agents - S01E01.mkv".to_owned(),
            size: 1_610_612_736,
            scene_name: None,
            release_group: Some("GRP".to_owned()),
            quality: json!({"quality": {"id": 7, "name": "Bluray-1080p", "source": "bluray", "resolution": 1080}, "revision": {"version": 1, "real": 0, "isRepack": false}}),
        },
        &[denkeeper_db::library::Coverage {
            episode_id: i32::try_from(first.as_i64().unwrap()).unwrap(),
            part: 0,
        }],
    )
    .await
    .unwrap();
    drop(connection);
    // D186 (20e): extra versions added, changed and removed on the page.
    let added = signed_in(
        &app,
        "POST",
        "/series/possible-agents/versions",
        &cookie,
        Some("name=4K+HDR&qualityProfileId=1&monitored=on"),
    )
    .await;
    assert_eq!(
        added.location.as_deref(),
        Some("/series/possible-agents?notice=versionAdded#versions"),
        "{}",
        added.body
    );
    let taken = signed_in(
        &app,
        "POST",
        "/series/possible-agents/versions",
        &cookie,
        Some("name=4k+hdr&qualityProfileId=1"),
    )
    .await;
    assert_eq!(taken.status, StatusCode::BAD_REQUEST);
    assert!(
        taken.body.contains("already has a version"),
        "{}",
        taken.body
    );
    // D192: a quality's title could end a main file's name.
    let quality_named = signed_in(
        &app,
        "POST",
        "/series/possible-agents/versions",
        &cookie,
        Some("name=webdl-1080p&qualityProfileId=1"),
    )
    .await;
    assert_eq!(quality_named.status, StatusCode::BAD_REQUEST);
    assert!(
        quality_named.body.contains("named as a quality"),
        "{}",
        quality_named.body
    );
    let series_id: i32 = sqlx::query_scalar("SELECT id FROM series LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let version: i32 = sqlx::query_scalar("SELECT id FROM series_versions")
        .fetch_one(&pool)
        .await
        .unwrap();
    let saved = signed_in(
        &app,
        "POST",
        &format!("/series/possible-agents/versions/{version}"),
        &cookie,
        Some("name=Remux&qualityProfileId=1"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/series/possible-agents?notice=versionSaved#versions")
    );
    let with_version = signed_in(&app, "GET", "/series/possible-agents", &cookie, None).await;
    assert!(
        html::has_cell(&with_version.body, "Remux Unmonitored")
            && html::has_text(&with_version.body, "span", "badge muted", "Unmonitored")
            && with_version.body.contains("0 files"),
        "{}",
        with_version.body
    );
    assert_eq!(
        html::form_method(
            &with_version.body,
            &format!("/series/possible-agents/versions/{version}/search")
        )
        .as_deref(),
        Some("get"),
        "{}",
        with_version.body
    );
    let automatic = signed_in(
        &app,
        "POST",
        &format!("/series/possible-agents/versions/{version}/search"),
        &cookie,
        Some("season=1"),
    )
    .await;
    assert_eq!(
        automatic.location.as_deref(),
        Some("/series/possible-agents?notice=SeasonSearch#versions"),
        "{}",
        automatic.body
    );
    let queued: serde_json::Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'SeriesVersionsSearch' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (&queued["versionIds"], &queued["seasonNumber"]),
        (&serde_json::json!([version]), &serde_json::json!(1))
    );
    let search = signed_in(
        &app,
        "GET",
        &format!("/series/possible-agents/versions/{version}/search?season=1"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(search.status, StatusCode::OK, "{}", search.body);
    assert!(
        search.body.contains("Season 1 \u{2013} version Remux"),
        "{}",
        search.body
    );
    let stale = signed_in(
        &app,
        "POST",
        &format!("/series/possible-agents/versions/{version}/search/grab"),
        &cookie,
        Some("guid=gone&indexerId=1&season=1"),
    )
    .await;
    assert_eq!(stale.status, StatusCode::BAD_REQUEST);
    assert!(stale.body.contains("try searching again"), "{}", stale.body);
    let unknown = signed_in(
        &app,
        "GET",
        &format!(
            "/series/possible-agents/versions/{}/search?season=1",
            version + 1
        ),
        &cookie,
        None,
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    let removed = signed_in(
        &app,
        "POST",
        &format!("/series/possible-agents/versions/{version}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/series/possible-agents?notice=versionDeleted#versions")
    );
    assert!(
        denkeeper_db::library::series_versions(&pool, Some(&[series_id]))
            .await
            .unwrap()
            .is_empty(),
        "deleting the version leaves the series with none"
    );
    let page = signed_in(&app, "GET", "/series/possible-agents", &cookie, None).await;
    assert!(
        html::has_text(&page.body, "span", "badge", "Bluray-1080p")
            && html::has_text(&page.body, "td", "numeric hide-small", "1.5 GiB"),
        "the file's quality and size: {}",
        page.body
    );
    for text in [
        "Release group: GRP",
        r#"<details class="season" id="season-1""#,
        "https://www.themoviedb.org/tv/",
        "1 / 2",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    assert!(
        html::has_link(&page.body, "/series/possible-agents/organize?season=1"),
        "one season's renames: {}",
        page.body
    );

    // The episode's details, the series' history and one season's renames.
    let episode_page = format!("/series/possible-agents/episode/{first}");
    let page = signed_in(&app, "GET", &episode_page, &cookie, None).await;
    for text in [
        "1x01",
        "Season 1/Possible Agents - S01E01.mkv",
        "1.5 GiB",
        "GRP",
        "No history.",
        "Delete File",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    let elsewhere = signed_in(
        &app,
        "GET",
        "/series/possible-agents/episode/999999",
        &cookie,
        None,
    )
    .await;
    assert_eq!(elsewhere.status, StatusCode::NOT_FOUND);
    let page = signed_in(
        &app,
        "GET",
        "/series/possible-agents/history",
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("No history yet"), "{}", page.body);
    let page = signed_in(
        &app,
        "GET",
        "/series/possible-agents/organize?season=1",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("Organize Possible Agents: Season 1"),
        "{}",
        page.body
    );
    // Deleting needs the file on disk (an empty root folder is refused).
    let series = api_json(&app, &format!("/api/v5/series/{id}")).await;
    let on_disk = std::path::Path::new(series["path"].as_str().unwrap())
        .join("Season 1/Possible Agents - S01E01.mkv");
    std::fs::create_dir_all(on_disk.parent().unwrap()).unwrap();
    std::fs::write(&on_disk, b"video").unwrap();
    let reply = signed_in(
        &app,
        "POST",
        &format!("{episode_page}/delete-file"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(reply.location.as_deref(), Some(episode_page.as_str()));
    let episode = api_json(&app, &format!("/api/v5/episode/{first}")).await;
    assert_eq!(episode["hasFile"], false, "the file is gone: {episode}");
    assert!(!on_disk.exists(), "deleted from disk");
    let page = signed_in(
        &app,
        "GET",
        "/series/possible-agents/history",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("Episode file deleted"),
        "the deletion is recorded: {}",
        page.body
    );
    signed_in(
        &app,
        "POST",
        "/series/possible-agents/season/1/monitor",
        &cookie,
        Some("monitored=false"),
    )
    .await;
    signed_in(
        &app,
        "POST",
        "/series/possible-agents/monitor",
        &cookie,
        Some("monitored=false"),
    )
    .await;
    let series = api_json(&app, &format!("/api/v5/series/{id}")).await;
    assert_eq!(series["monitored"], false);
    assert_eq!(series["seasons"][0]["monitored"], false);

    // Its simple buttons act in place (D250): the monitor toggles swap
    // the header or the season they change, which answer the same page;
    // the commands only the messages.
    let reply = signed_in(
        &app,
        "POST",
        &format!("/series/possible-agents/episode/{first}/monitor"),
        &cookie,
        Some("monitored=false"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/series/possible-agents?notice=saved"),
        "back to the page acted on"
    );
    let page = signed_in(&app, "GET", "/series/possible-agents", &cookie, None).await;
    let header = crate::inline_region(&page.body, "section", "series-header")
        .unwrap_or_else(|| panic!("the header is a region: {}", page.body));
    assert_eq!(
        crate::inline_of(header, "Monitor series").as_deref(),
        Some("")
    );
    let season = crate::inline_region(&page.body, "details", "season-1")
        .unwrap_or_else(|| panic!("season 1 is a region: {}", page.body));
    for (label, expected) in [
        ("Monitor Season 1", ""),
        ("Monitor episode 1", ""),
        ("Search Season", "messages"),
        ("Search episode 1", "messages"),
    ] {
        assert_eq!(
            crate::inline_of(season, label).as_deref(),
            Some(expected),
            "{label}: {season}"
        );
    }
    for label in ["Refresh & Scan", "Search Monitored"] {
        assert_eq!(
            crate::inline_of(&page.body, label).as_deref(),
            Some("messages"),
            "{label}: {}",
            page.body
        );
    }
    assert!(
        page.body.contains("<div data-inline-messages>"),
        "the messages swapped with the regions: {}",
        page.body
    );

    // Buttons queue the API's commands.
    let reply = signed_in(
        &app,
        "POST",
        "/series/possible-agents/command",
        &cookie,
        Some("name=SeasonSearch&seasonNumber=1"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/series/possible-agents?notice=SeasonSearch")
    );
    let commands = api_json(&app, "/api/v5/command").await;
    let season_search = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "SeasonSearch")
        .unwrap();
    assert_eq!(season_search["body"]["seriesId"], id);
    assert_eq!(season_search["body"]["seasonNumber"], 1);
    let reply = signed_in(
        &app,
        "POST",
        "/series/possible-agents/command",
        &cookie,
        Some("name=Backup"),
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::BAD_REQUEST,
        "only the page's commands"
    );

    // Edit: the API's validation shows on the form, then a good save.
    let page = signed_in(&app, "GET", "/series/possible-agents/edit", &cookie, None).await;
    assert_eq!(
        html::selected_option(&page.body, "qualityProfileId"),
        Some(("1".to_owned(), "Any".to_owned())),
        "{}",
        page.body
    );
    assert!(page.body.contains(r#"name="moveFiles""#), "{}", page.body);
    let path = format!("{root}/Possible Agents")
        .replace('/', "%2F")
        .replace(' ', "+");
    let bad = signed_in(
        &app,
        "POST",
        "/series/possible-agents/edit",
        &cookie,
        Some(&format!(
            "monitored=on&monitorNewItems=all&qualityProfileId=999&seriesType=standard&path={path}"
        )),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert!(bad.body.contains("alert danger"), "{}", bad.body);
    assert!(
        html::option(&bad.body, "seriesType", "anime").is_some()
            && html::option(&bad.body, "qualityProfileId", "1")
                .is_none_or(|choice| !choice.selected),
        "the form keeps what was sent (profile 999), not the stored profile"
    );
    let good = signed_in(
        &app,
        "POST",
        "/series/possible-agents/edit",
        &cookie,
        Some(&format!(
            "monitored=on&monitorNewItems=all&qualityProfileId=4&seriesType=anime&path={path}"
        )),
    )
    .await;
    assert_eq!(
        good.location.as_deref(),
        Some("/series/possible-agents?notice=saved"),
        "{}",
        good.body
    );
    let series = api_json(&app, &format!("/api/v5/series/{id}")).await;
    assert_eq!(
        (
            series["qualityProfileId"].clone(),
            series["seriesType"].clone(),
            series["monitored"].clone()
        ),
        (json!(4), json!("anime"), json!(true))
    );

    // Delete.
    let page = signed_in(&app, "GET", "/series/possible-agents/delete", &cookie, None).await;
    assert!(
        html::input_value(&page.body, "deleteFiles").as_deref() == Some("on")
            && html::checkbox_checked(&page.body, "deleteFiles") == Some(false)
            && html::has_text(&page.body, "label", "", "Delete Series Folder"),
        "{}",
        page.body
    );
    let reply = signed_in(
        &app,
        "POST",
        "/series/possible-agents/delete",
        &cookie,
        Some("addImportListExclusion=on&deleteFiles=on"),
    )
    .await;
    assert_eq!(reply.location.as_deref(), Some("/series"));
    let excluded: Vec<String> = sqlx::query_scalar("SELECT title FROM import_list_exclusions")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(excluded, ["Possible Agents"]);
    assert_eq!(api_json(&app, "/api/v5/series").await, json!([]));
    let gone = signed_in(&app, "GET", "/series/possible-agents", &cookie, None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn lookups_without_tmdb_say_why(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/add/new?term=anything", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("alert info"), "{}", page.body);
    assert!(page.body.to_lowercase().contains("tmdb"), "{}", page.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn library_import_adds_series_from_their_folders(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let app = app_with_tmdb(&pool, "", Some(tmdb_client(&fake)));
    let cookie = sign_in(&app, false).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    std::fs::create_dir_all(format!("{root}/Possible Agents (2002)")).unwrap();
    denkeeper_db::library::insert_root_folder(&pool, &root)
        .await
        .unwrap();

    let roots = signed_in(&app, "GET", "/add/import", &cookie, None).await;
    assert_eq!(roots.status, StatusCode::OK);
    let encoded: String = url::form_urlencoded::byte_serialize(root.as_bytes()).collect();
    assert!(roots.body.contains("/add/import?root="), "{}", roots.body);
    let folders = signed_in(
        &app,
        "GET",
        &format!("/add/import?root={encoded}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(folders.status, StatusCode::OK, "{}", folders.body);
    assert!(
        folders.body.contains("Possible Agents (2002)"),
        "{}",
        folders.body
    );
    assert!(
        folders
            .body
            .contains(&format!(r#"value="{SHOW}|Possible Agents""#)),
        "{}",
        folders.body
    );

    let nothing = signed_in(
        &app,
        "POST",
        "/add/import",
        &cookie,
        Some(&format!(
            "root={encoded}&monitor=all&qualityProfileId=1&seriesType=standard"
        )),
    )
    .await;
    assert_eq!(nothing.status, StatusCode::BAD_REQUEST);
    assert!(
        nothing.body.contains("Pick at least one folder"),
        "{}",
        nothing.body
    );

    let folder: String =
        url::form_urlencoded::byte_serialize(format!("{root}/Possible Agents (2002)").as_bytes())
            .collect();
    let picked: String =
        url::form_urlencoded::byte_serialize(format!("{SHOW}|Possible Agents").as_bytes())
            .collect();
    let imported = signed_in(
        &app,
        "POST",
        "/add/import",
        &cookie,
        Some(&format!(
            "root={encoded}&import_0=on&path_0={folder}&match_0={picked}&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on"
        )),
    )
    .await;
    assert_eq!(
        imported.location.as_deref(),
        Some("/?notice=imported&count=1"),
        "{}",
        imported.body
    );
    let series = api_json(&app, "/api/v5/series").await;
    assert_eq!(series[0]["path"], format!("{root}/Possible Agents (2002)"));
    assert_eq!(series[0]["tmdbId"], SHOW);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_edit_page_picks_the_episode_numbering(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    // The show again, now with an episode group splitting its season.
    fake.serve(
        &format!("/tv/{SHOW}"),
        json!({
            "id": SHOW, "name": "Possible Agents", "original_name": "Possible Agents",
            "status": "Ended", "first_air_date": "2002-06-07",
            "original_language": "en", "seasons": [{"season_number": 1}],
            "external_ids": {"tvdb_id": 70001},
            "episode_groups": {"results": [
                {"id": "grp-parts", "name": "Parts", "type": 6, "episode_count": 2, "group_count": 2}]}
        }),
    );
    fake.serve(
        "/tv/episode_group/grp-parts",
        json!({"id": "grp-parts", "name": "Parts", "type": 6, "groups": [
            {"id": "p1", "name": "Part 1", "order": 1, "episodes": [{"id": 1101, "order": 0}]},
            {"id": "p2", "name": "Part 2", "order": 2, "episodes": [{"id": 1102, "order": 0}]}]}),
    );
    let tmdb = tmdb_client(&fake);
    let app = app_with_tmdb(&pool, "", Some(tmdb.clone()));
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    denkeeper_db::library::insert_root_folder(&pool, &root)
        .await
        .unwrap();
    let cookie = sign_in(&app, false).await;
    let form = format!(
        "term=possible&tmdbId={SHOW}&title=Possible+Agents&rootFolderPath={}&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on",
        root.replace('/', "%2F")
    );
    let added = signed_in(&app, "POST", "/add/new", &cookie, Some(&form)).await;
    assert_eq!(added.status, StatusCode::SEE_OTHER, "{}", added.body);
    let id = i32::try_from(
        api_json(&app, "/api/v5/series").await[0]["id"]
            .as_i64()
            .unwrap(),
    )
    .unwrap();
    denkeeper_metadata::refresh_series(&pool, &tmdb, id)
        .await
        .unwrap();

    let page = signed_in(&app, "GET", "/series/possible-agents/edit", &cookie, None).await;
    assert_eq!(
        html::selected_option(&page.body, "seasonType").map(|(value, _)| value),
        Some("notPicked".to_owned()),
        "the aired order is shown, not yet picked (D246): {}",
        page.body
    );
    assert!(
        html::option(&page.body, "seasonType", "official").is_some(),
        "the aired order can be picked: {}",
        page.body
    );
    assert!(
        html::option(&page.body, "seasonType", "production")
            .is_some_and(|choice| choice.label.contains("Parts (2 seasons, 2 episodes)")),
        "the group is offered with its shape: {}",
        page.body
    );

    let path = format!("{root}/Possible Agents")
        .replace('/', "%2F")
        .replace(' ', "+");
    let saved = signed_in(
        &app,
        "POST",
        "/series/possible-agents/edit",
        &cookie,
        Some(&format!(
            "monitored=on&monitorNewItems=all&qualityProfileId=1&seriesType=standard&seasonType=production&path={path}"
        )),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/series/possible-agents?notice=saved"),
        "{}",
        saved.body
    );
    let series = api_json(&app, &format!("/api/v5/series/{id}")).await;
    assert_eq!(series["seasonType"], "production", "{series}");
    assert_eq!(
        series["seasons"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|season| season["seasonNumber"].as_i64() > Some(0))
            .count(),
        2,
        "the group's two seasons are shown: {series}"
    );
}

/// Files an earlier numbering linked move when another is chosen (D243):
/// the edit queues a scan, and the scan moves each file to the episodes
/// the chosen numbering reads its name as. A file linked to episodes no
/// numbering reads its name as was placed by the user and stays.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_new_numbering_moves_the_files_an_earlier_one_linked(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let episode = |id: i64, number: i32| {
        json!({"id": id, "season_number": 1, "episode_number": number,
               "name": format!("Mission {number}"), "air_date": format!("2002-06-1{number}"),
               "runtime": 22, "episode_type": "standard"})
    };
    fake.serve(
        &format!("/tv/{SHOW}/season/1"),
        json!({"season_number": 1, "episodes": [
            episode(1101, 1), episode(1102, 2), episode(1103, 3)]}),
    );
    // A story order swapping the first two.
    fake.serve(
        &format!("/tv/{SHOW}"),
        json!({
            "id": SHOW, "name": "Possible Agents", "original_name": "Possible Agents",
            "status": "Ended", "first_air_date": "2002-06-07",
            "original_language": "en", "seasons": [{"season_number": 1}],
            "external_ids": {"tvdb_id": 70001},
            "episode_groups": {"results": [
                {"id": "grp-story", "name": "Story", "type": 6, "episode_count": 3, "group_count": 1}]}
        }),
    );
    fake.serve(
        "/tv/episode_group/grp-story",
        json!({"id": "grp-story", "name": "Story", "type": 6, "groups": [
            {"id": "s1", "name": "Season 1", "order": 1, "episodes": [
                {"id": 1102, "order": 0}, {"id": 1101, "order": 1}, {"id": 1103, "order": 2}]}]}),
    );
    let tmdb = tmdb_client(&fake);
    let app = app_with_tmdb(&pool, "", Some(tmdb.clone()));
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    denkeeper_db::library::insert_root_folder(&pool, &root)
        .await
        .unwrap();
    let cookie = sign_in(&app, false).await;
    let form = format!(
        "term=possible&tmdbId={SHOW}&title=Possible+Agents&rootFolderPath={}&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on",
        root.replace('/', "%2F")
    );
    let added = signed_in(&app, "POST", "/add/new", &cookie, Some(&form)).await;
    assert_eq!(added.status, StatusCode::SEE_OTHER, "{}", added.body);
    let id = i32::try_from(
        api_json(&app, "/api/v5/series").await[0]["id"]
            .as_i64()
            .unwrap(),
    )
    .unwrap();
    denkeeper_metadata::refresh_series(&pool, &tmdb, id)
        .await
        .unwrap();
    let episode_id = |title: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i32>(
                "SELECT id FROM episodes WHERE series_id = $1 AND title = $2",
            )
            .bind(id)
            .bind(title)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let (first, second, third) = (
        episode_id("Mission 1").await,
        episode_id("Mission 2").await,
        episode_id("Mission 3").await,
    );

    // On disk, linked as the aired order reads them; the third by hand.
    let folder = std::path::Path::new(&root).join("Possible Agents");
    let season = folder.join("Season 01");
    std::fs::create_dir_all(&season).unwrap();
    let linked = [
        ("Possible Agents - S01E01.mkv", first),
        ("Possible Agents - S01E02.mkv", second),
        ("Possible Agents - S01E01 Extended.mkv", third),
    ];
    for (name, episode) in linked {
        std::fs::write(season.join(name), vec![7_u8; 1024]).unwrap();
        let mut connection = pool.acquire().await.unwrap();
        denkeeper_db::library::replace_episode_files(
            &mut connection,
            &[],
            &denkeeper_db::library::ImportedFile {
                series_id: id,
                relative_path: format!("Season 01/{name}"),
                size: 1024,
                scene_name: None,
                release_group: None,
                original_file_path: None,
                release_type: "unknown".to_owned(),
                indexer_flags: 0,
                indexer: None,
                quality: json!({"quality": {"id": 4}, "revision": {"version": 1}}),
                languages: json!([]),
                media_info: None,
                coverage: vec![denkeeper_db::library::Coverage {
                    episode_id: episode,
                    part: 0,
                }],
            },
        )
        .await
        .unwrap();
    }
    let links = || async {
        sqlx::query_as::<_, (String, i32)>(
            "SELECT f.relative_path, c.episode_id FROM episode_files f
             JOIN episode_file_coverage c ON c.episode_file_id = f.id
             WHERE f.series_id = $1 ORDER BY f.relative_path",
        )
        .bind(id)
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let before = links().await;

    // Under the aired order a scan leaves them as they are.
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, id)
        .await
        .unwrap();
    assert_eq!(scanned.relinked, 0, "the aired order linked them");
    assert_eq!(links().await, before, "nothing moved");

    let path = folder
        .to_str()
        .unwrap()
        .replace('/', "%2F")
        .replace(' ', "+");
    let saved = signed_in(
        &app,
        "POST",
        "/series/possible-agents/edit",
        &cookie,
        Some(&format!(
            "monitored=on&monitorNewItems=all&qualityProfileId=1&seriesType=standard&seasonType=production&path={path}"
        )),
    )
    .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    let queued: Vec<serde_json::Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'RescanSeries'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert!(
        queued.iter().any(|body| body["seriesId"] == id),
        "the new numbering queues a scan: {queued:?}"
    );

    let scanned = denkeeper_server::series_commands::rescan_series(&pool, id)
        .await
        .unwrap();
    assert_eq!(scanned.relinked, 2, "the two the aired order linked");
    assert_eq!(
        links().await,
        [
            (
                "Season 01/Possible Agents - S01E01 Extended.mkv".to_owned(),
                third
            ),
            ("Season 01/Possible Agents - S01E01.mkv".to_owned(), second),
            ("Season 01/Possible Agents - S01E02.mkv".to_owned(), first),
        ],
        "the first two trade episodes; the one placed by hand stays"
    );

    // Saving again with the same numbering queues no other scan.
    let saved = signed_in(
        &app,
        "POST",
        "/series/possible-agents/edit",
        &cookie,
        Some(&format!(
            "monitored=on&monitorNewItems=all&qualityProfileId=1&seriesType=standard&seasonType=production&path={path}"
        )),
    )
    .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    let scans: i64 =
        sqlx::query_scalar("SELECT count(*) FROM commands WHERE name = 'RescanSeries'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(scans, i64::try_from(queued.len()).unwrap(), "no new scan");

    // D265: the user says S01E02's release is in aired order and places
    // it on Mission 2 in Manual Import (its other file gone first); later
    // scans leave it there, until it is placed where its name puts it.
    std::fs::remove_file(season.join("Possible Agents - S01E01.mkv")).unwrap();
    denkeeper_server::series_commands::rescan_series(&pool, id)
        .await
        .unwrap();
    let folders = denkeeper_test_support::app::TestFolders::new();
    let place = |episode: i32| {
        let pool = pool.clone();
        let folders = folders.cloned();
        let file = season
            .join("Possible Agents - S01E02.mkv")
            .to_str()
            .unwrap()
            .to_owned();
        async move {
            denkeeper_server::import::manual_import::run_manual_import(
                &pool,
                &folders,
                &denkeeper_test_support::fixtures::command(
                    "ManualImport",
                    json!({"importMode": "move", "files": [{
                        "path": file, "seriesId": id, "episodeIds": [episode]}]}),
                ),
            )
            .await
            .unwrap()
        }
    };
    let by_hand = || async {
        sqlx::query_as::<_, (String, bool)>(
            "SELECT relative_path, placed_by_hand FROM episode_files
             WHERE series_id = $1 ORDER BY relative_path",
        )
        .bind(id)
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    place(second).await;
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, id)
        .await
        .unwrap();
    assert_eq!(scanned.relinked, 0, "a placement by hand stays");
    let placed = links().await;
    assert!(
        placed.iter().any(|(_, episode)| *episode == second)
            && !placed.iter().any(|(_, episode)| *episode == first),
        "on Mission 2: {placed:?}"
    );
    assert!(
        by_hand().await.iter().any(|(_, marked)| *marked),
        "marked: {:?}",
        by_hand().await
    );
    place(first).await;
    assert!(
        !by_hand().await.iter().any(|(_, marked)| *marked),
        "placed where its name puts it, unmarked: {:?}",
        by_hand().await
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_series_page_opens_manual_import_on_its_files(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let tmdb = tmdb_client(&fake);
    let app = app_with_tmdb(&pool, "", Some(tmdb.clone()));
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    denkeeper_db::library::insert_root_folder(&pool, &root)
        .await
        .unwrap();
    let cookie = sign_in(&app, false).await;
    let form = format!(
        "term=possible&tmdbId={SHOW}&title=Possible+Agents&rootFolderPath={}&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on",
        root.replace('/', "%2F")
    );
    let added = signed_in(&app, "POST", "/add/new", &cookie, Some(&form)).await;
    assert_eq!(added.status, StatusCode::SEE_OTHER, "{}", added.body);
    let id = i32::try_from(
        api_json(&app, "/api/v5/series").await[0]["id"]
            .as_i64()
            .unwrap(),
    )
    .unwrap();
    denkeeper_metadata::refresh_series(&pool, &tmdb, id)
        .await
        .unwrap();
    let first: i32 =
        sqlx::query_scalar("SELECT id FROM episodes WHERE series_id = $1 AND title = 'Mission 1'")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();

    // One file stored, one the scans left out.
    let season = std::path::Path::new(&root)
        .join("Possible Agents")
        .join("Season 01");
    std::fs::create_dir_all(&season).unwrap();
    for name in [
        "Possible Agents - S01E01.mkv",
        "Possible Agents - S01E02.mkv",
    ] {
        std::fs::write(season.join(name), vec![7_u8; 1024]).unwrap();
    }
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::library::replace_episode_files(
        &mut connection,
        &[],
        &denkeeper_db::library::ImportedFile {
            series_id: id,
            relative_path: "Season 01/Possible Agents - S01E01.mkv".to_owned(),
            size: 1024,
            scene_name: None,
            release_group: None,
            original_file_path: None,
            release_type: "unknown".to_owned(),
            indexer_flags: 0,
            indexer: None,
            quality: json!({"quality": {"id": 4}, "revision": {"version": 1}}),
            languages: json!([]),
            media_info: None,
            coverage: vec![denkeeper_db::library::Coverage {
                episode_id: first,
                part: 0,
            }],
        },
    )
    .await
    .unwrap();
    drop(connection);

    let details = signed_in(&app, "GET", "/series/possible-agents", &cookie, None).await;
    assert_eq!(details.status, StatusCode::OK, "{}", details.body);
    let link = format!("/wanted/import?seriesId={id}");
    assert!(
        html::has_link(&details.body, &link),
        "the series page links its Manual Import: {}",
        details.body
    );
    let page = signed_in(&app, "GET", &link, &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        box_checked(&page.body, "Import Season 01/Possible Agents - S01E02.mkv"),
        "the file left out is offered, checked: {}",
        page.body
    );
    let stored = html::elements(&page.body, "input")
        .into_iter()
        .find(|input| {
            input.attribute("aria-label") == Some("Import Season 01/Possible Agents - S01E01.mkv")
        });
    assert!(
        stored.is_some_and(|input| !input.has_attribute("checked")),
        "the stored file is listed, unchecked: {}",
        page.body
    );
    assert!(
        page.body
            .contains(&format!(r#"name="seriesId" value="{id}""#)),
        "Recheck and Import keep the series: {}",
        page.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn picking_the_aired_order_settles_what_the_numberings_disagree_on(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    // A story order swapping the first two.
    fake.serve(
        &format!("/tv/{SHOW}"),
        json!({
            "id": SHOW, "name": "Possible Agents", "original_name": "Possible Agents",
            "status": "Ended", "first_air_date": "2002-06-07",
            "original_language": "en", "seasons": [{"season_number": 1}],
            "external_ids": {"tvdb_id": 70001},
            "episode_groups": {"results": [
                {"id": "grp-story", "name": "Story", "type": 6, "episode_count": 2, "group_count": 1}]}
        }),
    );
    fake.serve(
        "/tv/episode_group/grp-story",
        json!({"id": "grp-story", "name": "Story", "type": 6, "groups": [
            {"id": "s1", "name": "Season 1", "order": 1, "episodes": [
                {"id": 1102, "order": 0}, {"id": 1101, "order": 1}]}]}),
    );
    let tmdb = tmdb_client(&fake);
    let app = app_with_tmdb(&pool, "", Some(tmdb.clone()));
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    denkeeper_db::library::insert_root_folder(&pool, &root)
        .await
        .unwrap();
    let cookie = sign_in(&app, false).await;
    let form = format!(
        "term=possible&tmdbId={SHOW}&title=Possible+Agents&rootFolderPath={}&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on",
        root.replace('/', "%2F")
    );
    let added = signed_in(&app, "POST", "/add/new", &cookie, Some(&form)).await;
    assert_eq!(added.status, StatusCode::SEE_OTHER, "{}", added.body);
    let id = i32::try_from(
        api_json(&app, "/api/v5/series").await[0]["id"]
            .as_i64()
            .unwrap(),
    )
    .unwrap();
    denkeeper_metadata::refresh_series(&pool, &tmdb, id)
        .await
        .unwrap();
    let folder = std::path::Path::new(&root).join("Possible Agents");
    let season = folder.join("Season 01");
    std::fs::create_dir_all(&season).unwrap();
    std::fs::write(
        season.join("Possible Agents - S01E02.mkv"),
        vec![7_u8; 1024],
    )
    .unwrap();
    let linked = || async {
        sqlx::query_scalar::<_, String>(
            "SELECT e.title FROM episode_files f
             JOIN episode_file_coverage c ON c.episode_file_id = f.id
             JOIN episodes e ON e.id = c.episode_id
             WHERE f.series_id = $1",
        )
        .bind(id)
        .fetch_all(&pool)
        .await
        .unwrap()
    };

    // Not picked: the numberings disagree, so the scan leaves it.
    denkeeper_server::series_commands::rescan_series(&pool, id)
        .await
        .unwrap();
    assert!(linked().await.is_empty(), "left for a review");

    // Manual Import shows the default's reading and both numberings'.
    let page = signed_in(
        &app,
        "GET",
        &format!("/wanted/import?seriesId={id}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let episodes = html::elements(&page.body, "input")
        .into_iter()
        .find(|input| input.attribute("name") == Some("episodes_0"))
        .and_then(|input| input.attribute("value").map(str::to_owned));
    assert_eq!(
        episodes.as_deref(),
        Some("1x02"),
        "the aired order's reading, ready to check: {}",
        page.body
    );
    assert!(
        page.body.contains("1x02 by the aired order, 1x01 by Story"),
        "the message names both readings: {}",
        page.body
    );
    assert!(
        !box_checked(&page.body, "Import Season 01/Possible Agents - S01E02.mkv"),
        "still unchecked: {}",
        page.body
    );

    let selected = |body: &str| {
        html::select_options(body, "seasonType")
            .into_iter()
            .find(|choice| choice.selected)
            .map(|choice| choice.value)
    };
    let edit = signed_in(&app, "GET", "/series/possible-agents/edit", &cookie, None).await;
    assert_eq!(
        selected(&edit.body).as_deref(),
        Some("notPicked"),
        "{}",
        edit.body
    );
    let path = folder
        .to_str()
        .unwrap()
        .replace('/', "%2F")
        .replace(' ', "+");
    let save = |season_type: &'static str| {
        let (app, cookie, path) = (app.clone(), cookie.clone(), path.clone());
        async move {
            signed_in(
                &app,
                "POST",
                "/series/possible-agents/edit",
                &cookie,
                Some(&format!(
                    "monitored=on&monitorNewItems=all&qualityProfileId=1&seriesType=standard&seasonType={season_type}&path={path}"
                )),
            )
            .await
        }
    };
    let saved = save("official").await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    let chosen = || async {
        sqlx::query_scalar::<_, bool>("SELECT numbering_chosen FROM series WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    assert!(chosen().await, "the aired order picked");
    let scans: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commands WHERE name = 'RescanSeries' AND body->>'seriesId' = $1",
    )
    .bind(id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(scans, 1, "picking it queues a scan");
    denkeeper_server::series_commands::rescan_series(&pool, id)
        .await
        .unwrap();
    assert_eq!(
        linked().await,
        ["Mission 2".to_owned()],
        "linked as the aired order reads it"
    );
    let edit = signed_in(&app, "GET", "/series/possible-agents/edit", &cookie, None).await;
    assert_eq!(
        selected(&edit.body).as_deref(),
        Some("official"),
        "{}",
        edit.body
    );

    let saved = save("notPicked").await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    assert!(!chosen().await, "back to not picked");
    assert_eq!(
        linked().await,
        ["Mission 2".to_owned()],
        "what was linked stays"
    );
}
