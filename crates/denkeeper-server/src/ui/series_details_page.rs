//! `/series/{titleSlug}`: upstream's series details (`Series/Details`), and
//! its buttons: monitoring toggles and the refresh and search commands.

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use std::collections::HashMap;

use chrono::{DateTime, Duration, Local, NaiveDate, Utc};
use denkeeper_db::commands::command_names;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::format::format_bytes;
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_summary::{self, EpisodeSummary, NamedItem, SeriesSummary};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

#[derive(Template)]
#[template(path = "series_details.html")]
struct SeriesDetailsPage {
    frame: PageFrame,
    series: SeriesSummary,
    /// Where this page's forms post, with the URL base.
    here: String,
    poster: Option<String>,
    status: &'static str,
    series_type: &'static str,
    quality_profile: String,
    size: String,
    notice: Option<&'static str>,
    seasons: Vec<SeasonBlock>,
    /// TMDB's rating out of 10, one decimal; empty without votes.
    rating: String,
    tags: Vec<String>,
    alternate_titles: Vec<String>,
    /// Upstream's `SeriesDetailsLinks`: (name, URL).
    links: Vec<(&'static str, String)>,
    /// Extra versions (D186), and the profiles their forms offer.
    versions: Vec<crate::ui::series_version_pages::SeriesVersionItem>,
    profile_choices: Vec<(i32, String)>,
    /// The series' Manual Import: its folder's files, stored or not.
    import_link: String,
}

struct SeasonBlock {
    number: i32,
    title: String,
    monitored: bool,
    with_files: usize,
    total: usize,
    /// Upstream opens seasons airing lately (or undated) at first.
    expanded: bool,
    size: String,
    episodes: Vec<EpisodeRow>,
}

struct EpisodeRow {
    id: i32,
    number: String,
    title: String,
    air_date: String,
    monitored: bool,
    /// `downloaded`, `missing`, `unmonitored` or `unaired`.
    state: &'static str,
    state_label: &'static str,
    file: Option<FileFacts>,
    aired_on: Option<NaiveDate>,
}

/// What the episode's file is (upstream's `EpisodeStatus` badge and the
/// optional columns).
#[derive(Clone)]
struct FileFacts {
    quality: String,
    /// Upstream's `qualityCutoffNotMet`: the badge shows it.
    cutoff_not_met: bool,
    size: String,
    size_bytes: i64,
    /// Languages, release group and formats, for the badge's title.
    details: String,
}

/// The series' files by id.
fn file_facts(files: &[Value]) -> HashMap<i64, FileFacts> {
    files
        .iter()
        .filter_map(|file| {
            let id = file["id"].as_i64()?;
            let names = |list: &Value| {
                list.as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|item| item["name"].as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let size_bytes = file["size"].as_i64().unwrap_or_default();
            let mut details = Vec::new();
            let languages = names(&file["languages"]);
            if !languages.is_empty() {
                details.push(format!("Languages: {languages}"));
            }
            if let Some(group) = file["releaseGroup"].as_str().filter(|g| !g.is_empty()) {
                details.push(format!("Release group: {group}"));
            }
            let formats = names(&file["customFormats"]);
            if !formats.is_empty() {
                details.push(format!("Formats: {formats}"));
            }
            if let Some(path) = file["relativePath"].as_str() {
                details.push(path.to_owned());
            }
            Some((
                id,
                FileFacts {
                    quality: file["quality"]["quality"]["name"]
                        .as_str()
                        .unwrap_or("Unknown")
                        .to_owned(),
                    cutoff_not_met: file["qualityCutoffNotMet"].as_bool().unwrap_or(false),
                    size: format_bytes(size_bytes),
                    size_bytes,
                    details: details.join("\n"),
                },
            ))
        })
        .collect()
}

/// Upstream's `SeriesDetailsLinks`, for the ids the series has.
fn links(series: &SeriesSummary) -> Vec<(&'static str, String)> {
    let mut links = Vec::new();
    if series.tvdb_id > 0 {
        links.push((
            "The TVDB",
            format!("https://www.thetvdb.com/?tab=series&id={}", series.tvdb_id),
        ));
    }
    if series.tv_maze_id > 0 {
        links.push((
            "TV Maze",
            format!("https://www.tvmaze.com/shows/{}/_", series.tv_maze_id),
        ));
    }
    if let Some(imdb) = series.imdb_id.as_deref().filter(|id| !id.is_empty()) {
        links.push(("IMDb", format!("https://imdb.com/title/{imdb}/")));
        links.push(("Trakt", format!("https://trakt.tv/shows/{imdb}")));
        links.push(("MDBList", format!("https://mdblist.com/show/{imdb}")));
    }
    if series.tmdb_id > 0 {
        links.push((
            "TMDB",
            format!("https://www.themoviedb.org/tv/{}", series.tmdb_id),
        ));
    }
    links
}

#[derive(Debug, Deserialize)]
pub struct DetailsQuery {
    notice: Option<String>,
}

/// Messages a redirect back may ask for; anything else shows nothing, so a
/// link can't put text on the page.
fn notice(key: Option<&str>) -> Option<&'static str> {
    Some(match key? {
        command_names::REFRESH_SERIES => "Refresh and scan queued.",
        command_names::SERIES_SEARCH => "Search for monitored episodes queued.",
        command_names::SEASON_SEARCH => "Season search queued.",
        command_names::EPISODE_SEARCH => "Episode search queued.",
        command_names::RENAME_FILES => "Renaming queued.",
        "saved" => "Changes saved.",
        "grabbed" => "Release sent to the download client.",
        "blocklisted" => "Release blocklisted: it won't be grabbed.",
        "added" => "Series added.",
        "versionAdded" => "Version added.",
        "versionSaved" => "Version saved.",
        "versionDeleted" => "Version removed.",
        "grabbedVersion" => "Release sent to the download client for the version.",
        _ => return None,
    })
}

pub async fn show(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(slug): Path<String>,
    Query(query): Query<DetailsQuery>,
) -> Response {
    let api = ui.api();
    let (series, _) = match series_summary::series_by_slug(&ui, &slug).await {
        Ok(Some(found)) => found,
        Ok(None) => return other_pages::not_found_page(&ui, &viewer, &format!("/series/{slug}")),
        Err(error) => return page_frame::server_error(&error),
    };
    let episodes: Vec<EpisodeSummary> = match api
        .get(&format!("/api/v5/episode?seriesId={}", series.id))
        .await
    {
        Ok(episodes) => episodes,
        Err(error) => return page_frame::server_error(&error),
    };
    let files: Vec<Value> = match api
        .get(&format!("/api/v5/episodefile?seriesId={}", series.id))
        .await
    {
        Ok(files) => files,
        Err(error) => return page_frame::server_error(&error),
    };
    let tag_labels: HashMap<i32, String> = match denkeeper_db::library::tags(&ui.pool).await {
        Ok(tags) => tags.into_iter().map(|tag| (tag.id, tag.label)).collect(),
        Err(error) => return page_frame::server_error(&error),
    };
    let profiles: Vec<NamedItem> = match api.get("/api/v5/qualityprofile").await {
        Ok(profiles) => profiles,
        Err(error) => return page_frame::server_error(&error),
    };
    let profile_choices: Vec<(i32, String)> = profiles
        .into_iter()
        .map(|profile| (profile.id, profile.name))
        .collect();
    let quality_profile = profile_choices
        .iter()
        .find(|(id, _)| *id == series.quality_profile_id)
        .map(|(_, name)| name.clone())
        .unwrap_or_default();
    let versions = match crate::ui::series_version_pages::versions_of(
        &ui,
        series.id,
        &profile_choices,
    )
    .await
    {
        Ok(versions) => versions,
        Err(error) => return page_frame::server_error(&error),
    };
    let seasons = season_blocks(&series, &episodes, &file_facts(&files), Utc::now());
    let rating = series
        .ratings
        .as_ref()
        .filter(|ratings| ratings["votes"].as_i64().unwrap_or(0) > 0)
        .and_then(|ratings| ratings["value"].as_f64())
        .map(|value| format!("{value:.1}"))
        .unwrap_or_default();
    let tags = series
        .tags
        .iter()
        .filter_map(|id| tag_labels.get(id).cloned())
        .collect();
    let mut alternate_titles: Vec<String> = series
        .alternate_titles
        .iter()
        .filter_map(|title| title["title"].as_str())
        .filter(|title| *title != series.title)
        .map(str::to_owned)
        .collect();
    alternate_titles.dedup();
    let frame = PageFrame::new(&ui, &viewer, &series.title, &format!("/series/{slug}"));
    let page = SeriesDetailsPage {
        here: format!("{}/series/{}", ui.url_base, series.title_slug),
        import_link: format!("{}/wanted/import?seriesId={}", ui.url_base, series.id),
        poster: series_summary::local_poster(&series.images)
            .or_else(|| series_summary::small_poster(series.remote_poster.as_deref())),
        status: series_summary::status_label(&series.status),
        series_type: series_summary::series_type_label(&series.series_type),
        quality_profile,
        size: format_bytes(series.statistics.size_on_disk),
        notice: notice(query.notice.as_deref()),
        seasons,
        rating,
        tags,
        alternate_titles,
        links: links(&series),
        versions,
        profile_choices,
        series,
        frame,
    };
    page_frame::render(&page, StatusCode::OK)
}

/// Seasons newest first with specials last, as upstream.
fn season_blocks(
    series: &SeriesSummary,
    episodes: &[EpisodeSummary],
    files: &HashMap<i64, FileFacts>,
    now: DateTime<Utc>,
) -> Vec<SeasonBlock> {
    let mut numbers: Vec<i32> = series
        .seasons
        .iter()
        .map(|season| season.season_number)
        .collect();
    for episode in episodes {
        if !numbers.contains(&episode.season_number) {
            numbers.push(episode.season_number);
        }
    }
    numbers.sort_by_key(|number| (*number == 0, std::cmp::Reverse(*number)));
    let mut blocks = Vec::with_capacity(numbers.len());
    for number in numbers {
        let mut rows: Vec<&EpisodeSummary> = episodes
            .iter()
            .filter(|episode| episode.season_number == number)
            .collect();
        rows.sort_by_key(|episode| std::cmp::Reverse(episode.episode_number));
        let monitored = series
            .seasons
            .iter()
            .find(|season| season.season_number == number)
            .is_some_and(|season| season.monitored);
        let rows: Vec<EpisodeRow> = rows
            .into_iter()
            .map(|episode| episode_row(episode, files, now))
            .collect();
        // Upstream: any episode airing after 30 days ago, or none dated;
        // never specials. TMDB gives dates only, so the date counts.
        let recent = (now - Duration::days(30)).date_naive();
        let expanded = number > 0
            && (rows
                .iter()
                .any(|row| row.aired_on.is_some_and(|day| day > recent))
                || rows.iter().all(|row| row.aired_on.is_none()));
        let size: i64 = rows
            .iter()
            .filter_map(|row| row.file.as_ref())
            .map(|file| file.size_bytes)
            .sum();
        blocks.push(SeasonBlock {
            number,
            title: if number == 0 {
                "Specials".to_owned()
            } else {
                format!("Season {number}")
            },
            monitored,
            with_files: rows.iter().filter(|row| row.state == "downloaded").count(),
            total: rows.len(),
            expanded,
            size: format_bytes(size),
            episodes: rows,
        });
    }
    blocks
}

fn episode_row(
    episode: &EpisodeSummary,
    files: &HashMap<i64, FileFacts>,
    now: DateTime<Utc>,
) -> EpisodeRow {
    // Without an air time only the date is known (upstream counts the day).
    let aired = match (episode.air_date_utc, &episode.air_date) {
        (Some(aired), _) => aired <= now,
        (None, Some(date)) => NaiveDate::parse_from_str(date, "%Y-%m-%d")
            .is_ok_and(|date| date <= now.with_timezone(&Local).date_naive()),
        (None, None) => false,
    };
    let (state, state_label) = if episode.has_file {
        ("downloaded", "Downloaded")
    } else if !aired {
        (
            "unaired",
            if episode.air_date.is_some() {
                "Unaired"
            } else {
                "TBA"
            },
        )
    } else if episode.monitored {
        ("missing", "Missing")
    } else {
        ("unmonitored", "Missing (unmonitored)")
    };
    EpisodeRow {
        id: episode.id,
        number: match episode.absolute_episode_number {
            Some(absolute) => format!("{} ({absolute})", episode.episode_number),
            None => episode.episode_number.to_string(),
        },
        title: episode.title.clone().unwrap_or_else(|| "TBA".to_owned()),
        air_date: air_date(episode),
        monitored: episode.monitored,
        state,
        state_label,
        file: files.get(&i64::from(episode.episode_file_id)).cloned(),
        aired_on: aired_on(episode),
    }
}

/// The local day the episode airs, by its time or else its date.
fn aired_on(episode: &EpisodeSummary) -> Option<NaiveDate> {
    episode
        .air_date_utc
        .map(|aired| aired.with_timezone(&Local).date_naive())
        .or_else(|| {
            episode
                .air_date
                .as_deref()
                .and_then(|date| NaiveDate::parse_from_str(date, "%Y-%m-%d").ok())
        })
}

fn air_date(episode: &EpisodeSummary) -> String {
    if let Some(aired) = episode.air_date_utc {
        return aired.with_timezone(&Local).format("%b %-d %Y").to_string();
    }
    episode
        .air_date
        .as_deref()
        .and_then(|date| NaiveDate::parse_from_str(date, "%Y-%m-%d").ok())
        .map(|date| date.format("%b %-d %Y").to_string())
        .unwrap_or_default()
}

#[derive(Deserialize)]
pub struct MonitorForm {
    monitored: String,
}

impl MonitorForm {
    fn value(&self) -> bool {
        self.monitored == "true"
    }
}

/// `POST /series/{slug}/monitor`: the series' own flag.
pub async fn monitor_series(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(slug): Path<String>,
    Form(form): Form<MonitorForm>,
) -> Response {
    let api = ui.api();
    let (series, mut raw) = match series_summary::series_by_slug(&ui, &slug).await {
        Ok(Some(found)) => found,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    raw["monitored"] = Value::Bool(form.value());
    let path = format!("/api/v5/series/{}", series.id);
    finish(
        &ui,
        &slug,
        api.send(Method::PUT, &path, Some(&raw), Some(&client))
            .await,
        "saved",
    )
}

/// `POST /series/{slug}/season/{number}/monitor`: a season and its episodes.
pub async fn monitor_season(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path((slug, number)): Path<(String, i32)>,
    Form(form): Form<MonitorForm>,
) -> Response {
    let api = ui.api();
    let series = match series_summary::series_by_slug(&ui, &slug).await {
        Ok(Some((series, _))) => series,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let body = json!({"seasonNumber": number, "monitored": form.value()});
    let path = format!("/api/v5/series/{}/season", series.id);
    finish(
        &ui,
        &slug,
        api.send(Method::PUT, &path, Some(&body), Some(&client))
            .await,
        "saved",
    )
}

/// `POST /series/{slug}/episode/{id}/monitor`.
pub async fn monitor_episode(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path((slug, id)): Path<(String, i32)>,
    Form(form): Form<MonitorForm>,
) -> Response {
    let body = json!({"monitored": form.value()});
    let path = format!("/api/v5/episode/{id}");
    let sent = ui
        .api()
        .send(Method::PUT, &path, Some(&body), Some(&client))
        .await;
    finish(&ui, &slug, sent, "saved")
}

#[derive(Deserialize)]
pub struct CommandForm {
    name: String,
    #[serde(rename = "seasonNumber")]
    season_number: Option<i32>,
    #[serde(rename = "episodeId")]
    episode_id: Option<i32>,
}

/// `POST /series/{slug}/command`: the page's refresh and search buttons,
/// queued as the API's commands.
pub async fn run_command(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(slug): Path<String>,
    Form(form): Form<CommandForm>,
) -> Response {
    let api = ui.api();
    let series = match series_summary::series_by_slug(&ui, &slug).await {
        Ok(Some((series, _))) => series,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let (body, notice) = match (form.name.as_str(), form.season_number, form.episode_id) {
        (command_names::REFRESH_SERIES, _, _) => (
            json!({"name": command_names::REFRESH_SERIES, "seriesIds": [series.id]}),
            command_names::REFRESH_SERIES,
        ),
        (command_names::SERIES_SEARCH, _, _) => (
            json!({"name": command_names::SERIES_SEARCH, "seriesId": series.id}),
            command_names::SERIES_SEARCH,
        ),
        (command_names::SEASON_SEARCH, Some(season), _) => (
            json!({
                "name": command_names::SEASON_SEARCH,
                "seriesId": series.id,
                "seasonNumber": season
            }),
            command_names::SEASON_SEARCH,
        ),
        (command_names::EPISODE_SEARCH, _, Some(episode)) => (
            json!({"name": command_names::EPISODE_SEARCH, "episodeIds": [episode]}),
            command_names::EPISODE_SEARCH,
        ),
        _ => return (StatusCode::BAD_REQUEST, "Unknown command").into_response(),
    };
    let sent = api
        .send(Method::POST, "/api/v5/command", Some(&body), Some(&client))
        .await;
    finish(&ui, &slug, sent, notice)
}

/// Back to the details page with `notice`, or a plain error page.
fn finish(ui: &UiState, slug: &str, sent: Result<Value, ApiCallError>, notice: &str) -> Response {
    match sent {
        Ok(_) => {
            Redirect::to(&format!("{}/series/{slug}?notice={notice}", ui.url_base)).into_response()
        }
        Err(ApiCallError::NotFound) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(season: i32, number: i32, has_file: bool, aired: Option<&str>) -> EpisodeSummary {
        EpisodeSummary {
            id: season * 100 + number,
            season_number: season,
            episode_number: number,
            title: None,
            air_date: aired.map(|date| date[..10].to_owned()),
            air_date_utc: aired.map(|date| date.parse().unwrap()),
            has_file,
            monitored: true,
            absolute_episode_number: None,
            episode_file_id: 0,
        }
    }

    #[test]
    fn seasons_run_newest_first_with_specials_last() {
        let series: SeriesSummary = serde_json::from_value(json!({
            "id": 1, "title": "T", "titleSlug": "t", "year": 2000, "status": "ended",
            "qualityProfileId": 1, "monitored": true, "monitorNewItems": "all",
            "seasonFolder": true, "seriesType": "standard", "runtime": 22, "genres": [],
            "seasons": [{"seasonNumber": 0, "monitored": false}, {"seasonNumber": 1, "monitored": true},
                        {"seasonNumber": 2, "monitored": true}],
            "statistics": {"seasonCount": 2, "episodeFileCount": 1, "episodeCount": 3, "sizeOnDisk": 0}
        }))
        .unwrap();
        let now: DateTime<Utc> = "2026-01-01T00:00:00Z".parse().unwrap();
        let episodes = [
            episode(1, 1, true, Some("2000-01-01T00:00:00Z")),
            EpisodeSummary {
                air_date_utc: None,
                ..episode(1, 3, false, Some("2001-01-01T00:00:00Z"))
            },
            episode(1, 2, false, Some("2000-01-08T00:00:00Z")),
            episode(2, 1, false, Some("2030-01-01T00:00:00Z")),
            episode(0, 1, false, None),
        ];
        let blocks = season_blocks(&series, &episodes, &HashMap::new(), now);
        let order: Vec<i32> = blocks.iter().map(|block| block.number).collect();
        assert_eq!(order, [2, 1, 0]);
        assert_eq!((blocks[1].with_files, blocks[1].total), (1, 3));
        let states: Vec<&str> = blocks[1].episodes.iter().map(|row| row.state).collect();
        assert_eq!(
            states,
            ["missing", "missing", "downloaded"],
            "newest episode first; a date without a time has aired once it's past"
        );
        assert_eq!(blocks[0].episodes[0].state, "unaired");
        assert_eq!(blocks[2].episodes[0].state_label, "TBA");
        assert_eq!(blocks[2].title, "Specials");
        let open: Vec<bool> = blocks.iter().map(|block| block.expanded).collect();
        assert_eq!(
            open,
            [true, false, false],
            "upstream opens seasons airing lately, never specials"
        );
    }

    #[test]
    fn only_known_notices_show() {
        assert_eq!(notice(Some("saved")), Some("Changes saved."));
        assert_eq!(notice(Some("<script>")), None);
    }
}
