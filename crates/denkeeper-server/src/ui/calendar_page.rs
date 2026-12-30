//! The calendar (upstream's `Calendar/`; D117): Day, Week, Month, Forecast
//! and Agenda views of `GET /api/v5/calendar`, with upstream's statuses
//! (`getStatusStyle`), premiere, finale and special marks, the legend, the
//! monitored filter and Search for Missing. The view and filter are kept
//! in a cookie, as upstream keeps its calendar options. Movies show beside
//! the episodes on their release days (Radarr's calendar over
//! `GET /api/v3/calendar`; D175).

use std::collections::HashSet;

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{DateTime, Datelike, Local, Months, NaiveDate, TimeDelta, Utc};
use denkeeper_db::commands::command_names;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::form::{field, posted};
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::{Viewer, cookie};
use crate::ui::ui_state::UiState;

/// The cookie holding `<view>.<0|1>` (the view, whether unmonitored
/// episodes show).
const OPTIONS_COOKIE: &str = "denkeeper-calendar";

/// Upstream's `calendarViews`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CalendarView {
    Day,
    Week,
    Month,
    Forecast,
    Agenda,
}

impl CalendarView {
    const ALL: [Self; 5] = [
        Self::Month,
        Self::Week,
        Self::Forecast,
        Self::Day,
        Self::Agenda,
    ];

    fn read(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|view| view.key() == text)
    }

    fn key(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
            Self::Forecast => "forecast",
            Self::Agenda => "agenda",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Day => "Day",
            Self::Week => "Week",
            Self::Month => "Month",
            Self::Forecast => "Forecast",
            Self::Agenda => "Agenda",
        }
    }

    /// Week and Month lay days out in a grid of weeks; the others list them.
    fn grid(self) -> bool {
        matches!(self, Self::Week | Self::Month)
    }
}

/// Upstream's forecast shows 7 days from yesterday.
const FORECAST_DAYS: i64 = 7;

/// The first day of the week holding `day`; `first_day` is upstream's
/// `firstDayOfWeek` (0 Sunday, 1 Monday).
fn week_start(day: NaiveDate, first_day: u32) -> NaiveDate {
    let from_first = (day.weekday().num_days_from_sunday() + 7 - first_day % 7) % 7;
    day - TimeDelta::days(i64::from(from_first))
}

/// The days a view shows around `date`, as upstream's `getDates`.
fn shown_days(view: CalendarView, date: NaiveDate, first_day: u32) -> (NaiveDate, NaiveDate) {
    match view {
        CalendarView::Day => (date, date),
        CalendarView::Week => {
            let start = week_start(date, first_day);
            (start, start + TimeDelta::days(6))
        }
        CalendarView::Month => {
            let first = date.with_day(1).unwrap_or(date);
            let last = first
                .checked_add_months(Months::new(1))
                .map_or(first, |next| next - TimeDelta::days(1));
            let end = week_start(last, first_day) + TimeDelta::days(6);
            (week_start(first, first_day), end)
        }
        CalendarView::Forecast => (
            date - TimeDelta::days(1),
            date + TimeDelta::days(FORECAST_DAYS - 2),
        ),
        CalendarView::Agenda => (
            date - TimeDelta::days(1),
            date.checked_add_months(Months::new(1)).unwrap_or(date),
        ),
    }
}

/// The date the previous (`forward` false) or next page shows.
fn step(view: CalendarView, date: NaiveDate, forward: bool) -> NaiveDate {
    let days = match view {
        CalendarView::Day => 1,
        CalendarView::Week | CalendarView::Forecast => 7,
        CalendarView::Month | CalendarView::Agenda => {
            let month = Months::new(1);
            let moved = if forward {
                date.checked_add_months(month)
            } else {
                date.checked_sub_months(month)
            };
            return moved.unwrap_or(date);
        }
    };
    date + TimeDelta::days(if forward { days } else { -days })
}

/// When an episode airs: its time span, or only its day (TMDB gives most
/// episodes no time; D25).
#[derive(Debug, Clone, Copy)]
enum Airing {
    Span(DateTime<Utc>, DateTime<Utc>),
    /// Whether the local day is over.
    Day {
        passed: bool,
    },
}

