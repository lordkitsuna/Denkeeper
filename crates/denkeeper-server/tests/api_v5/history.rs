//! History.

use axum::Router;
use axum::http::StatusCode;
use denkeeper_db::history::HistoryEventType;
use denkeeper_db::library::{self, MetadataProvider, NewSeries, SeriesType};
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{Library, app, episode_id, library_with_show, send};

/// A quality model written to history reads back as the same JSON.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn history_keeps_a_quality_model_whole(pool: PgPool) {
    use denkeeper_parser::quality::{Quality, QualityModel, Revision};
    let show = library_with_show(&pool).await;
    let mut connection = pool.acquire().await.unwrap();
    let mut model = QualityModel::new(Quality::BLURAY_1080P_REMUX);
    model.revision = Revision {
        version: 2,
        real: 1,
        is_repack: true,
    };
    let quality = serde_json::to_value(model).unwrap();
    denkeeper_db::history::NewHistory {
        series_id: show.series,
        episode_ids: vec![show.first],
        source_title: "Kim.Possible.S01E01.REPACK.PROPER.1080p.Remux".to_owned(),
        quality: quality.clone(),
        languages: json!([]),
        event_type: HistoryEventType::Grabbed,
        download_id: Some("HASH".to_owned()),
        data: json!({}),
    }
    .insert(&mut connection)
    .await
    .unwrap();
    let read = denkeeper_db::history::grabbed_history(&pool, "HASH")
        .await
        .unwrap();
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].quality, quality);
    assert_eq!(read[0].event_type, HistoryEventType::Grabbed, "the grab");
}

/// Grabs of the show and of a second series, for the paged history's
/// filters and sorts: `A` (SDTV, English) and `B` (Bluray-1080p, French)
/// of the show, then `C` (HDTV-720p, English) of "Another Show", which
/// sorts first by title. Returns the second series' id.
async fn history_of_two_series(pool: &PgPool, show: &Library) -> i32 {
    let mut connection = pool.acquire().await.unwrap();
    let other = library::insert_series(
        &mut connection,
        &NewSeries {
            title: "Another Show".to_owned(),
            sort_title: "another show".to_owned(),
            clean_title: "anothershow".to_owned(),
            title_slug: "another-show".to_owned(),
            path: "/tv/Another Show".to_owned(),
            metadata_provider: MetadataProvider::Tmdb,
            series_type: SeriesType::Standard,
            quality_profile_id: 1,
            monitored: true,
            season_folder: true,
        },
    )
    .await
    .unwrap();
    let episode = library::NewEpisode::default();
    let other_episode = library::insert_episode(&mut connection, other, &episode)
        .await
        .unwrap();
    let rows = [
        (show.series, show.first, "A", 1, 1, "English"),
        (show.series, show.first, "B", 7, 2, "French"),
        (other, other_episode, "C", 4, 1, "English"),
    ];
    for (series_id, episode_id, title, quality, language, name) in rows {
        denkeeper_db::history::NewHistory {
            series_id,
            episode_ids: vec![episode_id],
            source_title: title.to_owned(),
            quality: json!({"quality": {"id": quality}, "revision": {"version": 1, "real": 0}}),
            languages: json!([{"id": language, "name": name}]),
            event_type: HistoryEventType::Grabbed,
            download_id: None,
            data: json!({}),
        }
        .insert(&mut connection)
        .await
        .unwrap();
    }
    other
}

