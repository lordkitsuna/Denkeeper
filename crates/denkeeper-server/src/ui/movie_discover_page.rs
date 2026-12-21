//! Movies > Discover (D164): the lists' movies with TMDB's trending and
//! popular ones, filtered and sorted as Radarr's discover table, the
//! selected ones added or excluded. Everything goes through
//! `/api/v3/importlist/movie`, `/api/v3/importlist` and
//! `/api/v3/exclusions/bulk` in process (D30). Radarr:
//! `frontend/src/DiscoverMovie`.

use std::collections::HashMap;

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::delay_profile_pages::{field, posted};
use crate::ui::movie_pages::{AVAILABILITY, movie_profiles, status_label};
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_edit_page::{self, Choice};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// Radarr's discover filters; the last is its default.
const FILTERS: &[(&str, &str)] = &[
    ("all", "All"),
    ("popular", "Popular"),
    ("trending", "Trending"),
    ("newNotExcluded", "New Non-Excluded"),
];

/// The sort keys offered; Radarr's default is popularity, descending.
const SORTS: &[(&str, &str)] = &[
    ("popularity", "Popularity"),
    ("title", "Movie Title"),
    ("year", "Year"),
    ("tmdbRating", "TMDb Rating"),
];

/// Radarr's footer monitor choices.
const MONITOR: &[(&str, &str)] = &[
    ("movieOnly", "Movie Only"),
    ("movieAndCollection", "Movie and Collection"),
    ("none", "None"),
];

/// The fields of `ImportListMoviesResource` the page reads.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedMovie {
    tmdb_id: i32,
    title: String,
    sort_title: String,
    year: i32,
    status: String,
    #[serde(default)]
    overview: Option<String>,
    #[serde(default)]
    studio: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    popularity: f32,
    #[serde(default)]
    ratings: Value,
    is_existing: bool,
    is_excluded: bool,
    is_trending: bool,
    is_popular: bool,
    #[serde(default)]
    lists: Vec<i32>,
}

impl ListedMovie {
    fn tmdb_rating(&self) -> f64 {
        self.ratings["tmdb"]["value"].as_f64().unwrap_or_default()
    }

    fn shown_by(&self, filter: &str) -> bool {
        match filter {
            "popular" => self.is_popular,
            "trending" => self.is_trending,
            "newNotExcluded" => !self.is_existing && !self.is_excluded,
            _ => true,
        }
    }
}

struct MovieRow {
    tmdb_id: i32,
    title: String,
    year: String,
    status: &'static str,
    overview: String,
    studio: String,
    genres: String,
    rating: String,
    /// Trending, Popular, Excluded, as badges.
    badges: Vec<&'static str>,
    lists: Vec<String>,
    /// The library movie's page.
    link: Option<String>,
    excluded: bool,
}

#[derive(Template)]
#[template(path = "movie_discover.html")]
struct DiscoverPage {
    frame: PageFrame,
    action: String,
    notice: Option<String>,
    error: Option<String>,
    filters: Vec<Choice>,
    sorts: Vec<Choice>,
    trending: bool,
    popular: bool,
    /// How many the lists and TMDB gave before the filter.
    total: usize,
    rows: Vec<MovieRow>,
    monitor: Vec<Choice>,
    profiles: Vec<Choice>,
    availability: Vec<Choice>,
    root_folders: Vec<Choice>,
    settings: String,
}