/// Upstream's `getStatusStyle`; a date-only episode is missing once its
/// day has passed, never on air.
fn status(
    has_file: bool,
    downloading: bool,
    monitored: bool,
    airing: Airing,
    now: DateTime<Utc>,
) -> &'static str {
    if has_file {
        return "downloaded";
    }
    if downloading {
        return "downloading";
    }
    if !monitored {
        return "unmonitored";
    }
    match airing {
        Airing::Span(start, end) if now > start && now < end => "onAir",
        Airing::Span(_, end) if end < now => "missing",
        Airing::Day { passed: true } => "missing",
        _ => "unaired",
    }
}

#[derive(Template)]
#[template(path = "calendar.html")]
struct CalendarPage {
    frame: PageFrame,
    title: String,
    previous: String,
    next: String,
    today: String,
    views: Vec<ViewLink>,
    unmonitored_href: String,
    unmonitored: bool,
    grid: bool,
    /// Weekday names over the grid.
    weekdays: Vec<String>,
    days: Vec<CalendarDay>,
    /// `view`, `date` and `unmonitored` for Search for Missing.
    view: &'static str,
    date: String,
    missing: usize,
    notice: Option<&'static str>,
    /// The iCalendar feed with the API key, for calendar apps (D75).
    feed: String,
    /// The movies' feed (D154).
    movie_feed: String,
    /// The music's feed (D177).
    music_feed: String,
}

struct ViewLink {
    label: &'static str,
    href: String,
    active: bool,
}

struct CalendarDay {
    label: String,
    /// The day of the month, for the grid.
    number: u32,
    today: bool,
    /// Outside the month a Month view shows.
    outside: bool,
    episodes: Vec<CalendarEpisode>,
    movies: Vec<CalendarMovie>,
    albums: Vec<CalendarAlbum>,
}

/// An album on its release day (Lidarr's `CalendarEvent`).
struct CalendarAlbum {
    artist_name: String,
    artist_href: String,
    title: String,
    href: String,
    state: &'static str,
}

/// A movie on a day one of its releases falls (Radarr's `CalendarEvent`).
struct CalendarMovie {
    title: String,
    href: String,
    /// Which releases fall that day: "Cinemas", "Digital", "Physical".
    types: String,
    state: &'static str,
}

struct CalendarEpisode {
    time: String,
    series_title: String,
    series_href: String,
    number: String,
    title: String,
    state: &'static str,
    /// "Series Premiere" or "Season Premiere", when it is one.
    premiere: &'static str,
    /// "Series Finale", "Season Finale" or "Mid-season Finale".
    finale: &'static str,
    special: bool,
}

#[derive(Debug, Default, Deserialize)]
pub struct CalendarQuery {
    view: Option<String>,
    /// Any day the page should hold (`YYYY-MM-DD`); today by default.
    date: Option<String>,
    /// The week view's older parameter, kept for links.
    week: Option<String>,
    unmonitored: Option<bool>,
    notice: Option<String>,
}

/// What a page shows, read from the API.
struct Loaded {
    days: Vec<CalendarDay>,
    /// Episodes in range with no file, aired, not downloading: upstream's
    /// Search for Missing.
    missing: Vec<i64>,
    /// Movies in range Radarr's search would want: monitored, available,
    /// no file, not downloading.
    missing_movies: Vec<i64>,
    /// Albums in range released without every track, not downloading.
    missing_albums: Vec<i64>,
}

/// Radarr's `getStatusStyle` in the page's classes: queue is downloading,
/// an available monitored movie without a file is missing, a monitored
/// one not yet available is unaired.
fn movie_status(movie: &Value, downloading: bool) -> &'static str {
    let monitored = movie["monitored"] == true;
    if downloading {
        "downloading"
    } else if movie["hasFile"] == true && monitored {
        "downloaded"
    } else if !monitored {
        "unmonitored"
    } else if movie["isAvailable"] == true {
        "missing"
    } else {
        "unaired"
    }
}

/// A `YYYY-MM-DD` day in years 1 to 9999: the views add and subtract
/// days and months, which near chrono's last dates would panic.
fn parse_day(text: Option<&str>) -> Option<NaiveDate> {
    text.and_then(|day| NaiveDate::parse_from_str(day, "%Y-%m-%d").ok())
        .filter(|day| (1..=9999).contains(&day.year()))
}

