//! Filling a [`Notice`] from the library, and queuing it with upstream's
//! rules for which connections hear about it.

use serde_json::Value;
use sonarr_db::connections::{self, EpisodeForNotice, NewNotification, SeriesForNotice};
use sonarr_db::sqlx::{self, PgConnection};
use sonarr_notifications::{Event, Notice, NoticeEpisode, NoticeSeries};

fn number(id: Option<&str>) -> i64 {
    id.and_then(|id| id.parse().ok()).unwrap_or(0)
}

fn series(row: SeriesForNotice) -> NoticeSeries {
    NoticeSeries {
        id: row.id,
        title: row.title,
        title_slug: row.title_slug,
        path: row.path,
        year: row.year.unwrap_or(0),
        tvdb_id: number(row.tvdb_id.as_deref()),
        tmdb_id: number(row.tmdb_id.as_deref()),
        tv_maze_id: number(row.tvmaze_id.as_deref()),
        imdb_id: row.imdb_id,
        series_type: row.series_type,
        genres: row.genres,
        rating: row.ratings["value"].as_f64().unwrap_or(0.0),
        images: row.images.as_array().cloned().unwrap_or_default(),
        tags: row.tags,
        original_language: row
            .original_language
            .map(|name| serde_json::json!({"name": name})),
        original_country: row.original_country,
    }
}

fn episode(row: EpisodeForNotice) -> NoticeEpisode {
    NoticeEpisode {
        id: row.id,
        series_id: row.series_id,
        season_number: row.season_number,
        episode_number: row.episode_number,
        title: row.title,
        overview: row.overview,
        air_date: row.air_date.map(|date| date.format("%Y-%m-%d").to_string()),
        air_date_utc: row.air_date_utc,
        tvdb_id: number(row.tvdb_id.as_deref()),
        finale_type: row.finale_type,
    }
}

/// A notice of `event` about a series and some of its episodes, as they
/// are now.
pub async fn series_notice(
    connection: &mut PgConnection,
    event: Event,
    series_id: i32,
    episode_ids: &[i32],
) -> Result<Notice, sqlx::Error> {
    let mut notice = Notice::new(event);
    notice.series = connections::series_for_notice(connection, series_id)
        .await?
        .map(series);
    notice.episodes = connections::episodes_for_notice(connection, episode_ids)
        .await?
        .into_iter()
        .map(episode)
        .collect();
    Ok(notice)
}

/// Queues `notice` for the connections that want it (upstream's
/// `NotificationService` rules: an upgrade needs on-import and on-upgrade,
/// tags must match the series, health ignores tags and sends warnings only
/// where asked).
pub async fn queue(connection: &mut PgConnection, notice: &Notice) -> Result<(), sqlx::Error> {
    let required: &[&str] = match notice.event {
        Event::Download if notice.is_upgrade() => &["Download", "Upgrade"],
        Event::EpisodeFileDeleteForUpgrade => &["EpisodeFileDelete", "EpisodeFileDeleteForUpgrade"],
        other => std::slice::from_ref(match other {
            Event::Grab => &"Grab",
            Event::Download => &"Download",
            Event::Upgrade => &"Upgrade",
            Event::ImportComplete => &"ImportComplete",
            Event::Rename => &"Rename",
            Event::SeriesAdd => &"SeriesAdd",
            Event::SeriesDelete => &"SeriesDelete",
            Event::EpisodeFileDelete => &"EpisodeFileDelete",
            Event::EpisodeFileDeleteForUpgrade => &"EpisodeFileDeleteForUpgrade",
            Event::HealthIssue => &"HealthIssue",
            Event::HealthRestored => &"HealthRestored",
            Event::ApplicationUpdate => &"ApplicationUpdate",
            Event::ManualInteractionRequired => &"ManualInteractionRequired",
        }),
    };
    let health = matches!(notice.event, Event::HealthIssue | Event::HealthRestored);
    let value: Value = serde_json::to_value(notice).unwrap_or(Value::Null);
    connections::enqueue_notification(
        connection,
        &NewNotification {
            event: notice.event.name(),
            required,
            series_id: notice.series.as_ref().map(|series| series.id),
            ignore_tags: health,
            warning: health
                && notice
                    .health
                    .as_ref()
                    .is_some_and(|health| health.kind == "warning"),
            notice: &value,
        },
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn series_rows_become_notice_series() {
        let row = SeriesForNotice {
            id: 1,
            title: "Fargo".to_owned(),
            title_slug: "fargo".to_owned(),
            path: "/tv/Fargo".to_owned(),
            year: Some(2014),
            series_type: "standard".to_owned(),
            genres: vec!["Crime".to_owned()],
            images: serde_json::json!([{"coverType": "poster", "remoteUrl": "https://p"}]),
            ratings: serde_json::json!({"value": 8.3, "votes": 10}),
            original_language: Some("English".to_owned()),
            original_country: None,
            tvdb_id: Some("269613".to_owned()),
            tmdb_id: Some("60622".to_owned()),
            imdb_id: Some("tt2802850".to_owned()),
            tvmaze_id: None,
            tags: vec!["crime".to_owned()],
        };
        let series = series(row);
        assert_eq!(
            (series.tvdb_id, series.tmdb_id, series.tv_maze_id),
            (269_613, 60_622, 0)
        );
        assert!((series.rating - 8.3).abs() < f64::EPSILON);
        assert_eq!(series.image("poster"), Some("https://p"));
    }
}