/// The paged history's titles, in order, after checking the page against
/// the spec.
async fn history_titles(app: &Router, spec: &Spec, query: &str) -> (Vec<String>, Value) {
    let reply = send(app, "GET", &format!("/api/v5/history?{query}"), None).await;
    assert_eq!(reply.status, StatusCode::OK, "{query}: {}", reply.body);
    spec.check("get", "/api/v5/history", reply.status, &reply.body);
    let titles = reply.body["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| record["sourceTitle"].as_str().unwrap().to_owned())
        .collect();
    (titles, reply.body)
}

/// Upstream's `GetHistory`: `languages` and `quality` filter the paged
/// history (any of each), and `sortKey` sorts it by `date`,
/// `series.sortTitle` or `quality` (the quality's rank in the series'
/// profile).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn paged_history_filters_by_language_and_quality_and_sorts(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    history_of_two_series(&pool, &show).await;
    let app = app(pool.clone());

    let (titles, body) = history_titles(&app, spec, "").await;
    assert_eq!(titles, ["C", "B", "A"], "newest first");
    assert_eq!(body["sortKey"], "date");
    assert_eq!(body["totalRecords"], 3);

    let (titles, body) = history_titles(&app, spec, "languages=2").await;
    assert_eq!(titles, ["B"], "French only");
    assert_eq!(body["totalRecords"], 1);
    let (titles, body) = history_titles(&app, spec, "quality=1&quality=4").await;
    assert_eq!(titles, ["C", "A"], "SDTV or HDTV-720p");
    assert_eq!(body["totalRecords"], 2);
    let (titles, _) = history_titles(&app, spec, "languages=1&quality=4,7").await;
    assert_eq!(titles, ["C"], "English and HDTV-720p or Bluray-1080p");
    let (titles, body) = history_titles(
        &app,
        spec,
        "languages=1&sortDirection=ascending&pageSize=1&page=2",
    )
    .await;
    assert_eq!(titles, ["C"], "the second English row, oldest first");
    assert_eq!(body["totalRecords"], 2);

    let (titles, body) =
        history_titles(&app, spec, "sortKey=quality&sortDirection=descending").await;
    assert_eq!(titles, ["B", "C", "A"], "best quality in the profile first");
    assert_eq!(body["sortKey"], "quality");
    let (titles, _) = history_titles(&app, spec, "sortKey=QUALITY&sortDirection=ascending").await;
    assert_eq!(titles, ["A", "C", "B"], "the key's case is ignored");
    let (titles, body) = history_titles(
        &app,
        spec,
        "sortKey=quality&sortDirection=descending&pageSize=2&page=2",
    )
    .await;
    assert_eq!(titles, ["A"], "the sorted rows page");
    assert_eq!(body["totalRecords"], 3);

    let (titles, body) = history_titles(
        &app,
        spec,
        "sortKey=series.sortTitle&sortDirection=ascending",
    )
    .await;
    assert_eq!(
        titles,
        ["C", "A", "B"],
        "another show first, then the show's rows by date"
    );
    assert_eq!(body["sortKey"], "series.sortTitle");
    let (titles, body) = history_titles(&app, spec, "sortKey=unknown").await;
    assert_eq!(titles, ["C", "B", "A"], "an unknown key sorts by date");
    assert_eq!(body["sortKey"], "date");
}

/// Upstream's `MapToResource`: `qualityCutoffNotMet` is the series'
/// profile's `QualityCutoffNotMet` for the recorded quality.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn history_says_whether_a_quality_is_below_the_cutoff(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    history_of_two_series(&pool, &show).await;
    let app = app(pool.clone());
    let below = |body: &Value| -> Vec<(String, bool)> {
        body.as_array()
            .unwrap()
            .iter()
            .map(|record| {
                (
                    record["sourceTitle"].as_str().unwrap().to_owned(),
                    record["qualityCutoffNotMet"].as_bool().unwrap(),
                )
            })
            .collect()
    };

    // "Any" doesn't upgrade: its first allowed quality, SDTV, is the
    // cutoff, which every row meets.
    let (_, body) = history_titles(&app, spec, "").await;
    assert_eq!(
        below(&body["records"]),
        [
            ("C".to_owned(), false),
            ("B".to_owned(), false),
            ("A".to_owned(), false)
        ]
    );

    sqlx::query("UPDATE quality_profiles SET upgrade_allowed = true, cutoff = 4 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let (_, body) = history_titles(&app, spec, "").await;
    assert_eq!(
        below(&body["records"]),
        [
            ("C".to_owned(), false),
            ("B".to_owned(), false),
            ("A".to_owned(), true)
        ],
        "only SDTV is below HDTV-720p"
    );
    let series = send(
        &app,
        "GET",
        &format!("/api/v5/history/series?seriesId={}", show.series),
        None,
    )
    .await;
    spec.check("get", "/api/v5/history/series", series.status, &series.body);
    assert_eq!(
        below(&series.body),
        [("B".to_owned(), false), ("A".to_owned(), true)],
        "the series' history too"
    );
}