/// The view and filter asked for, else remembered, else upstream's defaults
/// (week, monitored only).
fn options(query: &CalendarQuery, headers: &HeaderMap) -> (CalendarView, bool) {
    let remembered = cookie(headers, OPTIONS_COOKIE).and_then(|value| {
        let (view, unmonitored) = value.split_once('.')?;
        Some((CalendarView::read(view)?, unmonitored == "1"))
    });
    let view = query
        .view
        .as_deref()
        .and_then(CalendarView::read)
        .or_else(|| query.week.as_ref().map(|_| CalendarView::Week))
        .or(remembered.map(|(view, _)| view))
        .unwrap_or(CalendarView::Week);
    let unmonitored = query
        .unmonitored
        .or(remembered.map(|(_, unmonitored)| unmonitored))
        .unwrap_or(false);
    (view, unmonitored)
}

async fn first_day_of_week(ui: &UiState) -> u32 {
    ui.api()
        .get::<Value>("/api/v5/settings/ui")
        .await
        .ok()
        .and_then(|settings| settings["firstDayOfWeek"].as_u64())
        .and_then(|day| u32::try_from(day).ok())
        .unwrap_or(0)
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

async fn load(
    ui: &UiState,
    start: NaiveDate,
    end: NaiveDate,
    unmonitored: bool,
    month: Option<u32>,
) -> Result<Loaded, String> {
    let today = Local::now().date_naive();
    // Local days as UTC instants, a day either side so no zone loses an
    // episode; each one is then placed by its local day.
    let path = format!(
        "/api/v5/calendar?start={}&end={}&includeUnmonitored={unmonitored}&includeSubresources=series",
        (start - TimeDelta::days(1)).format("%Y-%m-%d"),
        (end + TimeDelta::days(2)).format("%Y-%m-%d"),
    );
    let episodes: Vec<Value> = ui.api().get(&path).await.map_err(|e| e.summary())?;
    let queue: Vec<Value> = ui
        .api()
        .get("/api/v5/queue/details")
        .await
        .map_err(|e| e.summary())?;
    let downloading: HashSet<i64> = queue
        .iter()
        .filter_map(|item| item["episodeIds"].as_array())
        .flatten()
        .filter_map(Value::as_i64)
        .collect();
    let count = usize::try_from((end - start).num_days() + 1).unwrap_or(0);
    let mut days: Vec<CalendarDay> = (0..count)
        .map(|offset| {
            let day = start + TimeDelta::days(i64::try_from(offset).unwrap_or(0));
            CalendarDay {
                label: day.format("%A, %b %-d").to_string(),
                number: day.day(),
                today: day == today,
                outside: month.is_some_and(|month| day.month() != month),
                episodes: Vec::new(),
                movies: Vec::new(),
                albums: Vec::new(),
            }
        })
        .collect();
    let now = Utc::now();
    let mut missing = Vec::new();
    for episode in &episodes {
        let aired = episode["airDateUtc"]
            .as_str()
            .and_then(|text| text.parse::<DateTime<Utc>>().ok());
        let ends = episode["endTime"]
            .as_str()
            .and_then(|text| text.parse::<DateTime<Utc>>().ok());
        let local_day = match aired {
            Some(when) => when.with_timezone(&Local).date_naive(),
            None => match parse_day(episode["airDate"].as_str()) {
                Some(day) => day,
                None => continue,
            },
        };
        let Ok(offset) = usize::try_from((local_day - start).num_days()) else {
            continue;
        };
        let Some(day) = days.get_mut(offset) else {
            continue;
        };
        let id = episode["id"].as_i64().unwrap_or_default();
        let has_file = episode["hasFile"] == true;
        let is_downloading = downloading.contains(&id);
        let airing = match aired {
            Some(from) => Airing::Span(from, ends.unwrap_or(from)),
            None if local_day < today => Airing::Day { passed: true },
            None => Airing::Day { passed: false },
        };
        let has_aired = match airing {
            Airing::Span(from, _) => from < now,
            Airing::Day { passed } => passed,
        };
        if !has_file && !is_downloading && has_aired {
            missing.push(id);
        }
        let season = episode["seasonNumber"].as_i64().unwrap_or_default();
        let number = episode["episodeNumber"].as_i64().unwrap_or_default();
        let time = match (aired, ends) {
            (Some(from), Some(to)) if to > from => format!(
                "{}–{}",
                from.with_timezone(&Local).format("%H:%M"),
                to.with_timezone(&Local).format("%H:%M")
            ),
            (Some(from), _) => from.with_timezone(&Local).format("%H:%M").to_string(),
            _ => String::new(),
        };
        day.episodes.push(CalendarEpisode {
            time,
            series_title: text(&episode["series"]["title"]),
            series_href: format!(
                "{}/series/{}",
                ui.url_base,
                text(&episode["series"]["titleSlug"])
            ),
            number: format!("{season}x{number:02}"),
            title: episode["title"].as_str().unwrap_or("TBA").to_owned(),
            state: status(
                has_file,
                is_downloading,
                episode["monitored"] == true,
                airing,
                now,
            ),
            premiere: match (season, number) {
                (1, 1) => "Series Premiere",
                (s, 1) if s > 1 => "Season Premiere",
                _ => "",
            },
            finale: match episode["finaleType"].as_str() {
                Some("series") => "Series Finale",
                Some("season") => "Season Finale",
                Some("midseason") => "Mid-season Finale",
                _ => "",
            },
            special: season == 0 || number == 0,
        });
    }
    let missing_movies = place_movies(ui, &mut days, start, end, unmonitored).await?;
    let missing_albums = place_albums(ui, &mut days, start, end, unmonitored).await?;
    Ok(Loaded {
        days,
        missing,
        missing_movies,
        missing_albums,
    })
}

/// Radarr's calendar: each movie on every shown day one of its releases
/// falls (by the release's date, as TMDB gives it), once a day with the
/// releases that fall then, sorted by cinema date. The missing ones.
async fn place_movies(
    ui: &UiState,
    days: &mut [CalendarDay],
    start: NaiveDate,
    end: NaiveDate,
    unmonitored: bool,
) -> Result<Vec<i64>, String> {
    let path = format!(
        "/api/v3/calendar?start={}&end={}&unmonitored={unmonitored}",
        start.format("%Y-%m-%d"),
        (end + TimeDelta::days(1)).format("%Y-%m-%d"),
    );
    let movies: Vec<Value> = ui.api().get(&path).await.map_err(|e| e.summary())?;
    if movies.is_empty() {
        return Ok(Vec::new());
    }
    let queue: Vec<Value> = ui
        .api()
        .get("/api/v3/queue/details")
        .await
        .map_err(|e| e.summary())?;
    let downloading: HashSet<i64> = queue
        .iter()
        .filter_map(|item| item["movieId"].as_i64())
        .collect();
    let mut missing = Vec::new();
    for movie in &movies {
        let id = movie["id"].as_i64().unwrap_or_default();
        let has_file = movie["hasFile"] == true;
        let monitored = movie["monitored"] == true;
        let available = movie["isAvailable"] == true;
        let is_downloading = downloading.contains(&id);
        if monitored && available && !has_file && !is_downloading {
            missing.push(id);
        }
        let state = movie_status(movie, is_downloading);
        let mut by_day: Vec<(NaiveDate, Vec<&str>)> = Vec::new();
        for (key, label) in [
            ("inCinemas", "Cinemas"),
            ("digitalRelease", "Digital"),
            ("physicalRelease", "Physical"),
        ] {
            let Some(day) = movie[key]
                .as_str()
                .and_then(|text| text.get(..10))
                .and_then(|text| parse_day(Some(text)))
            else {
                continue;
            };
            match by_day.iter_mut().find(|(known, _)| *known == day) {
                Some((_, labels)) => labels.push(label),
                None => by_day.push((day, vec![label])),
            }
        }
        for (day, labels) in by_day {
            let Ok(offset) = usize::try_from((day - start).num_days()) else {
                continue;
            };
            let Some(shown) = days.get_mut(offset) else {
                continue;
            };
            shown.movies.push(CalendarMovie {
                title: text(&movie["title"]),
                href: format!("{}/movies/{}", ui.url_base, text(&movie["titleSlug"])),
                types: labels.join(", "),
                state,
            });
        }
    }
    Ok(missing)
}

/// Lidarr's `getStatusStyle`: every track there is downloaded, some
/// partial, then downloading, unmonitored (the album or its artist),
/// missing once released, else unreleased (shown as unaired).
fn album_status(percent: f64, downloading: bool, monitored: bool, released: bool) -> &'static str {
    if percent >= 100.0 {
        "downloaded"
    } else if percent > 0.0 {
        "partial"
    } else if downloading {
        "downloading"
    } else if !monitored {
        "unmonitored"
    } else if released {
        "missing"
    } else {
        "unaired"
    }
}