#[derive(Debug, Default, Deserialize)]
pub struct DiscoverQuery {
    filter: Option<String>,
    sort: Option<String>,
    /// Set by the options form, so its unticked boxes read as off.
    options: Option<String>,
    trending: Option<String>,
    popular: Option<String>,
    added: Option<usize>,
    excluded: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct RootFolderPath {
    path: String,
}

fn database_error(error: &denkeeper_db::sqlx::Error) -> Response {
    page_frame::server_error(&ApiCallError::Refused {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        message: format!("Database error: {error}"),
    })
}

fn sort_rows(movies: &mut [ListedMovie], sort: &str) {
    match sort {
        "title" => movies.sort_by(|a, b| a.sort_title.cmp(&b.sort_title)),
        "year" => movies.sort_by(|a, b| b.year.cmp(&a.year).then(a.sort_title.cmp(&b.sort_title))),
        "tmdbRating" => movies.sort_by(|a, b| {
            b.tmdb_rating()
                .total_cmp(&a.tmdb_rating())
                .then(a.sort_title.cmp(&b.sort_title))
        }),
        _ => movies.sort_by(|a, b| {
            b.popularity
                .total_cmp(&a.popularity)
                .then(a.sort_title.cmp(&b.sort_title))
        }),
    }
}

/// `GET /movies/discover`.
pub async fn page(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<DiscoverQuery>,
) -> Response {
    let filter = query
        .filter
        .as_deref()
        .filter(|filter| FILTERS.iter().any(|(key, _)| key == filter))
        .unwrap_or("newNotExcluded");
    let sort = query
        .sort
        .as_deref()
        .filter(|sort| SORTS.iter().any(|(key, _)| key == sort))
        .unwrap_or("popularity");
    let set = query.options.is_some();
    let trending = !set || query.trending.is_some();
    let popular = !set || query.popular.is_some();
    let api = ui.api();
    let path = format!(
        "/api/v3/importlist/movie?includeRecommendations=false&includeTrending={trending}&includePopular={popular}"
    );
    // TMDB being away leaves the lists' movies: the page says so.
    let (mut movies, error) = match api.get::<Vec<ListedMovie>>(&path).await {
        Ok(movies) => (movies, None),
        Err(error) if trending || popular => {
            let lists_only = "/api/v3/importlist/movie?includeRecommendations=false&includeTrending=false&includePopular=false";
            match api.get::<Vec<ListedMovie>>(lists_only).await {
                Ok(movies) => (movies, Some(error.summary())),
                Err(error) => return page_frame::server_error(&error),
            }
        }
        Err(error) => return page_frame::server_error(&error),
    };
    let total = movies.len();
    movies.retain(|movie| movie.shown_by(filter));
    sort_rows(&mut movies, sort);
    let lists: Vec<Value> = match api.get("/api/v3/importlist").await {
        Ok(lists) => lists,
        Err(error) => return page_frame::server_error(&error),
    };
    let list_names: HashMap<i64, String> = lists
        .iter()
        .map(|list| {
            (
                list["id"].as_i64().unwrap_or_default(),
                list["name"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    let slugs: HashMap<i32, String> = match denkeeper_db::movies::movies(&ui.pool).await {
        Ok(rows) => rows
            .into_iter()
            .map(|row| (row.tmdb_id, row.title_slug))
            .collect(),
        Err(error) => return database_error(&error),
    };
    let roots: Vec<RootFolderPath> = match api.get("/api/v3/rootfolder").await {
        Ok(roots) => roots,
        Err(error) => return page_frame::server_error(&error),
    };
    let profiles = match movie_profiles(&ui).await {
        Ok(profiles) => profiles,
        Err(error) => return page_frame::server_error(&error),
    };
    // Radarr's add form starts on HD-1080p when it exists.
    let start = profiles
        .iter()
        .find(|profile| profile.name == "HD-1080p")
        .or(profiles.first())
        .map_or(0, |profile| profile.id);
    let base = &ui.url_base;
    let rows = movies
        .into_iter()
        .map(|movie| {
            let mut badges = Vec::new();
            if movie.is_trending {
                badges.push("Trending");
            }
            if movie.is_popular {
                badges.push("Popular");
            }
            let rating = movie.tmdb_rating();
            MovieRow {
                tmdb_id: movie.tmdb_id,
                year: if movie.year > 0 {
                    movie.year.to_string()
                } else {
                    String::new()
                },
                status: status_label(&movie.status),
                overview: movie.overview.clone().unwrap_or_default(),
                studio: movie.studio.clone().unwrap_or_default(),
                genres: movie.genres.join(", "),
                rating: if rating > 0.0 {
                    format!("{rating:.1}")
                } else {
                    String::new()
                },
                badges,
                lists: movie
                    .lists
                    .iter()
                    .filter_map(|id| list_names.get(&i64::from(*id)).cloned())
                    .collect(),
                link: movie
                    .is_existing
                    .then(|| slugs.get(&movie.tmdb_id))
                    .flatten()
                    .map(|slug| format!("{base}/movies/{slug}")),
                excluded: movie.is_excluded,
                title: movie.title,
            }
        })
        .collect();
    let notice = match (query.added, query.excluded) {
        (Some(count), _) => Some(format!("Movies added: {count}.")),
        (_, Some(count)) => Some(format!("Exclusions added: {count}.")),
        _ => None,
    };
    let page = DiscoverPage {
        frame: PageFrame::new(&ui, &viewer, "Discover", "/movies/discover"),
        action: format!("{base}/movies/discover"),
        settings: format!("{base}/settings/movies"),
        notice,
        error,
        filters: series_edit_page::choices(FILTERS, filter),
        sorts: series_edit_page::choices(SORTS, sort),
        trending,
        popular,
        total,
        rows,
        monitor: series_edit_page::choices(MONITOR, "movieOnly"),
        profiles: series_edit_page::profile_choices(profiles, start),
        availability: series_edit_page::choices(AVAILABILITY, "released"),
        root_folders: roots
            .into_iter()
            .enumerate()
            .map(|(index, root)| Choice {
                selected: index == 0,
                label: root.path.clone(),
                value: root.path,
            })
            .collect(),
    };
    page_frame::render(&page, StatusCode::OK)
}

/// `POST /movies/discover`: the ticked movies (`tmdbId`, repeated) added
/// with the footer's choices, as Radarr's "Add Movies", or excluded
/// (`intent=exclude`), as its "Add Exclusion".
pub async fn submit(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    let posted = posted(&body);
    let ids: Vec<i32> = posted
        .iter()
        .filter(|(key, _)| key == "tmdbId")
        .filter_map(|(_, value)| value.parse().ok())
        .collect();
    let back = |query: &str| {
        Redirect::to(&format!("{}/movies/discover?{query}", ui.url_base)).into_response()
    };
    if field(&posted, "intent") == Some("exclude") {
        // Titles and years from discover itself, as Radarr's footer
        // takes them from its items.
        let found: Vec<ListedMovie> = match ui
            .api()
            .get("/api/v3/importlist/movie?includeTrending=true&includePopular=true")
            .await
        {
            Ok(found) => found,
            Err(error) => return page_frame::server_error(&error),
        };
        let exclusions: Vec<Value> = ids
            .iter()
            .filter_map(|id| found.iter().find(|movie| movie.tmdb_id == *id))
            .map(|movie| {
                json!({"tmdbId": movie.tmdb_id, "movieTitle": movie.title, "movieYear": movie.year})
            })
            .collect();
        let count = exclusions.len();
        if count > 0
            && let Err(error) = ui
                .api()
                .send(
                    Method::POST,
                    "/api/v3/exclusions/bulk",
                    Some(&Value::Array(exclusions)),
                    Some(&client),
                )
                .await
        {
            return page_frame::server_error(&error);
        }
        return back(&format!("excluded={count}"));
    }
    let monitor = field(&posted, "monitor").unwrap_or("movieOnly");
    let movies: Vec<Value> = ids
        .iter()
        .map(|id| {
            json!({
                "tmdbId": id,
                "qualityProfileId": field(&posted, "qualityProfileId")
                    .and_then(|id| id.parse::<i64>().ok())
                    .unwrap_or_default(),
                "rootFolderPath": field(&posted, "rootFolderPath").unwrap_or_default(),
                "minimumAvailability": field(&posted, "minimumAvailability").unwrap_or("released"),
                "monitored": monitor != "none",
                "addOptions": {
                    "monitor": monitor,
                    "searchForMovie": field(&posted, "searchOnAdd").is_some(),
                },
            })
        })
        .collect();
    if movies.is_empty() {
        return back("added=0");
    }
    match ui
        .api()
        .send(
            Method::POST,
            "/api/v3/importlist/movie",
            Some(&Value::Array(movies)),
            Some(&client),
        )
        .await
    {
        Ok(added) => back(&format!("added={}", added.as_array().map_or(0, Vec::len))),
        Err(error) => page_frame::server_error(&error),
    }
}
