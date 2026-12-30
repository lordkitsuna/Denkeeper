//! The movie calendar, its feed, and wanted.

use axum::body::{self, Body};
use axum::http::{Request, StatusCode};
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_test_support::app::KEY;
use denkeeper_test_support::fixtures::{MOVIE, tmdb_client};
use denkeeper_test_support::http::send;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

use crate::{SPEC, app, movie_details};

/// The calendar, its iCal feed and the Wanted lists (D154).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_calendar_feed_and_wanted(pool: PgPool) {
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let mut other = movie_details();
    other["id"] = json!(MOVIE + 1);
    other["imdb_id"] = json!("tt9100011");
    other["title"] = json!("Probable Heist");
    other["original_title"] = json!("Probable Heist");
    other["release_date"] = json!("2022-07-01");
    other["belongs_to_collection"] = Value::Null;
    other["release_dates"] = json!({"results": [{"iso_3166_1": "US", "release_dates": [
        {"type": 5, "release_date": "2022-07-01T00:00:00.000Z", "certification": "R"}]}]});
    tmdb.serve(&format!("/movie/{}", MOVIE + 1), other);
    let app = app(pool.clone(), Some(tmdb_client(&tmdb)));
    let spec: &Spec = &SPEC;
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    let tag = send(
        &app,
        "POST",
        "/api/v3/tag",
        Some(json!({"label": "heists"})),
    )
    .await;
    let tag_id = tag.body["id"].as_i64().unwrap();
    let first = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": movies_path,
                    "monitored": true, "tags": [tag_id]}),
        ),
    )
    .await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.body);
    let second = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE + 1, "qualityProfileId": 4, "rootFolderPath": movies_path,
                    "monitored": false}),
        ),
    )
    .await;
    assert_eq!(second.status, StatusCode::CREATED, "{}", second.body);
    let first_id = first.body["id"].as_i64().unwrap();
    let titles = |body: &Value| -> Vec<String> {
        body.as_array()
            .unwrap()
            .iter()
            .map(|movie| movie["title"].as_str().unwrap().to_owned())
            .collect()
    };

    // The calendar: a window, monitored ones unless asked, tags.
    let march = send(
        &app,
        "GET",
        "/api/v3/calendar?start=2021-03-01&end=2021-03-10",
        None,
    )
    .await;
    assert_eq!(march.status, StatusCode::OK, "{}", march.body);
    spec.check("get", "/api/v3/calendar", march.status, &march.body);
    assert_eq!(titles(&march.body), ["Possible Heist"]);
    let digital = send(
        &app,
        "GET",
        "/api/v3/calendar?start=2021-04-19T00:00:00Z&end=2021-04-21T00:00:00Z",
        None,
    )
    .await;
    assert_eq!(
        titles(&digital.body),
        ["Possible Heist"],
        "the digital release"
    );
    let july = "/api/v3/calendar?start=2022-06-30&end=2022-07-02";
    assert!(
        titles(&send(&app, "GET", july, None).await.body).is_empty(),
        "no release of the movie falls in early July"
    );
    let unmonitored = send(&app, "GET", &format!("{july}&unmonitored=true"), None).await;
    assert_eq!(titles(&unmonitored.body), ["Probable Heist"]);
    let both = send(
        &app,
        "GET",
        "/api/v3/calendar?start=2021-01-01&end=2022-12-31&unmonitored=true&tags=heists",
        None,
    )
    .await;
    assert_eq!(titles(&both.body), ["Possible Heist"], "by tag label");

    // The feed: an all-day event per release date.
    let feed = |query: &str| {
        let request = Request::get(format!("/feed/v3/calendar/Radarr.ics?apikey={KEY}&{query}"))
            .body(Body::empty())
            .unwrap();
        let app = app.clone();
        async move {
            let response = app.oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
            String::from_utf8(bytes.to_vec()).unwrap()
        }
    };
    // D182: days past chrono's dates are refused, not a panic.
    let far = app
        .clone()
        .oneshot(
            Request::get(format!(
                "/feed/v3/calendar/Radarr.ics?apikey={KEY}&futureDays=999999999"
            ))
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(far.status(), StatusCode::BAD_REQUEST);
    let text = feed("pastDays=4000&unmonitored=true").await;
    assert!(
        text.starts_with("BEGIN:VCALENDAR\r\nPRODID:-//radarr.video//Radarr//EN\r\nVERSION:2.0\r\nNAME:Radarr Movies Calendar\r\nX-WR-CALNAME:Radarr Movies Calendar\r\n"),
        "{text}"
    );
    let unfolded = text.replace("\r\n ", "");
    for line in [
        "SUMMARY:Possible Heist (Theatrical Release)",
        "SUMMARY:Possible Heist (Digital Release)",
        "SUMMARY:Probable Heist (Physical Release)",
        &format!("UID:Radarr_movie_{first_id}_cinemas"),
        "DTSTART;VALUE=DATE:20210305",
        "DTEND;VALUE=DATE:20210305",
        "DESCRIPTION:A crew plans one last job.",
    ] {
        assert!(unfolded.contains(&format!("{line}\r\n")), "{line}: {text}");
    }
    let physical = feed("pastDays=4000&unmonitored=true&releaseTypes=physicalRelease").await;
    assert_eq!(physical.matches("BEGIN:VEVENT").count(), 1, "{physical}");
    let monitored = feed("pastDays=4000").await;
    assert_eq!(monitored.matches("BEGIN:VEVENT").count(), 2, "{monitored}");

    // Wanted > Missing: movies without a file.
    let missing = send(&app, "GET", "/api/v3/wanted/missing", None).await;
    assert_eq!(missing.status, StatusCode::OK, "{}", missing.body);
    spec.check(
        "get",
        "/api/v3/wanted/missing",
        missing.status,
        &missing.body,
    );
    assert_eq!(missing.body["totalRecords"], 1);
    assert_eq!(missing.body["sortKey"], "movieMetadata.sortTitle");
    assert_eq!(titles(&missing.body["records"]), ["Possible Heist"]);
    let unmonitored = send(
        &app,
        "GET",
        "/api/v3/wanted/missing?monitored=false&sortKey=movieMetadata.year&sortDirection=descending",
        None,
    )
    .await;
    assert_eq!(titles(&unmonitored.body["records"]), ["Probable Heist"]);
    assert_eq!(unmonitored.body["sortDirection"], "descending");

    // Wanted > Cutoff Unmet: an HDTV-720p file under HD-1080p.
    let none = send(&app, "GET", "/api/v3/wanted/cutoff", None).await;
    assert_eq!(none.body["totalRecords"], 0);
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::movies::NewMovieFile {
        movie_id: i32::try_from(first_id).unwrap(),
        relative_path: "Possible Heist (2021) HDTV-720p.mkv".to_owned(),
        size: 5,
        scene_name: None,
        release_group: None,
        edition: None,
        original_file_path: None,
        indexer_flags: 0,
        indexer: None,
        quality_id: 4,
        revision_version: 1,
        revision_real: 0,
        revision_is_repack: false,
        languages: vec![1],
        media_info: None,
    }
    .insert(&mut connection)
    .await
    .unwrap();
    drop(connection);
    let cutoff = send(&app, "GET", "/api/v3/wanted/cutoff?page=1&pageSize=5", None).await;
    assert_eq!(cutoff.status, StatusCode::OK, "{}", cutoff.body);
    spec.check("get", "/api/v3/wanted/cutoff", cutoff.status, &cutoff.body);
    assert_eq!(titles(&cutoff.body["records"]), ["Possible Heist"]);
    assert_eq!(cutoff.body["pageSize"], 5);
    let missing = send(&app, "GET", "/api/v3/wanted/missing", None).await;
    assert_eq!(missing.body["totalRecords"], 0, "it has a file now");
}