/// Lidarr's calendar: each album on its release day (the date as
/// MusicBrainz gives it). The missing ones, as Lidarr's
/// `createMissingAlbumIdsSelector`: not every track there, released,
/// not downloading.
async fn place_albums(
    ui: &UiState,
    days: &mut [CalendarDay],
    start: NaiveDate,
    end: NaiveDate,
    unmonitored: bool,
) -> Result<Vec<i64>, String> {
    let path = format!(
        "/api/v1/calendar?start={}&end={}&unmonitored={unmonitored}&includeArtist=true",
        start.format("%Y-%m-%d"),
        (end + TimeDelta::days(1)).format("%Y-%m-%d"),
    );
    let albums: Vec<Value> = ui.api().get(&path).await.map_err(|e| e.summary())?;
    if albums.is_empty() {
        return Ok(Vec::new());
    }
    let queue: Vec<Value> = ui
        .api()
        .get("/api/v1/queue/details")
        .await
        .map_err(|e| e.summary())?;
    let downloading: HashSet<i64> = queue
        .iter()
        .filter_map(|item| item["albumId"].as_i64())
        .collect();
    let today = Utc::now().date_naive();
    let mut missing = Vec::new();
    for album in &albums {
        let Some(day) = album["releaseDate"]
            .as_str()
            .and_then(|text| text.get(..10))
            .and_then(|text| parse_day(Some(text)))
        else {
            continue;
        };
        let Ok(offset) = usize::try_from((day - start).num_days()) else {
            continue;
        };
        let Some(shown) = days.get_mut(offset) else {
            continue;
        };
        let id = album["id"].as_i64().unwrap_or_default();
        let percent = album["statistics"]["percentOfTracks"]
            .as_f64()
            .unwrap_or(0.0);
        let is_downloading = downloading.contains(&id);
        // Released at midnight UTC, as stored.
        let released = day <= today;
        if percent < 100.0 && released && !is_downloading {
            missing.push(id);
        }
        let artist = &album["artist"];
        let monitored = album["monitored"] == true && artist["monitored"] == true;
        shown.albums.push(CalendarAlbum {
            artist_name: text(&artist["artistName"]),
            artist_href: format!("{}/music/{}", ui.url_base, text(&artist["foreignArtistId"])),
            title: text(&album["title"]),
            href: format!(
                "{}/music/album/{}",
                ui.url_base,
                text(&album["foreignAlbumId"])
            ),
            state: album_status(percent, is_downloading, monitored, released),
        });
    }
    Ok(missing)
}

