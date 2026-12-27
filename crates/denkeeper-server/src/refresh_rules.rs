//! Which series and movies a scheduled refresh fetches again (D156):
//! Sonarr's `ShouldRefreshSeries` and Radarr's `ShouldRefreshMovie`. A
//! user's refresh of everything fetches every one, as upstream.

use chrono::{DateTime, TimeDelta, Utc};
use denkeeper_db::library::SeriesRefreshFacts;
use denkeeper_db::movies::MovieRow;

/// Sonarr's `ShouldRefreshSeries`: last fetched over 30 days ago, or an
/// aired episode still without a title; else not within 6 hours of the
/// last fetch; else anything not ended, or ended with an episode aired in
/// the last 30 days. Never fetched counts as long ago.
#[must_use]
pub fn should_refresh_series(series: &SeriesRefreshFacts, now: DateTime<Utc>) -> bool {
    let Some(last) = series.last_refreshed else {
        return true;
    };
    if last < now - TimeDelta::days(30) || series.aired_without_title {
        return true;
    }
    if last >= now - TimeDelta::hours(6) {
        return false;
    }
    if !series.ended {
        return true;
    }
    series
        .last_air_utc
        .is_some_and(|aired| aired > now - TimeDelta::days(30))
}

/// Radarr's `ShouldRefreshMovie`: last fetched over 180 days ago; else not
/// within 12 hours of the last fetch; else announced or in cinemas, or
/// released with its physical release (in cinemas plus 90 days without
/// one) in the last 30 days or still to come. Never fetched counts as
/// long ago.
#[must_use]
pub fn should_refresh_movie(movie: &MovieRow, now: DateTime<Utc>) -> bool {
    let Some(last) = movie.last_refreshed else {
        return true;
    };
    if last < now - TimeDelta::days(180) {
        return true;
    }
    if last >= now - TimeDelta::hours(12) {
        return false;
    }
    match movie.status.as_str() {
        "announced" | "inCinemas" => true,
        "released" => {
            denkeeper_metadata::physical_release_date(movie.physical_release, movie.in_cinemas)
                .is_some_and(|physical| physical >= now - TimeDelta::days(30))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        "2026-12-20T12:00:00Z".parse().unwrap()
    }

    fn series(days_ago: i64, ended: bool) -> SeriesRefreshFacts {
        SeriesRefreshFacts {
            id: 1,
            ended,
            last_refreshed: Some(now() - TimeDelta::days(days_ago)),
            last_air_utc: None,
            aired_without_title: false,
        }
    }

    #[test]
    fn series_follow_sonarrs_rules() {
        let mut never = series(0, true);
        never.last_refreshed = None;
        assert!(
            should_refresh_series(&never, now()),
            "a series never refreshed is refreshed"
        );
        assert!(
            should_refresh_series(&series(31, true), now()),
            "a month on"
        );
        assert!(!should_refresh_series(&series(0, false), now()), "fresh");
        assert!(
            should_refresh_series(&series(1, false), now()),
            "continuing"
        );
        assert!(!should_refresh_series(&series(1, true), now()), "ended");
        let mut untitled = series(0, true);
        untitled.aired_without_title = true;
        assert!(should_refresh_series(&untitled, now()), "a title to fetch");
        let mut recent = series(1, true);
        recent.last_air_utc = Some(now() - TimeDelta::days(10));
        assert!(should_refresh_series(&recent, now()), "ended lately");
    }

    fn movie(days_ago: i64, status: &str) -> MovieRow {
        MovieRow {
            id: 1,
            tmdb_id: 1,
            imdb_id: None,
            title: String::new(),
            original_title: None,
            sort_title: String::new(),
            clean_title: String::new(),
            clean_original_title: None,
            title_slug: String::new(),
            status: status.to_owned(),
            overview: None,
            year: 2020,
            secondary_year: None,
            in_cinemas: None,
            physical_release: None,
            digital_release: None,
            runtime: 0,
            certification: None,
            studio: None,
            website: None,
            youtube_trailer_id: None,
            genres: Vec::new(),
            keywords: Vec::new(),
            original_language: None,
            images: serde_json::Value::Null,
            ratings: serde_json::Value::Null,
            popularity: 0.0,
            collection_tmdb_id: None,
            collection_title: None,
            last_refreshed: Some(now() - TimeDelta::days(days_ago)),
            path: String::new(),
            monitored: true,
            minimum_availability: "released".to_owned(),
            quality_profile_id: 1,
            added: now(),
            last_search_time: None,
            add_options: None,
            tags: Vec::new(),
        }
    }

    #[test]
    fn movies_follow_radarrs_rules() {
        assert!(
            should_refresh_movie(&movie(181, "released"), now()),
            "half a year on"
        );
        assert!(
            !should_refresh_movie(&movie(0, "announced"), now()),
            "fresh"
        );
        assert!(
            should_refresh_movie(&movie(1, "announced"), now()),
            "an announced movie refreshes after a day"
        );
        assert!(
            should_refresh_movie(&movie(1, "inCinemas"), now()),
            "a movie in cinemas refreshes after a day"
        );
        assert!(
            !should_refresh_movie(&movie(1, "released"), now()),
            "long out"
        );
        let mut physical = movie(1, "released");
        physical.physical_release = Some(now() - TimeDelta::days(10));
        assert!(should_refresh_movie(&physical, now()), "out lately");
        let mut cinemas = movie(1, "released");
        cinemas.in_cinemas = Some(now() - TimeDelta::days(100));
        assert!(
            should_refresh_movie(&cinemas, now()),
            "cinemas plus 90 days"
        );
        cinemas.in_cinemas = Some(now() - TimeDelta::days(200));
        assert!(
            !should_refresh_movie(&cinemas, now()),
            "cinemas 200 days ago is past the window, so a released movie waits"
        );
    }
}
