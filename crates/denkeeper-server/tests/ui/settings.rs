//! Settings: general (sign-in, the account, the limited API key), media
//! management, naming, metadata and the options pages.

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use denkeeper_db::sqlx::PgPool;
use denkeeper_test_support::html;
use denkeeper_test_support::page::{Call, PASSWORD, send, sign_in};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::{LOCAL, api_json, app, setup, signed_in};

/// The tab a settings page marks as its own (D269), if it has tabs.
pub fn current_tab(body: &str) -> Option<String> {
    let tabs = html::elements(body, "nav")
        .into_iter()
        .find(|nav| nav.attribute("class") == Some("library-tabs"))?;
    html::elements(tabs.inner_html(), "a")
        .into_iter()
        .find(|link| link.attribute("aria-current") == Some("page"))
        .and_then(|link| link.attribute("href").map(str::to_owned))
}

/// The sidebar entry a page marks as its own.
fn current_entry(body: &str) -> Option<String> {
    let sidebar = html::elements(body, "nav")
        .into_iter()
        .find(|nav| nav.attribute("class") == Some("sidebar"))?;
    html::elements(sidebar.inner_html(), "a")
        .into_iter()
        .find(|link| link.attribute("aria-current") == Some("page"))
        .and_then(|link| link.attribute("href").map(str::to_owned))
}

