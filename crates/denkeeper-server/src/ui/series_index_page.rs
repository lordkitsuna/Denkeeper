//! `/series`: the series index (`Series/Index`): upstream's table,
//! posters and overview views, its filters, sorting and footer.

use std::collections::HashMap;

use askama::Template;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form};
use chrono::{DateTime, Local, Utc};
use denkeeper_api::SeriesResource;
use denkeeper_db::commands::command_names;
use serde::Deserialize;
use serde_json::json;

use crate::api::series_resources;
use crate::client_info::ClientInfo;
use crate::ui::form::{field, posted};
use crate::ui::format::format_bytes;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_custom_filter;
use crate::ui::series_index_options::{
    Column, Columns, Filter, IndexOptions, OPTIONS_COOKIE, RawOptions, SortKey, View, compare,
    from_cookie,
};
use crate::ui::series_summary;
use crate::ui::ui_access::{Viewer, cookie};
use crate::ui::ui_state::UiState;

#[derive(Template)]
#[template(path = "series_index.html")]
struct SeriesIndexPage {
    frame: PageFrame,
    /// Series in the library, before the filter and search.
    total: usize,
    rows: Vec<SeriesRow>,
    view: &'static str,
    views: Vec<MenuItem>,
    filters: Vec<MenuItem>,
    /// The saved series filters (D110).
    custom_filters: Vec<MenuItem>,
    sorts: Vec<MenuItem>,
    headers: Vec<Header>,
    /// The Options menu: every column and whether it shows (D111).
    column_choices: Vec<(&'static str, &'static str, bool)>,
    /// The current options without the columns, for the Options form.
    options: String,
    filter_label: String,
    footer: Footer,
    notice: Option<&'static str>,
    /// Select mode (D116): checkboxes and the footer's actions.
    select: bool,
    /// Every box checked (Select All).
    select_all: bool,
    select_toggle: String,
    select_all_href: String,
    /// The A–Z bar (V17, the owner's choice over paging): each letter,
    /// its anchor and whether a row starts with it; empty unless sorted
    /// by title.
    jump: Vec<(char, String, bool)>,
}

/// A menu entry: a link to the index with one option changed.
struct MenuItem {
    label: String,
    href: String,
    active: bool,
}

/// A table column's header; `href` empty when it doesn't sort.
struct Header {
    label: &'static str,
    href: String,
    arrow: &'static str,
    class: &'static str,
}

/// Upstream's `SeriesIndexFooter`, over the series shown.
#[derive(Default)]
struct Footer {
    series: usize,
    ended: usize,
    continuing: usize,
    monitored: usize,
    unmonitored: usize,
    episodes: i64,
    files: i64,
    size: String,
}

struct SeriesRow {
    id: i32,
    title: String,
    slug: String,
    /// Lowercase title for the script's filter.
    search_text: String,
    status: &'static str,
    status_title: &'static str,
    monitored: bool,
    network: String,
    quality_profile: String,
    next_airing: String,
    seasons: i32,
    episode_files: i32,
    episodes: i32,
    progress_percent: i64,
    progress_kind: &'static str,
    size: String,
    poster: Option<String>,
    overview: String,
    year: i32,
    path: String,
    /// The table's cells after the title, one per shown column.
    cells: Vec<Cell>,
    /// The A–Z bar's anchor when this is its letter's first row.
    anchor: Option<String>,
}

/// A table cell; `progress` draws the row's episode bar instead of text.
struct Cell {
    text: String,
    class: &'static str,
    progress: bool,
}

#[derive(Debug, Deserialize)]
pub struct IndexQuery {
    q: Option<String>,
    view: Option<String>,
    filter: Option<String>,
    sort: Option<String>,
    dir: Option<String>,
    cols: Option<String>,
    notice: Option<String>,
    /// Select mode, kept out of the remembered options.
    select: Option<String>,
    all: Option<String>,
}

/// Messages a redirect back may ask for; anything else shows nothing.
fn notice(key: Option<&str>) -> Option<&'static str> {
    Some(match key? {
        command_names::REFRESH_SERIES => "Update of every series queued.",
        command_names::RSS_SYNC => "RSS sync queued.",
        "noneSelected" => "Check at least one series first.",
        "edited" => "Selected series updated.",
        "tagged" => "Tags updated.",
        "monitoring" => "Monitoring updated.",
        "renaming" => "Renaming queued.",
        "deleted" => "Selected series deleted.",
        _ => return None,
    })
}