/// `GET /calendar`.
pub async fn calendar(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Query(query): Query<CalendarQuery>,
    headers: HeaderMap,
) -> Response {
    let (view, unmonitored) = options(&query, &headers);
    let today = Local::now().date_naive();
    let date = parse_day(query.date.as_deref())
        .or_else(|| parse_day(query.week.as_deref()))
        .unwrap_or(today);
    let first_day = first_day_of_week(&ui).await;
    let (start, end) = shown_days(view, date, first_day);
    let month = (view == CalendarView::Month).then(|| date.month());
    let loaded = match load(&ui, start, end, unmonitored, month).await {
        Ok(loaded) => loaded,
        Err(error) => return page_frame::server_error(&error),
    };
    let mut days = loaded.days;
    if view == CalendarView::Agenda {
        days.retain(|day| {
            !day.episodes.is_empty() || !day.movies.is_empty() || !day.albums.is_empty()
        });
    }
    let here = format!("{}/calendar", ui.url_base);
    let link = |view: CalendarView, day: NaiveDate, unmonitored: bool| {
        format!(
            "{here}?view={}&date={}&unmonitored={unmonitored}",
            view.key(),
            day.format("%Y-%m-%d")
        )
    };
    let title = match view {
        CalendarView::Month => date.format("%B %Y").to_string(),
        CalendarView::Day => date.format("%A, %B %-d %Y").to_string(),
        _ => format!("{} – {}", start.format("%b %-d"), end.format("%b %-d %Y")),
    };
    // The links end up in calendar apps and their sync services: the
    // limited key (D199), which reads only the feeds and a few lists,
    // when one is set, else the full key (the audit's S7).
    let limited = ui.api().limited_key().current().await;
    let key = limited
        .as_ref()
        .map_or_else(|| ui.api().api_key().expose(), |key| key.expose());
    let page = CalendarPage {
        feed: format!("{}/feed/v5/calendar/Sonarr.ics?apikey={key}", ui.url_base),
        movie_feed: format!("{}/feed/v3/calendar/radarr.ics?apikey={key}", ui.url_base),
        music_feed: format!("{}/feed/v1/calendar/lidarr.ics?apikey={key}", ui.url_base),
        frame: PageFrame::new(&ui, &viewer, "Calendar", "/calendar"),
        title,
        previous: link(view, step(view, date, false), unmonitored),
        next: link(view, step(view, date, true), unmonitored),
        today: link(view, today, unmonitored),
        views: CalendarView::ALL
            .into_iter()
            .map(|one| ViewLink {
                label: one.label(),
                href: link(one, date, unmonitored),
                active: one == view,
            })
            .collect(),
        unmonitored_href: link(view, date, !unmonitored),
        unmonitored,
        grid: view.grid(),
        weekdays: (0..7)
            .map(|offset| {
                (week_start(date, first_day) + TimeDelta::days(offset))
                    .format("%a")
                    .to_string()
            })
            .collect(),
        days,
        view: view.key(),
        date: date.format("%Y-%m-%d").to_string(),
        missing: loaded.missing.len() + loaded.missing_movies.len() + loaded.missing_albums.len(),
        notice: match query.notice.as_deref() {
            Some("searching") => Some("Search for missing episodes, movies and albums queued."),
            Some("nothingMissing") => Some("Nothing missing in this range."),
            _ => None,
        },
    };
    let mut response = page_frame::render(&page, StatusCode::OK);
    let remembered = format!("{}.{}", view.key(), u8::from(unmonitored));
    if cookie(&headers, OPTIONS_COOKIE) != Some(remembered.as_str())
        && let Ok(value) = HeaderValue::from_str(&options_cookie(&ui, &client, &remembered))
    {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    response
}

/// `Set-Cookie` keeping the calendar options for a year, on the URL base's path.
fn options_cookie(ui: &UiState, client: &ClientInfo, options: &str) -> String {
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

/// `POST /calendar/search`: upstream's Search for Missing over the page's
/// range: an `EpisodeSearch` for episodes aired without a file and not
/// downloading, Radarr's `MoviesSearch` for the missing movies and
/// Lidarr's `AlbumSearch` for the missing albums.
pub async fn search_missing(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    let posted = posted(&body);
    let view = field(&posted, "view")
        .and_then(CalendarView::read)
        .unwrap_or(CalendarView::Week);
    let date = parse_day(field(&posted, "date")).unwrap_or_else(|| Local::now().date_naive());
    let unmonitored = field(&posted, "unmonitored") == Some("true");
    let (start, end) = shown_days(view, date, first_day_of_week(&ui).await);
    let loaded = match load(&ui, start, end, unmonitored, None).await {
        Ok(loaded) => loaded,
        Err(error) => return page_frame::server_error(&error),
    };
    let back = |notice: &str| {
        Redirect::to(&format!(
            "{}/calendar?view={}&date={}&unmonitored={unmonitored}&notice={notice}",
            ui.url_base,
            view.key(),
            date.format("%Y-%m-%d")
        ))
        .into_response()
    };
    if loaded.missing.is_empty()
        && loaded.missing_movies.is_empty()
        && loaded.missing_albums.is_empty()
    {
        return back("nothingMissing");
    }
    let mut commands = Vec::new();
    if !loaded.missing.is_empty() {
        commands.push((
            "/api/v5/command",
            json!({"name": command_names::EPISODE_SEARCH, "episodeIds": loaded.missing}),
        ));
    }
    if !loaded.missing_movies.is_empty() {
        commands.push((
            "/api/v3/command",
            json!({"name": command_names::MOVIES_SEARCH, "movieIds": loaded.missing_movies}),
        ));
    }
    if !loaded.missing_albums.is_empty() {
        commands.push((
            "/api/v1/command",
            json!({"name": command_names::ALBUM_SEARCH, "albumIds": loaded.missing_albums}),
        ));
    }
    for (path, command) in commands {
        if let Err(error) = ui
            .api()
            .send(Method::POST, path, Some(&command), Some(&client))
            .await
        {
            return (StatusCode::BAD_REQUEST, error.summary()).into_response();
        }
    }
    back("searching")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    #[test]
    fn views_cover_upstreams_days() {
        let thursday = day(2026, 12, 10);
        assert_eq!(week_start(thursday, 1), day(2026, 12, 7));
        assert_eq!(week_start(thursday, 0), day(2026, 12, 6));
        assert_eq!(week_start(day(2026, 12, 6), 1), day(2026, 11, 30));
        assert_eq!(
            shown_days(CalendarView::Week, thursday, 1),
            (day(2026, 12, 7), day(2026, 12, 13))
        );
        // December 2026 starts on a Tuesday and ends on a Thursday.
        assert_eq!(
            shown_days(CalendarView::Month, thursday, 1),
            (day(2026, 11, 30), day(2027, 1, 3))
        );
        assert_eq!(
            shown_days(CalendarView::Forecast, thursday, 1),
            (day(2026, 12, 9), day(2026, 12, 15))
        );
        assert_eq!(
            shown_days(CalendarView::Agenda, thursday, 1),
            (day(2026, 12, 9), day(2027, 1, 10))
        );
        assert_eq!(
            step(CalendarView::Month, day(2026, 1, 31), true),
            day(2026, 2, 28)
        );
        assert_eq!(step(CalendarView::Day, thursday, false), day(2026, 12, 9));
    }

    #[test]
    fn statuses_follow_upstream() {
        let now = "2026-12-10T20:30:00Z".parse::<DateTime<Utc>>().unwrap();
        let at = |text: &str| text.parse::<DateTime<Utc>>().unwrap();
        let airing = Airing::Span(at("2026-12-10T20:00:00Z"), at("2026-12-10T21:00:00Z"));
        assert_eq!(status(true, true, false, airing, now), "downloaded");
        assert_eq!(status(false, true, false, airing, now), "downloading");
        assert_eq!(status(false, false, false, airing, now), "unmonitored");
        assert_eq!(status(false, false, true, airing, now), "onAir");
        let earlier = Airing::Span(at("2026-12-09T20:00:00Z"), at("2026-12-09T21:00:00Z"));
        assert_eq!(status(false, false, true, earlier, now), "missing");
        let later = Airing::Span(at("2026-12-11T20:00:00Z"), at("2026-12-11T21:00:00Z"));
        assert_eq!(status(false, false, true, later, now), "unaired");
        let day_over = Airing::Day { passed: true };
        assert_eq!(status(false, false, true, day_over, now), "missing");
        let today = Airing::Day { passed: false };
        assert_eq!(status(false, false, true, today, now), "unaired");
    }

    #[test]
    fn album_statuses_follow_lidarr() {
        assert_eq!(album_status(100.0, true, false, false), "downloaded");
        assert_eq!(album_status(50.0, true, false, true), "partial");
        assert_eq!(album_status(0.0, true, false, true), "downloading");
        assert_eq!(album_status(0.0, false, false, true), "unmonitored");
        assert_eq!(album_status(0.0, false, true, true), "missing");
        assert_eq!(album_status(0.0, false, true, false), "unaired");
    }
}