/// Each settings category is one sidebar entry, its libraries tabs of it
/// (D269).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_category_shows_each_library_as_a_tab(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let index = signed_in(&app, "GET", "/settings", &cookie, None).await;
    for gone in [r#"href="/settings/movies""#, r#"href="/settings/music""#] {
        assert!(
            !index.body.contains(gone),
            "no own entry for a library: {gone}: {}",
            index.body
        );
    }
    for (page, entry, tab) in [
        (
            "/settings/mediamanagement",
            "/settings/mediamanagement",
            Some("/settings/mediamanagement"),
        ),
        (
            "/settings/mediamanagement/series",
            "/settings/mediamanagement",
            Some("/settings/mediamanagement/series"),
        ),
        (
            "/settings/movies",
            "/settings/mediamanagement",
            Some("/settings/movies"),
        ),
        (
            "/settings/music/naming",
            "/settings/mediamanagement",
            Some("/settings/music"),
        ),
        (
            "/settings/movies/profiles",
            "/settings/profiles",
            Some("/settings/movies/profiles"),
        ),
        (
            "/settings/music/profiles/metadata",
            "/settings/profiles",
            Some("/settings/music/profiles"),
        ),
        (
            "/settings/music/quality",
            "/settings/quality",
            Some("/settings/music/quality"),
        ),
        (
            "/settings/movies/customformats",
            "/settings/customformats",
            Some("/settings/movies/customformats"),
        ),
        (
            "/settings/importlists",
            "/settings/importlists",
            Some("/settings/importlists"),
        ),
        (
            "/settings/music/importlists",
            "/settings/importlists",
            Some("/settings/music/importlists"),
        ),
        ("/settings/metadata", "/settings/metadata", None),
    ] {
        let shown = signed_in(&app, "GET", page, &cookie, None).await;
        assert_eq!(shown.status, StatusCode::OK, "{page}: {}", shown.body);
        assert_eq!(
            current_entry(&shown.body).as_deref(),
            Some(entry),
            "{page} is under {entry}: {}",
            shown.body
        );
        assert_eq!(
            current_tab(&shown.body).as_deref(),
            tab,
            "{page}'s tab: {}",
            shown.body
        );
    }
    let old = signed_in(
        &app,
        "GET",
        "/settings/mediamanagement/options",
        &cookie,
        None,
    )
    .await;
    assert_eq!(
        old.location.as_deref(),
        Some("../mediamanagement"),
        "the old options address opens the All tab"
    );
    let old = signed_in(
        &app,
        "GET",
        "/settings/mediamanagement/options?notice=saved",
        &cookie,
        None,
    )
    .await;
    assert_eq!(
        old.location.as_deref(),
        Some("../mediamanagement?notice=saved"),
        "with its notice"
    );
    let metadata = signed_in(&app, "GET", "/settings/metadata", &cookie, None).await;
    for moved in [r#"name="certificationCountry""#, r#"name="writeAudioTags""#] {
        assert!(
            metadata.body.contains(moved),
            "the libraries' own metadata options are Metadata's: {moved}: {}",
            metadata.body
        );
    }
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn media_management_adds_and_removes_root_folders(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings", &cookie, None).await;
    assert!(
        html::has_link(&page.body, "/settings/mediamanagement"),
        "{}",
        page.body
    );

    let refused = signed_in(
        &app,
        "POST",
        "/settings/mediamanagement/rootfolder",
        &cookie,
        Some("path=%2Fno%2Fsuch%2Ffolder"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(refused.body.contains("alert danger"), "{}", refused.body);
    assert_eq!(
        html::input_value(&refused.body, "path").as_deref(),
        Some("/no/such/folder"),
        "the path stays in the box"
    );

    let disk = tempfile::tempdir().unwrap();
    std::fs::create_dir(disk.path().join("Unmapped Show")).unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    let added = signed_in(
        &app,
        "POST",
        "/settings/mediamanagement/rootfolder",
        &cookie,
        Some(&format!("path={}", root.replace('/', "%2F"))),
    )
    .await;
    assert_eq!(
        added.location.as_deref(),
        Some("/settings/mediamanagement/series?notice=added")
    );
    let page = signed_in(
        &app,
        "GET",
        "/settings/mediamanagement/series?notice=added",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("Root folder added.") && page.body.contains(&root),
        "{}",
        page.body
    );
    assert!(
        html::has_text(&page.body, "td", "numeric", "1"),
        "one unmapped folder: {}",
        page.body
    );
    let id = api_json(&app, "/api/v5/rootfolder").await[0]["id"].clone();
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/mediamanagement/rootfolder/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/mediamanagement/series?notice=deleted")
    );
    assert_eq!(api_json(&app, "/api/v5/rootfolder").await, json!([]));
}

/// The status the API gives `key` for `GET uri`.
async fn api_status_with(app: &Router, key: &str, uri: &str) -> StatusCode {
    let request = Request::get(uri)
        .header("X-Api-Key", key)
        .body(Body::empty())
        .unwrap();
    app.clone().oneshot(request).await.unwrap().status()
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_limited_api_key_is_made_replaced_and_removed_at_once(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/general", &cookie, None).await;
    assert!(
        page.body.contains("Make Key"),
        "no limited key yet: {}",
        page.body
    );

    let made = signed_in(
        &app,
        "POST",
        "/settings/general/limitedkey",
        &cookie,
        Some("action=new"),
    )
    .await;
    assert_eq!(
        made.location.as_deref(),
        Some("/settings/general?notice=limitedKey")
    );
    let first = denkeeper_db::host_settings::limited_api_key(&pool)
        .await
        .unwrap()
        .expect("a limited key was stored");
    let page = signed_in(&app, "GET", "/settings/general", &cookie, None).await;
    assert!(
        page.body.contains(first.expose()),
        "the limited key is shown"
    );
    assert_eq!(
        api_status_with(&app, first.expose(), "/api/v5/series").await,
        StatusCode::OK,
        "it reads at once"
    );
    assert_eq!(
        api_status_with(&app, first.expose(), "/api/v5/settings/general").await,
        StatusCode::FORBIDDEN,
        "it can't read settings"
    );
    // The calendar's iCal links carry it, not the full key (S7).
    let calendar = signed_in(&app, "GET", "/calendar", &cookie, None).await;
    assert!(
        calendar
            .body
            .contains(&format!("Sonarr.ics?apikey={}", first.expose()))
            && !calendar.body.contains(&"k".repeat(32)),
        "the feed links use the limited key: {}",
        calendar.body
    );

    signed_in(
        &app,
        "POST",
        "/settings/general/limitedkey",
        &cookie,
        Some("action=new"),
    )
    .await;
    let second = denkeeper_db::host_settings::limited_api_key(&pool)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(first, second, "a new key replaces the old");
    assert_eq!(
        api_status_with(&app, first.expose(), "/api/v5/series").await,
        StatusCode::UNAUTHORIZED,
        "the old key stops"
    );
    assert_eq!(
        api_status_with(&app, second.expose(), "/api/v5/series").await,
        StatusCode::OK,
        "the new key works"
    );

    let removed = signed_in(
        &app,
        "POST",
        "/settings/general/limitedkey",
        &cookie,
        Some("action=remove"),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/general?notice=limitedKeyRemoved")
    );
    assert_eq!(
        denkeeper_db::host_settings::limited_api_key(&pool)
            .await
            .unwrap(),
        None,
        "removed"
    );
    assert_eq!(
        api_status_with(&app, second.expose(), "/api/v5/series").await,
        StatusCode::UNAUTHORIZED,
        "the removed key stops"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn general_settings_change_sign_in_and_the_account(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let other_browser = sign_in(&app, true).await;
    let page = signed_in(&app, "GET", "/settings/general", &cookie, None).await;
    assert!(page.body.contains(&"k".repeat(32)), "the API key is shown");
    assert!(
        page.body.contains("configuration file"),
        "this app's key isn't the stored one: {}",
        page.body
    );
    assert_eq!(
        html::selected_option(&page.body, "method")
            .map(|(value, _)| value)
            .as_deref(),
        Some("forms"),
        "{}",
        page.body
    );

    // Security.
    let saved = signed_in(
        &app,
        "POST",
        "/settings/general/security",
        &cookie,
        Some("method=forms&required=disabledForLocalAddresses"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/general?notice=security")
    );
    let mut call = Call::get("/series");
    call.peer = LOCAL;
    call.host = "192.168.1.5:8989";
    assert_eq!(
        send(&app, call).await.status,
        StatusCode::OK,
        "local addresses skip sign-in now"
    );
    let bad = signed_in(
        &app,
        "POST",
        "/settings/general/security",
        &cookie,
        Some("method=none&required=enabled"),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        denkeeper_db::auth::auth_settings(&pool)
            .await
            .unwrap()
            .method,
        "forms",
        "unchanged"
    );

    // Account: the current password is needed, then the change signs out
    // the other browser but not this one.
    let wrong = signed_in(&app, "POST", "/settings/general/account", &cookie,
        Some("username=owner&currentPassword=nope&newPassword=new-secret-1&confirmPassword=new-secret-1")).await;
    assert_eq!(wrong.status, StatusCode::BAD_REQUEST);
    assert!(
        wrong.body.contains("The current password is wrong."),
        "a wrong current password is refused with a reason: {}",
        wrong.body
    );
    let mismatch = signed_in(
        &app,
        "POST",
        "/settings/general/account",
        &cookie,
        Some(&format!(
            "username=owner&currentPassword={}&newPassword=a&confirmPassword=b",
            PASSWORD.replace(' ', "+")
        )),
    )
    .await;
    assert!(
        mismatch.body.contains("The new passwords don&#39;t match."),
        "mismatched new passwords are refused with a reason: {}",
        mismatch.body
    );
    let changed = signed_in(&app, "POST", "/settings/general/account", &cookie,
        Some(&format!("username=owner&currentPassword={}&newPassword=new-secret-1&confirmPassword=new-secret-1", PASSWORD.replace(' ', "+")))).await;
    assert_eq!(
        changed.location.as_deref(),
        Some("/settings/general?notice=account"),
        "{}",
        changed.body
    );
    assert_eq!(
        signed_in(&app, "GET", "/series", &cookie, None)
            .await
            .status,
        StatusCode::OK,
        "this browser stays in"
    );
    assert_eq!(
        signed_in(&app, "GET", "/series", &other_browser, None)
            .await
            .status,
        StatusCode::SEE_OTHER,
        "others are out"
    );
    let old = send(
        &app,
        Call::post(
            "/login",
            &format!("username=owner&password={}", PASSWORD.replace(' ', "+")),
        ),
    )
    .await;
    assert_eq!(old.status, StatusCode::UNAUTHORIZED);
    let new = send(
        &app,
        Call::post("/login", "username=owner&password=new-secret-1"),
    )
    .await;
    assert_eq!(new.status, StatusCode::SEE_OTHER);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn naming_settings_are_shown_with_examples_and_saved(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(
        &app,
        "GET",
        "/settings/mediamanagement/series",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("Episode Naming") && page.body.contains("Season 1</code>"),
        "{}",
        page.body
    );
    let fields = "colonReplacementFormat=4&multiEpisodeStyle=5&dailyEpisodeFormat=%7BAir-Date%7D&animeEpisodeFormat=%7BSeries+Title%7D+-+S%7Bseason%3A00%7DE%7Bepisode%3A00%7D&seriesFolderFormat=%7BSeries+Title%7D&seasonFolderFormat=Season+%7Bseason%7D&specialsFolderFormat=Specials";
    let refused = signed_in(
        &app,
        "POST",
        "/settings/mediamanagement/naming",
        &cookie,
        Some(&format!(
            "renameEpisodes=on&standardEpisodeFormat=%7BSeries+Title%7D&{fields}"
        )),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused
            .body
            .contains("Must contain season and episode numbers OR Original Title"),
        "{}",
        refused.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/mediamanagement/naming",
        &cookie,
        Some(&format!(
            "renameEpisodes=on&replaceIllegalCharacters=on&standardEpisodeFormat=%7BSeries.Title%7D.S%7Bseason%3A00%7DE%7Bepisode%3A00%7D&{fields}"
        )),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/mediamanagement/series?notice=naming"),
        "{}",
        saved.body
    );
    let (rename, format): (bool, String) =
        sqlx::query_as("SELECT rename_episodes, standard_episode_format FROM naming_config")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(rename, "saving the naming form turns episode renaming on");
    assert_eq!(format, "{Series.Title}.S{season:00}E{episode:00}");
    let page = signed_in(
        &app,
        "GET",
        "/settings/mediamanagement/series",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("The.Series.Title&#39;s!.S01E01")
            || page.body.contains("The.Series.Title's!.S01E01"),
        "{}",
        page.body
    );
}

/// Settings > Metadata (D229): one row per kind of consumer, all the
/// libraries' together, and one form with a box per library that has it
/// and each library's own settings, saved through each library's API.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn kodi_metadata_is_turned_on_from_the_metadata_page(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let page = signed_in(&app, "GET", "/settings/metadata", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    // Sonarr's Kodi, Plex, Roksbox and WDTV, Radarr's Emby (Legacy), the
    // libraries' Kodi, Roksbox and WDTV listed once each.
    assert!(
        html::has_text(&page.body, "span", "count", "5")
            && page.body.matches(">Kodi (XBMC) / Emby</a>").count() == 1
            && page.body.contains("Emby (Legacy)")
            && page.body.contains("Disabled"),
        "{}",
        page.body
    );
    for label in ["Shows", "Movies", "Music"] {
        assert!(
            page.body
                .contains(&format!(r#"<span class="badge muted">{label}</span>"#)),
            "{label} has consumers, all off: {}",
            page.body
        );
    }
    assert!(
        !page.body.contains("Add Metadata") && !page.body.contains("/delete"),
        "one per implementation: nothing to add or remove"
    );
    assert!(
        html::has_link(&page.body, "/settings/metadata"),
        "in the sidebar"
    );

    let id_of = |consumers: &Value, implementation: &str| -> i64 {
        consumers
            .as_array()
            .unwrap()
            .iter()
            .find(|consumer| consumer["implementation"] == implementation)
            .unwrap()["id"]
            .as_i64()
            .unwrap()
    };
    let shows_kodi = id_of(&api_json(&app, "/api/v5/metadata").await, "XbmcMetadata");
    let movie_kodi = id_of(&api_json(&app, "/api/v3/metadata").await, "XbmcMetadata");
    let music_kodi = id_of(&api_json(&app, "/api/v1/metadata").await, "XbmcMetadata");
    for id in [shows_kodi, movie_kodi] {
        let form = signed_in(
            &app,
            "GET",
            &format!("/settings/metadata/{id}"),
            &cookie,
            None,
        )
        .await;
        assert!(
            form.body.contains("Series Metadata")
                && form.body.contains("Episode Images")
                && form.body.contains("Use movie.nfo")
                && form.body.contains("Movie Metadata Language")
                && form.body.contains(r#"name="enable.series""#)
                && form.body.contains(r#"name="enable.movies""#)
                && form.body.contains(r#"name="enable.music""#)
                && form
                    .body
                    .contains(&format!(r#"name="id.music" value="{music_kodi}""#)),
            "any library's Kodi opens the one form: {}",
            form.body
        );
    }

    let posted = format!(
        "implementation=XbmcMetadata&intent=save\
         &id.series={shows_kodi}&id.movies={movie_kodi}&id.music={music_kodi}\
         &enable.series=on&series.field.seriesMetadata=on&series.field.episodeMetadata=on\
         &enable.movies=on&movies.field.movieMetadata=on&movies.field.movieMetadataLanguage=2\
         &movies.field.movieImages=on"
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/metadata/save",
        &cookie,
        Some(&posted),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/metadata?notice=saved"),
        "{}",
        saved.body
    );
    let find = |consumers: &Value, id: i64| -> Value {
        consumers
            .as_array()
            .unwrap()
            .iter()
            .find(|consumer| consumer["id"] == id)
            .unwrap()
            .clone()
    };
    let value = |consumer: &Value, name: &str| {
        consumer["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|field| field["name"] == name)
            .map(|field| field["value"].clone())
    };
    let kodi = find(&api_json(&app, "/api/v5/metadata").await, shows_kodi);
    assert_eq!(kodi["enable"], true, "ticked for the shows");
    assert_eq!(value(&kodi, "seriesMetadata"), Some(json!(true)));
    assert_eq!(
        value(&kodi, "seriesImages"),
        Some(json!(false)),
        "unchecked"
    );
    let kodi = find(&api_json(&app, "/api/v3/metadata").await, movie_kodi);
    assert_eq!(kodi["enable"], true, "ticked for the movies");
    assert_eq!(value(&kodi, "useMovieNfo"), Some(json!(false)), "unchecked");
    assert_eq!(
        value(&kodi, "movieMetadataLanguage"),
        Some(json!(2)),
        "French"
    );
    let kodi = find(&api_json(&app, "/api/v1/metadata").await, music_kodi);
    assert_eq!(kodi["enable"], false, "not ticked for the music");

    let page = signed_in(&app, "GET", "/settings/metadata", &cookie, None).await;
    assert!(
        page.body
            .contains(r#"<span class="badge success">Shows</span>"#)
            && page
                .body
                .contains(r#"<span class="badge success">Movies</span>"#),
        "the list says where it is on: {}",
        page.body
    );

    // A kind only one library has: the music's WDTV alone is posted, and
    // the other libraries' WDTV is left as it was.
    let music_wdtv = id_of(&api_json(&app, "/api/v1/metadata").await, "WdtvMetadata");
    let shows_wdtv = id_of(&api_json(&app, "/api/v5/metadata").await, "WdtvMetadata");
    let form = signed_in(
        &app,
        "GET",
        &format!("/settings/metadata/{music_wdtv}"),
        &cookie,
        None,
    )
    .await;
    assert!(form.body.contains("Track Metadata"), "{}", form.body);
    let posted =
        format!("implementation=WdtvMetadata&intent=save&id.music={music_wdtv}&enable.music=on");
    let saved = signed_in(
        &app,
        "POST",
        "/settings/metadata/save",
        &cookie,
        Some(&posted),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/metadata?notice=saved"),
        "{}",
        saved.body
    );
    let wdtv = find(&api_json(&app, "/api/v1/metadata").await, music_wdtv);
    assert_eq!(wdtv["enable"], true);
    assert_eq!(wdtv["fields"][0]["value"], false, "trackMetadata unchecked");
    let wdtv = find(&api_json(&app, "/api/v5/metadata").await, shows_wdtv);
    assert_eq!(wdtv["enable"], false, "not posted: not changed");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn options_pages_save_through_the_settings_api(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let indexers = signed_in(&app, "GET", "/settings/indexers", &cookie, None).await;
    assert!(
        html::has_link_text(&indexers.body, "/settings/indexers/options", "Options"),
        "{}",
        indexers.body
    );
    let page = signed_in(&app, "GET", "/settings/indexers/options", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("Minimum Age")
            && html::input_value(&page.body, "rssSyncInterval").as_deref() == Some("15"),
        "{}",
        page.body
    );
    let refused = signed_in(
        &app,
        "POST",
        "/settings/indexers/options",
        &cookie,
        Some("minimumAge=0&retention=30&maximumSize=0&rssSyncInterval=5"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused.body.contains("danger-text"),
        "the error by its field: {}",
        refused.body
    );
    assert_eq!(
        html::input_value(&refused.body, "retention").as_deref(),
        Some("30"),
        "what was posted stays"
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/indexers/options",
        &cookie,
        Some(
            "minimumAge=0&retention=30&maximumSize=0&rssSyncInterval=60\
             &availabilityDelay=3&whitelistedHardcodedSubs=eng&allowHardcodedSubs=on",
        ),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/indexers/options?notice=saved")
    );
    let stored = api_json(&app, "/api/v5/settings/indexer").await;
    assert_eq!(
        (
            stored["retention"].clone(),
            stored["rssSyncInterval"].clone()
        ),
        (json!(30), json!(60))
    );
    let movies = api_json(&app, "/api/v3/config/indexer").await;
    assert_eq!(
        (
            movies["availabilityDelay"].clone(),
            movies["whitelistedHardcodedSubs"].clone(),
            movies["allowHardcodedSubs"].clone(),
            movies["preferIndexerFlags"].clone(),
        ),
        (json!(3), json!("eng"), json!(true), json!(false)),
        "the movies' options are on the same page"
    );

    let saved = signed_in(
        &app,
        "POST",
        "/settings/downloadclients/options",
        &cookie,
        Some(
            "downloadClientWorkingFolders=_UNPACK_&autoRedownloadFailed=on&stalledDownloadMinutes=90",
        ),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/downloadclients/options?notice=saved")
    );
    let stored = api_json(&app, "/api/v5/settings/downloadclient").await;
    assert_eq!(stored["enableCompletedDownloadHandling"], false, "unticked");
    assert_eq!(stored["downloadClientWorkingFolders"], "_UNPACK_");
    assert!(
        stored.get("stalledDownloadMinutes").is_none(),
        "Denkeeper's own setting stays out of Sonarr's resource"
    );
    assert_eq!(
        denkeeper_db::downloads::stalled_download_minutes(&pool)
            .await
            .unwrap(),
        90
    );
    assert!(
        !denkeeper_db::downloads::remove_deleted_downloads(&pool)
            .await
            .unwrap(),
        "unticked: deleted items' downloads are kept"
    );
    let shown = signed_in(
        &app,
        "GET",
        "/settings/downloadclients/options",
        &cookie,
        None,
    )
    .await;
    assert!(
        shown.body.contains("Fail Stalled Downloads After") && shown.body.contains("value=\"90\""),
        "{}",
        shown.body
    );
    let refused = signed_in(
        &app,
        "POST",
        "/settings/downloadclients/options",
        &cookie,
        Some("downloadClientWorkingFolders=_UNPACK_&stalledDownloadMinutes=99999"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(refused.body.contains("from 0 to 10080"), "{}", refused.body);
    assert_eq!(
        denkeeper_db::downloads::stalled_download_minutes(&pool)
            .await
            .unwrap(),
        90,
        "unchanged"
    );

    let media = signed_in(&app, "GET", "/settings/mediamanagement", &cookie, None).await;
    assert!(
        media.body.contains("Rescan Folder after Refresh"),
        "{}",
        media.body
    );
    let refused = signed_in(
        &app,
        "POST",
        "/settings/mediamanagement",
        &cookie,
        Some(
            "recycleBin=%2Fnowhere%2Fbin&recycleBinCleanupDays=7&minimumFreeSpaceWhenImporting=100",
        ),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert!(
        !denkeeper_server::media_settings::hardlinks_only(&pool)
            .await
            .unwrap(),
        "refused: nothing saved, and off by default"
    );
    // A mask upstream's `FolderChmodValidator` refuses is shown by its field.
    let refused = signed_in(
        &app,
        "POST",
        "/settings/mediamanagement",
        &cookie,
        Some("chmodFolder=75x&recycleBinCleanupDays=7&minimumFreeSpaceWhenImporting=100"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert!(
        refused
            .body
            .contains("Must contain a valid Unix permissions octal"),
        "{}",
        refused.body
    );
    let stored = api_json(&app, "/api/v5/settings/mediamanagement").await;
    assert_eq!(stored["chmodFolder"], "755", "refused: the default kept");
    // Hardlinks Only (D191), kept beside upstream's options.
    let saved = signed_in(
        &app,
        "POST",
        "/settings/mediamanagement",
        &cookie,
        Some("copyUsingHardlinks=on&hardlinksOnly=on&recycleBinCleanupDays=7&minimumFreeSpaceWhenImporting=100"),
    )
    .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    assert!(
        denkeeper_server::media_settings::hardlinks_only(&pool)
            .await
            .unwrap(),
        "saving the options turns hardlinks-only on"
    );
    let stored = api_json(&app, "/api/v5/settings/mediamanagement").await;
    assert!(
        stored.get("hardlinksOnly").is_none(),
        "not in Sonarr's resource"
    );
    assert_eq!(stored["copyUsingHardlinks"], true);
    let shown = signed_in(&app, "GET", "/settings/mediamanagement", &cookie, None).await;
    assert!(shown.body.contains("Hardlinks Only"), "{}", shown.body);

    let ui = signed_in(&app, "GET", "/settings/ui", &cookie, None).await;
    assert_eq!(ui.status, StatusCode::OK);
    assert!(
        ui.body.contains(r#"<html lang="en" data-theme="auto">"#),
        "upstream's defaults: Auto, full colour (D125): {}",
        ui.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/ui",
        &cookie,
        Some("firstDayOfWeek=1&shortDateFormat=YYYY-MM-DD&longDateFormat=dddd%2C+D+MMMM+YYYY&timeFormat=HH%3Amm&theme=dark&headerColor=gradient&enableColorImpairedMode=on&calendarWeekColumnHeader=ddd+D%2FM"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/ui?notice=saved"),
        "{}",
        saved.body
    );
    let stored = api_json(&app, "/api/v5/settings/ui").await;
    assert_eq!(stored["firstDayOfWeek"], 1);
    assert_eq!(stored["shortDateFormat"], "YYYY-MM-DD");
    let styled =
        r#"<html lang="en" data-theme="dark" data-header-color="gradient" data-color-impaired>"#;
    let series = signed_in(&app, "GET", "/series", &cookie, None).await;
    assert!(series.body.contains(styled), "{}", series.body);
    let login = send(&app, Call::get("/login")).await;
    assert!(login.body.contains(styled), "{}", login.body);
}

/// Denkeeper's own: downloads waiting for removal go on the client's seed
/// goal, off by default and kept out of Sonarr's resource.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_seed_goal_removal_of_waiting_downloads_is_a_setting(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    assert!(
        !denkeeper_db::downloads::remove_awaiting_on_seed_goal(&pool)
            .await
            .expect("the setting"),
        "off by default"
    );
    let page = signed_in(
        &app,
        "GET",
        "/settings/downloadclients/options",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body
            .contains("Downloads not imported as upgrades: remove after the client")
            && page.body.contains(r#"name="removeAwaitingOnSeedGoal""#),
        "{}",
        page.body
    );

    let saved = signed_in(
        &app,
        "POST",
        "/settings/downloadclients/options",
        &cookie,
        Some("downloadClientWorkingFolders=_UNPACK_&removeAwaitingOnSeedGoal=on"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/downloadclients/options?notice=saved")
    );
    assert!(
        denkeeper_db::downloads::remove_awaiting_on_seed_goal(&pool)
            .await
            .expect("the setting"),
        "ticked"
    );
    let stored = api_json(&app, "/api/v5/settings/downloadclient").await;
    assert!(
        stored.get("removeAwaitingOnSeedGoal").is_none(),
        "Denkeeper's own setting stays out of Sonarr's resource"
    );

    signed_in(
        &app,
        "POST",
        "/settings/downloadclients/options",
        &cookie,
        Some("downloadClientWorkingFolders=_UNPACK_"),
    )
    .await;
    assert!(
        !denkeeper_db::downloads::remove_awaiting_on_seed_goal(&pool)
            .await
            .expect("the setting"),
        "unticked"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn media_management_options_save_the_movies_and_the_musics_own(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    // Options only the APIs set (stored only, D171, D177): a save from the
    // page keeps them.
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"movieFileDate": "cinemas", "autoRenameFolders": true,
                "watchLibraryForChanges": false}),
    )
    .await
    .unwrap();

    // Each tab shows its own options, and only those (D269).
    for (page, own, others) in [
        (
            "/settings/mediamanagement",
            &[
                r#"name="recycleBin""#,
                r#"name="hardlinksOnly""#,
                r#"name="rescanAfterRefresh""#,
            ][..],
            &[
                r#"name="createEmptySeriesFolders""#,
                r#"name="createEmptyMovieFolders""#,
                r#"name="allowFingerprinting""#,
            ][..],
        ),
        (
            "/settings/mediamanagement/series/options",
            &[
                r#"name="createEmptySeriesFolders""#,
                r#"name="fileDate""#,
                r#"name="seasonPackFill""#,
            ][..],
            &[r#"name="recycleBin""#, r#"name="hardlinksOnly""#][..],
        ),
        (
            "/settings/movies/options",
            &[
                r#"name="createEmptyMovieFolders""#,
                r#"name="autoUnmonitorPreviouslyDownloadedMovies""#,
            ][..],
            &[r#"name="recycleBin""#, r#"name="createEmptySeriesFolders""#][..],
        ),
        (
            "/settings/music/options",
            &[
                r#"name="createEmptyArtistFolders""#,
                r#"name="allowFingerprinting""#,
                r#"name="fileDate""#,
            ][..],
            &[r#"name="recycleBin""#, r#"name="createEmptyMovieFolders""#][..],
        ),
    ] {
        let shown = signed_in(&app, "GET", page, &cookie, None).await;
        assert_eq!(shown.status, StatusCode::OK, "{page}: {}", shown.body);
        for name in own {
            assert!(
                shown.body.contains(name),
                "{page} shows {name}: {}",
                shown.body
            );
        }
        for name in others {
            assert!(
                !shown.body.contains(name),
                "{page} leaves {name} to its tab: {}",
                shown.body
            );
        }
    }

    let save = async |page: &str, form: &str| {
        let saved = signed_in(&app, "POST", page, &cookie, Some(form)).await;
        assert_eq!(
            saved.location,
            Some(format!("{page}?notice=saved")),
            "{page} saved: {}",
            saved.body
        );
    };
    save(
        "/settings/mediamanagement/series/options",
        "createEmptySeriesFolders=on&fileDate=utcAirDate&seasonPackFill=off&seasonPackFillHours=24&seedMarginDays=7",
    )
    .await;
    save(
        "/settings/mediamanagement",
        "recycleBinCleanupDays=7&minimumFreeSpaceWhenImporting=100&copyUsingHardlinks=on&hardlinksOnly=on",
    )
    .await;
    let shows = api_json(&app, "/api/v5/settings/mediamanagement").await;
    assert_eq!(
        (
            shows["fileDate"].clone(),
            shows["createEmptySeriesFolders"].clone()
        ),
        (json!("utcAirDate"), json!(true)),
        "the series' options, not undone by the All tab's save after them"
    );
    save(
        "/settings/mediamanagement/series/options",
        "fileDate=localAirDate&seasonPackFill=off&seasonPackFillHours=24&seedMarginDays=7",
    )
    .await;
    assert!(
        denkeeper_server::media_settings::hardlinks_only(&pool)
            .await
            .unwrap(),
        "the series' save leaves the All tab's Hardlinks Only on"
    );
    assert_eq!(
        api_json(&app, "/api/v5/settings/mediamanagement").await["copyUsingHardlinks"],
        true,
        "and its hardlinks"
    );
    save("/settings/movies/options", "createEmptyMovieFolders=on").await;
    save(
        "/settings/music/options",
        "createEmptyArtistFolders=on&autoUnmonitorPreviouslyDownloadedTracks=on\
         &allowFingerprinting=never&fileDate=albumReleaseDate",
    )
    .await;
    assert_eq!(
        api_json(&app, "/api/v5/settings/mediamanagement").await["fileDate"],
        "localAirDate",
        "the shows' file date, not undone by the movies' and the music's saves after it"
    );
    let movies = api_json(&app, "/api/v3/config/mediamanagement").await;
    assert_eq!(
        (
            movies["createEmptyMovieFolders"].clone(),
            movies["autoUnmonitorPreviouslyDownloadedMovies"].clone(),
            movies["fileDate"].clone(),
            movies["autoRenameFolders"].clone(),
        ),
        (json!(true), json!(false), json!("cinemas"), json!(true)),
        "the movies' own options saved, the stored-only ones kept: {movies}"
    );
    let music = api_json(&app, "/api/v1/config/mediamanagement").await;
    assert_eq!(
        (
            music["createEmptyArtistFolders"].clone(),
            music["autoUnmonitorPreviouslyDownloadedTracks"].clone(),
            music["allowFingerprinting"].clone(),
            music["fileDate"].clone(),
            music["watchLibraryForChanges"].clone(),
        ),
        (
            json!(true),
            json!(true),
            json!("never"),
            json!("albumReleaseDate"),
            json!(false),
        ),
        "the music's own options saved, the stored-only one kept: {music}"
    );
    assert_eq!(
        denkeeper_server::media_settings::movie_media_management(&pool)
            .await
            .unwrap(),
        denkeeper_server::media_settings::MovieMediaSettings {
            auto_unmonitor_previously_downloaded_movies: false,
            create_empty_movie_folders: true,
        },
        "as the movies read them"
    );
    let read = denkeeper_server::media_settings::music_media_management(&pool)
        .await
        .unwrap();
    assert!(
        read.create_empty_artist_folders && read.album_release_date,
        "as the music reads them: {read:?}"
    );

    let movie_page = signed_in(&app, "GET", "/settings/movies/options", &cookie, None).await;
    let music_page = signed_in(&app, "GET", "/settings/music/options", &cookie, None).await;
    assert!(
        html::input_value(&movie_page.body, "createEmptyMovieFolders").as_deref() == Some("on")
            && html::checkbox_checked(&movie_page.body, "createEmptyMovieFolders") == Some(true)
            && html::selected_option(&music_page.body, "fileDate")
                .is_some_and(|(value, _)| value == "albumReleaseDate"),
        "the saved values shown: {} {}",
        movie_page.body,
        music_page.body
    );

    // Unticked, a movie option is off again; the music's choice changes.
    save("/settings/movies/options", "").await;
    save(
        "/settings/music/options",
        "allowFingerprinting=allFiles&fileDate=albumReleaseDate",
    )
    .await;
    let movies = api_json(&app, "/api/v3/config/mediamanagement").await;
    assert_eq!(movies["createEmptyMovieFolders"], false, "unticked");
    let music = api_json(&app, "/api/v1/config/mediamanagement").await;
    assert_eq!(music["allowFingerprinting"], "allFiles", "{music}");

    // Lidarr's resource refuses a file date of its own; the page says so.
    let refused = signed_in(
        &app,
        "POST",
        "/settings/music/options",
        &cookie,
        Some("allowFingerprinting=allFiles&fileDate=localAirDate"),
    )
    .await;
    assert!(
        refused.location.is_none() && refused.body.contains("Invalid fileDate"),
        "{}",
        refused.body
    );
    let music = api_json(&app, "/api/v1/config/mediamanagement").await;
    assert_eq!(music["fileDate"], "albumReleaseDate", "refused: kept");

    // A shared option gone bad (its recycle bin taken away) stops a
    // library's save too; the page names it and where it is (D269).
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"recycleBin": "/nowhere/denkeeper-recycle-bin"}),
    )
    .await
    .unwrap();
    let refused = signed_in(
        &app,
        "POST",
        "/settings/movies/options",
        &cookie,
        Some("createEmptyMovieFolders=on"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert!(
        refused
            .body
            .contains("(Recycling Bin, on Media Management&#39;s All tab)")
            || refused
                .body
                .contains("(Recycling Bin, on Media Management's All tab)"),
        "{}",
        refused.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_naming_is_shown_with_examples_and_saved(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let settings = signed_in(&app, "GET", "/settings/music", &cookie, None).await;
    assert!(
        html::has_link(&settings.body, "/settings/music/naming"),
        "{}",
        settings.body
    );
    let naming = signed_in(&app, "GET", "/settings/music/naming", &cookie, None).await;
    assert_eq!(naming.status, StatusCode::OK, "{}", naming.body);
    assert!(naming.body.contains("Rename Tracks"), "{}", naming.body);
    assert_eq!(
        html::selected_option(&naming.body, "colonReplacementFormat")
            .map(|(value, _)| value)
            .as_deref(),
        Some("4"),
        "Lidarr's smart replace: {}",
        naming.body
    );
    assert!(
        naming.body.contains("Example: <code>The Artist Name"),
        "{}",
        naming.body
    );
    let empty = signed_in(
        &app,
        "POST",
        "/settings/music/naming",
        &cookie,
        Some("renameTracks=on&colonReplacementFormat=1&standardTrackFormat=&multiDiscTrackFormat=%7Btrack%3A00%7D+%7BTrack+Title%7D&artistFolderFormat=%7BArtist+Name%7D"),
    )
    .await;
    assert_eq!(empty.status, StatusCode::OK);
    assert!(empty.body.contains("StandardTrackFormat"), "{}", empty.body);
    assert!(empty.body.contains("No valid example"), "{}", empty.body);
    let saved = signed_in(
        &app,
        "POST",
        "/settings/music/naming",
        &cookie,
        Some("renameTracks=on&replaceIllegalCharacters=on&colonReplacementFormat=1&standardTrackFormat=%7BAlbum+Title%7D%2F%7Btrack%3A00%7D+-+%7BTrack+Title%7D&multiDiscTrackFormat=%7BAlbum+Title%7D%2F%7Bmedium%3A0%7D-%7Btrack%3A00%7D+-+%7BTrack+Title%7D&artistFolderFormat=%7BArtist+Name%7D"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/music/naming?notice=saved"),
        "{}",
        saved.body
    );
    let stored = api_json(&app, "/api/v1/config/naming").await;
    assert_eq!(stored["renameTracks"], true);
    assert_eq!(stored["colonReplacementFormat"], 1);
    assert_eq!(
        stored["standardTrackFormat"],
        "{Album Title}/{track:00} - {Track Title}"
    );
    let shown = signed_in(
        &app,
        "GET",
        "/settings/music/naming?notice=saved",
        &cookie,
        None,
    )
    .await;
    assert!(shown.body.contains("Naming saved."), "{}", shown.body);
    assert_eq!(
        html::selected_option(&shown.body, "colonReplacementFormat")
            .map(|(value, _)| value)
            .as_deref(),
        Some("1"),
        "{}",
        shown.body
    );
}

/// Denkeeper's own Use Reflinks (D216): off by default, saved on the
/// options page beside Sonarr's resource, and kept by a client's PUT of
/// that resource.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn use_reflinks_is_a_setting_kept_beside_sonarrs_resource(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = "/settings/mediamanagement";
    let shown = signed_in(&app, "GET", page, &cookie, None).await;
    assert!(shown.body.contains("Use Reflinks"), "{}", shown.body);
    assert!(
        !denkeeper_server::media_settings::use_reflinks(&pool)
            .await
            .unwrap(),
        "off by default"
    );
    let saved = signed_in(
        &app,
        "POST",
        page,
        &cookie,
        Some("copyUsingHardlinks=on&useReflinks=on&recycleBinCleanupDays=7&minimumFreeSpaceWhenImporting=100"),
    )
    .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    assert!(
        denkeeper_server::media_settings::use_reflinks(&pool)
            .await
            .unwrap(),
        "saving the options turns reflinks on"
    );
    let stored = api_json(&app, "/api/v5/settings/mediamanagement").await;
    assert!(
        stored.get("useReflinks").is_none(),
        "not in Sonarr's resource: {stored}"
    );
    let request = Request::put("/api/v5/settings/mediamanagement/1")
        .header("X-Api-Key", "k".repeat(32))
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(Body::from(stored.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(
        response.status(),
        StatusCode::ACCEPTED,
        "saved through the API"
    );
    assert!(
        denkeeper_server::media_settings::use_reflinks(&pool)
            .await
            .unwrap(),
        "an upstream PUT keeps Denkeeper's own option"
    );
    // Unticked on the page, it goes off.
    let saved = signed_in(
        &app,
        "POST",
        page,
        &cookie,
        Some("copyUsingHardlinks=on&recycleBinCleanupDays=7&minimumFreeSpaceWhenImporting=100"),
    )
    .await;
    assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
    assert!(
        !denkeeper_server::media_settings::use_reflinks(&pool)
            .await
            .unwrap(),
        "saved off"
    );
}

/// D216: while Use Reflinks is on, the options page's button queues the
/// conversion, which replaces a library file hardlinked to a download by
/// a reflink where the filesystem (the build's own target folder,
/// whichever it is) makes them, and leaves both as they were where it
/// doesn't.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_reflink_button_converts_hardlinked_library_files(pool: PgPool) {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    const BUTTON: &str = "Replace hardlinked library files with reflinks";
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = "/settings/mediamanagement";
    let shown = signed_in(&app, "GET", page, &cookie, None).await;
    assert!(
        !shown.body.contains(BUTTON),
        "off: no button: {}",
        shown.body
    );
    let off = denkeeper_server::import::reflink_conversion::convert_hardlinks_to_reflinks(&pool)
        .await
        .unwrap();
    assert_eq!(
        off.as_deref(),
        Some("Use Reflinks is off: nothing converted"),
        "off: the command does nothing"
    );
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"useReflinks": true}),
    )
    .await
    .unwrap();
    let shown = signed_in(&app, "GET", page, &cookie, None).await;
    assert!(
        shown.body.contains(BUTTON),
        "on: the button: {}",
        shown.body
    );
    let queued = signed_in(
        &app,
        "POST",
        "/settings/mediamanagement/reflinks",
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        queued.location.as_deref(),
        Some("/system/tasks?queued=ConvertHardlinksToReflinks"),
        "{}",
        queued.body
    );

    // The command itself, on a library file hardlinked to a download.
    let disk = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let supported = denkeeper_test_support::fixtures::reflinks_in(disk.path());
    let series_folder = disk.path().join("Possible Agents");
    std::fs::create_dir_all(series_folder.join("Season 1")).unwrap();
    std::fs::create_dir_all(disk.path().join("downloads")).unwrap();
    let download = disk.path().join("downloads/e01.mkv");
    std::fs::write(&download, b"video").unwrap();
    std::fs::set_permissions(&download, std::fs::Permissions::from_mode(0o640)).unwrap();
    let library = series_folder.join("Season 1/e01.mkv");
    std::fs::hard_link(&download, &library).unwrap();
    let before = std::fs::metadata(&download).unwrap();
    let mut connection = pool.acquire().await.unwrap();
    let series = denkeeper_db::library::insert_series(
        &mut connection,
        &denkeeper_db::library::NewSeries {
            title: "Possible Agents".to_owned(),
            sort_title: "possible agents".to_owned(),
            clean_title: "possibleagents".to_owned(),
            title_slug: "possible-agents".to_owned(),
            path: series_folder.to_string_lossy().into_owned(),
            metadata_provider: denkeeper_db::library::MetadataProvider::Tmdb,
            series_type: denkeeper_db::library::SeriesType::Standard,
            quality_profile_id: 1,
            monitored: true,
            season_folder: true,
        },
    )
    .await
    .unwrap();
    denkeeper_db::library::insert_episode_file(
        &mut connection,
        &denkeeper_db::library::NewEpisodeFile {
            series_id: series,
            relative_path: "Season 1/e01.mkv".to_owned(),
            size: 5,
            scene_name: None,
            release_group: None,
            quality: json!({}),
        },
        &[],
    )
    .await
    .unwrap();
    drop(connection);
    let message =
        denkeeper_server::import::reflink_conversion::convert_hardlinks_to_reflinks(&pool)
            .await
            .unwrap();
    let after = std::fs::metadata(&download).unwrap();
    let converted = std::fs::metadata(&library).unwrap();
    assert_eq!(after.ino(), before.ino(), "the download keeps its inode");
    // A reflink made is recorded with the original's identity, which the
    // download keeps, so Activity > Cleanup keeps the download.
    let expected = if supported {
        vec![denkeeper_db::downloads::ReflinkedSource {
            library_path: library.to_string_lossy().into_owned(),
            source_dev: before.dev(),
            source_ino: before.ino(),
            source_size: before.len(),
            library_dev: converted.dev(),
            library_ino: converted.ino(),
        }]
    } else {
        Vec::new()
    };
    assert_eq!(
        denkeeper_db::downloads::reflinked_sources(&pool)
            .await
            .unwrap(),
        expected,
        "supported {supported}"
    );
    assert_eq!(std::fs::read(&library).unwrap(), b"video", "same bytes");
    if supported {
        assert_eq!(
            message.as_deref(),
            Some(
                "1 files converted to reflinks, 0 skipped (0 filesystems without reflinks), 0 failed"
            ),
            "supported here"
        );
        assert_ne!(converted.ino(), after.ino(), "a file of its own");
        assert_eq!(converted.nlink(), 1, "the library's file has one link");
        assert_eq!(after.nlink(), 1, "and so has the download's");
        assert_eq!(
            converted.mode() & 0o777,
            0o640,
            "the original's permissions"
        );
        assert_eq!(
            converted.modified().unwrap(),
            before.modified().unwrap(),
            "the original's time"
        );
        std::fs::write(&library, b"retagged").unwrap();
        assert_eq!(
            std::fs::read(&download).unwrap(),
            b"video",
            "writing the library's file leaves the download's"
        );
    } else {
        assert_eq!(
            message.as_deref(),
            Some(
                "0 files converted to reflinks, 1 skipped (1 filesystems without reflinks), 0 failed"
            ),
            "no reflinks here"
        );
        assert_eq!(converted.ino(), after.ino(), "still one file");
        assert_eq!(after.nlink(), 2, "both links stay");
    }
}