/// `GET /series`: the index in the chosen view, filter and order
/// (sort title by default); `?q=` keeps titles containing it. Without
/// options in the query, the last choice (its cookie) applies; with them,
/// they become the last choice.
pub async fn show(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    headers: HeaderMap,
    Query(query): Query<IndexQuery>,
) -> Response {
    let select = query.select.is_some();
    let asked = RawOptions {
        view: query.view.as_deref(),
        filter: query.filter.as_deref(),
        sort: query.sort.as_deref(),
        direction: query.dir.as_deref(),
        columns: query.cols.as_deref(),
    };
    let mut options = if asked.is_empty() {
        cookie(&headers, OPTIONS_COOKIE)
            .map(|value| from_cookie(value).resolve())
            .unwrap_or_default()
    } else {
        asked.resolve()
    };
    let series = match series_resources(&ui.pool, None).await {
        Ok(series) => series,
        Err(error) => return page_frame::server_error(&format!("{error:?}")),
    };
    let profiles = match denkeeper_db::profiles::quality_profiles(&ui.pool).await {
        Ok(profiles) => profiles,
        Err(error) => return page_frame::server_error(&error),
    };
    let tag_labels: HashMap<i32, String> = match denkeeper_db::library::tags(&ui.pool).await {
        Ok(tags) => tags.into_iter().map(|tag| (tag.id, tag.label)).collect(),
        Err(error) => return page_frame::server_error(&error),
    };
    let profile_names: HashMap<i32, String> = profiles
        .into_iter()
        .map(|profile| (profile.id, profile.name))
        .collect();
    let saved = match denkeeper_db::custom_filter::custom_filters(&ui.pool).await {
        Ok(saved) => saved,
        Err(error) => return page_frame::server_error(&error),
    };
    let saved: Vec<_> = saved
        .into_iter()
        .filter(|filter| filter.kind == series_custom_filter::SERIES_TYPE)
        .collect();
    // A custom filter that was deleted falls back to all.
    let custom = match options.filter {
        Filter::Custom(id) => match saved.iter().find(|filter| filter.id == id) {
            Some(filter) => Some(filter),
            None => {
                options.filter = Filter::All;
                None
            }
        },
        _ => None,
    };
    let custom_rules = custom
        .and_then(|filter| filter.filters.as_array())
        .map_or(&[][..], Vec::as_slice);
    // Bucketed once for the whole list (D192).
    let custom_groups = series_custom_filter::Groups::new(custom_rules);
    let now = Utc::now();
    let search = query.q.unwrap_or_default().trim().to_owned();
    let needle = search.to_lowercase();
    let total = series.len();
    let mut series: Vec<SeriesResource> = series
        .into_iter()
        .filter(|series| options.filter.keeps(series))
        .filter(|series| {
            custom.is_none()
                || serde_json::to_value(series).is_ok_and(|json| {
                    custom_groups.keeps(series_custom_filter::Subject::Series, &json, now)
                })
        })
        .filter(|series| needle.is_empty() || series.title.to_lowercase().contains(&needle))
        .collect();
    let profile_name = |id: i32| profile_names.get(&id).cloned().unwrap_or_default();
    series.sort_by(|a, b| compare(options, profile_name, a, b));
    let mut rows: Vec<SeriesRow> = series
        .iter()
        .map(|series| {
            let mut one = row(series, &profile_names, now);
            one.cells = options
                .columns
                .visible()
                .map(|column| cell(column, series, &one, &tag_labels, now))
                .collect();
            one
        })
        .collect();
    let jump = if options.sort == SortKey::SortTitle {
        let letters: Vec<char> = series
            .iter()
            .map(|series| jump_letter(&series.sort_title))
            .collect();
        for (one, first) in rows.iter_mut().zip(first_of_letters(&letters)) {
            one.anchor = first.map(jump_anchor);
        }
        JUMP_LETTERS
            .iter()
            .map(|letter| (*letter, jump_anchor(*letter), letters.contains(letter)))
            .collect()
    } else {
        Vec::new()
    };

    let base = format!("{}/series", ui.url_base);
    let link = |query: String| format!("{base}?{query}");
    let views = View::ALL
        .into_iter()
        .map(|view| MenuItem {
            label: view.label().to_owned(),
            href: link(options.with_view(view)),
            active: view == options.view,
        })
        .collect();
    let filters = Filter::ALL
        .into_iter()
        .map(|filter| MenuItem {
            label: filter.label().to_owned(),
            href: link(options.with_filter(filter)),
            active: filter == options.filter,
        })
        .collect();
    let custom_filters = saved
        .iter()
        .map(|filter| MenuItem {
            label: filter.label.clone(),
            href: link(options.with_filter(Filter::Custom(filter.id))),
            active: options.filter == Filter::Custom(filter.id),
        })
        .collect();
    let sorts = SortKey::ALL
        .into_iter()
        .map(|sort| MenuItem {
            label: sort.label().to_owned(),
            href: link(options.with_sort(sort)),
            active: sort == options.sort,
        })
        .collect();
    let header = |label, sort: Option<SortKey>, class| Header {
        label,
        href: sort
            .map(|sort| link(options.with_sort(sort)))
            .unwrap_or_default(),
        arrow: sort.map_or("", |sort| options.arrow(sort)),
        class,
    };
    let headers = std::iter::once(header("Series Title", Some(SortKey::SortTitle), ""))
        .chain(
            options
                .columns
                .visible()
                .map(|column| header(column.label(), column.sort(), column.class())),
        )
        .collect();
    let column_choices = Column::ALL
        .into_iter()
        .map(|column| (column.key(), column.label(), options.columns.shows(column)))
        .collect();

    let mut frame = PageFrame::new(&ui, &viewer, "Series", "/series");
    frame.search = search;
    let page = SeriesIndexPage {
        frame,
        total,
        footer: footer(&series),
        rows,
        view: options.view.key(),
        views,
        filters,
        sorts,
        headers,
        column_choices,
        options: options.to_string(),
        filter_label: custom.map_or_else(
            || options.filter.label().to_owned(),
            |filter| filter.label.clone(),
        ),
        custom_filters,
        notice: notice(query.notice.as_deref()),
        select,
        select_all: select && query.all.is_some(),
        select_toggle: if select {
            base.clone()
        } else {
            format!("{base}?select=1")
        },
        select_all_href: format!("{base}?select=1&all=1"),
        jump,
    };
    let mut response = page_frame::render(&page, StatusCode::OK);
    if !asked.is_empty()
        && let Ok(value) = HeaderValue::from_str(&options_cookie(&ui, &client, options))
    {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    response
}

/// `Set-Cookie` keeping `options` for a year, on the URL base's path.
fn options_cookie(ui: &UiState, client: &ClientInfo, options: IndexOptions) -> String {
    let path = if ui.url_base.is_empty() {
        "/"
    } else {
        &ui.url_base
    };
    let secure = if client.scheme == "https" {
        "; Secure"
    } else {
        ""
    };
    format!(
        "{OPTIONS_COOKIE}={options}; Path={path}; Max-Age=31536000; HttpOnly; SameSite=Lax{secure}"
    )
}

fn footer(series: &[SeriesResource]) -> Footer {
    let mut footer = Footer {
        series: series.len(),
        ..Footer::default()
    };
    let mut size = 0;
    for one in series {
        footer.episodes += i64::from(one.statistics.episode_count);
        footer.files += i64::from(one.statistics.episode_file_count);
        size += one.statistics.size_on_disk;
        if one.status == "ended" {
            footer.ended += 1;
        } else {
            footer.continuing += 1;
        }
        if one.monitored {
            footer.monitored += 1;
        } else {
            footer.unmonitored += 1;
        }
    }
    footer.size = format_bytes(size);
    footer
}

#[derive(Debug, Deserialize)]
pub struct IndexCommandForm {
    name: String,
}

/// `POST /series/command`: the toolbar's Update All (`RefreshSeries` for
/// every series) and RSS Sync, queued as the API's commands.
pub async fn run_command(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<IndexCommandForm>,
) -> Response {
    let (body, notice) = match form.name.as_str() {
        command_names::REFRESH_SERIES => (
            json!({"name": command_names::REFRESH_SERIES}),
            command_names::REFRESH_SERIES,
        ),
        command_names::RSS_SYNC => (
            json!({"name": command_names::RSS_SYNC}),
            command_names::RSS_SYNC,
        ),
        _ => return (StatusCode::BAD_REQUEST, "Unknown command").into_response(),
    };
    match ui
        .api()
        .send(Method::POST, "/api/v5/command", Some(&body), Some(&client))
        .await
    {
        Ok(_) => Redirect::to(&format!("{}/series?notice={notice}", ui.url_base)).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

/// The A–Z bar's entries: `#` for titles starting with anything else.
const JUMP_LETTERS: [char; 27] = [
    '#', 'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K', 'L', 'M', 'N', 'O', 'P', 'Q', 'R',
    'S', 'T', 'U', 'V', 'W', 'X', 'Y', 'Z',
];

/// The bar's letter for a sort title: its first character, uppercased,
/// when it is A to Z, else `#`.
fn jump_letter(sort_title: &str) -> char {
    match sort_title
        .chars()
        .next()
        .map(|first| first.to_ascii_uppercase())
    {
        Some(letter) if letter.is_ascii_uppercase() => letter,
        _ => '#',
    }
}

/// The element id the bar links to for `letter`.
fn jump_anchor(letter: char) -> String {
    if letter == '#' {
        "jump-other".to_owned()
    } else {
        format!("jump-{letter}")
    }
}

/// For each row in order, its letter when it is the first row with it
/// (whatever the direction), else `None`.
fn first_of_letters(letters: &[char]) -> Vec<Option<char>> {
    let mut seen = Vec::new();
    letters
        .iter()
        .map(|letter| {
            if seen.contains(letter) {
                None
            } else {
                seen.push(*letter);
                Some(*letter)
            }
        })
        .collect()
}

fn row(series: &SeriesResource, profiles: &HashMap<i32, String>, now: DateTime<Utc>) -> SeriesRow {
    let statistics = &series.statistics;
    let progress = if statistics.episode_count == 0 {
        0
    } else {
        i64::from(statistics.episode_file_count) * 100 / i64::from(statistics.episode_count)
    };
    let (status, status_title) = match series.status {
        "continuing" => ("continuing", "Continuing"),
        "upcoming" => ("upcoming", "Upcoming"),
        "deleted" => ("deleted", "Deleted from TMDB"),
        _ => ("ended", "Ended"),
    };
    SeriesRow {
        id: series.id,
        title: series.title.clone(),
        slug: series.title_slug.clone(),
        search_text: series.title.to_lowercase(),
        status,
        status_title,
        monitored: series.monitored,
        network: series.network.clone().unwrap_or_default(),
        quality_profile: profiles
            .get(&series.quality_profile_id)
            .cloned()
            .unwrap_or_default(),
        next_airing: series
            .next_airing
            .map(|airing| relative_day(airing, now))
            .unwrap_or_default(),
        seasons: statistics.season_count,
        episode_files: statistics.episode_file_count,
        episodes: statistics.episode_count,
        progress_percent: progress.clamp(0, 100),
        progress_kind: progress_kind(status, series.monitored, progress),
        size: format_bytes(statistics.size_on_disk),
        poster: series_summary::local_poster(&cover_images(&series.images))
            .or_else(|| series_summary::small_poster(series.remote_poster.as_deref())),
        overview: series.overview.clone().unwrap_or_default(),
        year: series.year,
        path: series.path.clone().unwrap_or_default(),
        cells: Vec::new(),
        anchor: None,
    }
}

fn yes_no(flag: bool) -> String {
    if flag { "Yes" } else { "No" }.to_owned()
}

/// A shown column's cell, as upstream's `SeriesIndexRow` writes it.
fn cell(
    column: Column,
    series: &SeriesResource,
    row: &SeriesRow,
    tags: &HashMap<i32, String>,
    now: DateTime<Utc>,
) -> Cell {
    let statistics = &series.statistics;
    let text = match column {
        Column::SeriesType => {
            let mut kind = series.series_type.to_owned();
            if let Some(first) = kind.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            kind
        }
        Column::Network => row.network.clone(),
        Column::QualityProfile => row.quality_profile.clone(),
        Column::NextAiring => row.next_airing.clone(),
        Column::PreviousAiring => series
            .previous_airing
            .map(|airing| relative_day(airing, now))
            .unwrap_or_default(),
        Column::OriginalCountry => series.original_country.clone().unwrap_or_default(),
        Column::Added => series
            .added
            .with_timezone(&Local)
            .format("%b %-d %Y")
            .to_string(),
        Column::SeasonCount => row.seasons.to_string(),
        Column::SeasonFolder => yes_no(series.season_folder),
        Column::EpisodeProgress => String::new(),
        Column::EpisodeCount => statistics.total_episode_count.to_string(),
        Column::LatestSeason => series
            .seasons
            .iter()
            .map(|season| season.season_number)
            .max()
            .map(|number| number.to_string())
            .unwrap_or_default(),
        Column::Year => {
            if series.year > 0 {
                series.year.to_string()
            } else {
                String::new()
            }
        }
        Column::Path => row.path.clone(),
        Column::SizeOnDisk => row.size.clone(),
        Column::AverageSizePerEpisode => {
            let files = i64::from(statistics.episode_file_count);
            if files > 0 {
                format_bytes(statistics.size_on_disk / files)
            } else {
                String::new()
            }
        }
        Column::Genres => series.genres.join(", "),
        Column::Ratings => series
            .ratings
            .as_ref()
            .and_then(|ratings| ratings.get("value"))
            .and_then(serde_json::Value::as_f64)
            .filter(|value| *value > 0.0)
            .map(|value| format!("{value:.1}"))
            .unwrap_or_default(),
        Column::Certification => series.certification.clone().unwrap_or_default(),
        Column::ReleaseGroups => statistics.release_groups.join(", "),
        Column::Tags => series
            .tags
            .iter()
            .filter_map(|id| tags.get(id).cloned())
            .collect::<Vec<_>>()
            .join(", "),
        Column::UseSceneNumbering => yes_no(series.use_scene_numbering),
        Column::MonitorNewItems => {
            if series.monitor_new_items == "all" {
                "All".to_owned()
            } else {
                "None".to_owned()
            }
        }
    };
    Cell {
        text,
        class: column.class(),
        progress: column == Column::EpisodeProgress,
    }
}

/// `POST /series/columns`: the Options menu's checkboxes (`col`, any
/// number) with the other options (`options`), back to the index with
/// those columns.
pub async fn set_columns(State(ui): State<UiState>, body: axum::body::Bytes) -> Response {
    let posted = posted(&body);
    let options = from_cookie(field(&posted, "options").unwrap_or_default()).resolve();
    let columns: Columns = posted
        .iter()
        .filter(|(key, _)| key == "col")
        .filter_map(|(_, value)| Column::ALL.into_iter().find(|column| column.key() == value))
        .collect();
    Redirect::to(&format!(
        "{}/series?{}",
        ui.url_base,
        options.with_columns(columns)
    ))
    .into_response()
}

/// The resource's images as the pages read them; none when they don't
/// read (the poster then comes from TMDB).
fn cover_images(images: &serde_json::Value) -> Vec<series_summary::CoverImage> {
    serde_json::from_value(images.clone()).unwrap_or_default()
}

/// Upstream's `getProgressBarKind` (without the downloading case, which the
/// queue page brings).
fn progress_kind(status: &str, monitored: bool, progress: i64) -> &'static str {
    if progress >= 100 {
        if status == "ended" {
            "complete"
        } else {
            "primary"
        }
    } else if monitored {
        "partial"
    } else {
        "unmonitored-bar"
    }
}

/// "Today", "Tomorrow" or the date, in the server's time zone.
fn relative_day(when: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let day = when.with_timezone(&Local).date_naive();
    let today = now.with_timezone(&Local).date_naive();
    match (day - today).num_days() {
        0 => "Today".to_owned(),
        1 => "Tomorrow".to_owned(),
        -1 => "Yesterday".to_owned(),
        _ => day.format("%b %-d %Y").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_jump_bar_marks_each_letters_first_row() {
        let letters: Vec<char> = ["agents", "Alpha", "bravo", "2 Broke", "élan", "zulu"]
            .iter()
            .map(|title| jump_letter(title))
            .collect();
        assert_eq!(letters, ['A', 'A', 'B', '#', '#', 'Z']);
        assert_eq!(
            first_of_letters(&letters),
            [Some('A'), None, Some('B'), Some('#'), None, Some('Z')]
        );
        assert_eq!(jump_anchor('#'), "jump-other");
        assert_eq!(jump_anchor('Q'), "jump-Q");
    }

    #[test]
    fn bars_follow_upstreams_kinds() {
        assert_eq!(progress_kind("ended", true, 100), "complete");
        assert_eq!(progress_kind("continuing", true, 100), "primary");
        assert_eq!(progress_kind("continuing", true, 50), "partial");
        assert_eq!(progress_kind("continuing", false, 50), "unmonitored-bar");
    }
}