/// Upstream's `GetSeasonHistory`: the series' rows of one season's
/// episodes, newest first, by event type, with the series and episodes
/// when asked.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn season_history_is_one_seasons_rows(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let rows = [
        ("one-grab", 1, 1, HistoryEventType::Grabbed),
        ("one-failed", 1, 2, HistoryEventType::DownloadFailed),
        ("two", 2, 1, HistoryEventType::Grabbed),
        ("special", 0, 1, HistoryEventType::Grabbed),
    ];
    for (title, season, number, event_type) in rows {
        let episode = episode_id(&app, show.series, season, number).await;
        let mut connection = pool.acquire().await.unwrap();
        denkeeper_db::history::NewHistory {
            series_id: show.series,
            episode_ids: vec![i32::try_from(episode).unwrap()],
            source_title: title.to_owned(),
            quality: json!({"quality": {"id": 1}, "revision": {"version": 1, "real": 0}}),
            languages: json!([]),
            event_type,
            download_id: None,
            data: json!({}),
        }
        .insert(&mut connection)
        .await
        .unwrap();
    }
    let season = |query: String| {
        let app = app.clone();
        async move {
            send(
                &app,
                "GET",
                &format!("/api/v5/history/season?{query}"),
                None,
            )
            .await
        }
    };
    let titles = |body: &Value| -> Vec<String> {
        body.as_array()
            .unwrap()
            .iter()
            .map(|row| row["sourceTitle"].as_str().unwrap().to_owned())
            .collect()
    };
    let series = show.series;

    let one = season(format!("seriesId={series}&seasonNumber=1")).await;
    assert_eq!(one.status, StatusCode::OK, "{}", one.body);
    spec.check("get", "/api/v5/history/season", one.status, &one.body);
    assert_eq!(
        titles(&one.body),
        ["one-failed", "one-grab"],
        "newest first"
    );
    assert!(
        one.body[0].get("series").is_none() && one.body[0].get("episode").is_none(),
        "no subresources unasked: {}",
        one.body
    );

    let grabs = season(format!(
        "seriesId={series}&seasonNumber=1&eventType=grabbed"
    ))
    .await;
    assert_eq!(titles(&grabs.body), ["one-grab"], "{}", grabs.body);

    let two = season(format!(
        "seriesId={series}&seasonNumber=2&includeSubresources=episode&includeSubresources=series"
    ))
    .await;
    spec.check("get", "/api/v5/history/season", two.status, &two.body);
    assert_eq!(titles(&two.body), ["two"], "{}", two.body);
    assert_eq!(two.body[0]["episode"]["seasonNumber"], 2, "{}", two.body);
    assert_eq!(two.body[0]["series"]["id"], series, "{}", two.body);

    let specials = season(format!("seriesId={series}")).await;
    assert_eq!(
        titles(&specials.body),
        ["special"],
        "no seasonNumber is season 0, as upstream binds it"
    );
    let empty = season(format!("seriesId={series}&seasonNumber=7")).await;
    assert_eq!(empty.status, StatusCode::OK, "{}", empty.body);
    assert_eq!(empty.body, json!([]), "a season of no episodes");
    let missing = season("seriesId=999&seasonNumber=1".to_owned()).await;
    assert_eq!(
        missing.status,
        StatusCode::NOT_FOUND,
        "upstream's GetSeries of a series that doesn't exist"
    );
}
