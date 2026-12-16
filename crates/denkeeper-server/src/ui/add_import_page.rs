//! Add > Library Import (upstream's `AddSeries/ImportSeries`; D66): a
//! root folder's folders that no series uses, each looked up on TMDB by
//! its name, the matches picked and imported with shared options through
//! `POST /api/v5/series/import` (D65).

use askama::Template;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::activity_pages::Pager;
use crate::ui::add_series_page::MONITOR_OPTIONS;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_edit_page::{self, Choice};
use crate::ui::series_summary::NamedItem;
use crate::ui::ui_access::{self, Viewer};
use crate::ui::ui_state::UiState;

const PATH: &str = "/add/import";
/// Folders per page: each is a TMDB lookup.
const PAGE_SIZE: usize = 10;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RootFolder {
    path: String,
    #[serde(default)]
    unmapped_folders: Vec<Unmapped>,
}

#[derive(Debug, Deserialize)]
struct Unmapped {
    name: String,
    path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Found {
    #[serde(default)]
    id: i32,
    title: String,
    #[serde(default)]
    year: i32,
    tmdb_id: i32,
}

struct RootRow {
    path: String,
    href: String,
    unmapped: usize,
}

struct MatchChoice {
    /// `<tmdb id>|<title>`.
    value: String,
    label: String,
    /// Already in the library: shown, not selectable.
    existing: bool,
}

struct FolderRow {
    index: usize,
    name: String,
    path: String,
    matches: Vec<MatchChoice>,
    /// Checked when a match can be added.
    checked: bool,
    /// The lookup failed: why.
    message: Option<String>,
}

#[derive(Template)]
#[template(path = "add_import.html")]
struct ImportPage {
    frame: PageFrame,
    here: String,
    root: String,
    roots: Vec<RootRow>,
    folders: Vec<FolderRow>,
    pager: Option<Pager>,
    error: Option<String>,
    profiles: Vec<Choice>,
    monitor_options: Vec<Choice>,
    series_types: Vec<Choice>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ImportQuery {
    root: Option<String>,
    page: Option<i32>,
}

/// The lookup term for a folder name: a `tmdbid-`/`tvdbid-`/`imdbid-`
/// tag as an id lookup (D16), else the name without a trailing year.
fn lookup_term(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    for (tag, prefix) in [
        ("tmdbid-", "tmdb:"),
        ("tvdbid-", "tvdb:"),
        ("imdbid-", "imdb:"),
    ] {
        if let Some(at) = lower.find(tag) {
            let id: String = name[at + tag.len()..]
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .collect();
            if !id.is_empty() {
                return format!("{prefix}{id}");
            }
        }
    }
    let trimmed = name.trim();
    let without_year = trimmed
        .strip_suffix(')')
        .and_then(|rest| rest.rsplit_once('('))
        .filter(|(_, year)| year.len() == 4 && year.chars().all(|c| c.is_ascii_digit()))
        .map_or(trimmed, |(title, _)| title.trim());
    without_year.to_owned()
}

async fn render(
    ui: &UiState,
    viewer: &Viewer,
    query: &ImportQuery,
    error: Option<String>,
) -> Response {
    let api = ui.api();
    let roots: Vec<RootFolder> = match api.get("/api/v5/rootfolder").await {
        Ok(roots) => roots,
        Err(error) => return page_frame::server_error(&error),
    };
    let here = format!("{}{PATH}", ui.url_base);
    let root = query.root.clone().unwrap_or_default();
    let mut folders = Vec::new();
    let mut pager = None;
    if let Some(chosen) = roots.iter().find(|candidate| candidate.path == root) {
        let page = usize::try_from(query.page.unwrap_or(1).max(1)).unwrap_or(1);
        let total = chosen.unmapped_folders.len();
        for (index, folder) in chosen
            .unmapped_folders
            .iter()
            .enumerate()
            .skip((page - 1) * PAGE_SIZE)
            .take(PAGE_SIZE)
        {
            let term = lookup_term(&folder.name);
            let path = format!(
                "/api/v5/series/lookup?term={}",
                ui_access::percent_encode(&term)
            );
            let (matches, message) = match api.get::<Vec<Found>>(&path).await {
                Ok(found) if found.is_empty() => (Vec::new(), Some("No match found".to_owned())),
                Ok(found) => (
                    found
                        .into_iter()
                        .take(5)
                        .map(|found| MatchChoice {
                            value: format!("{}|{}", found.tmdb_id, found.title),
                            label: if found.year > 0 {
                                format!("{} ({})", found.title, found.year)
                            } else {
                                found.title
                            },
                            existing: found.id > 0,
                        })
                        .collect(),
                    None,
                ),
                Err(error) => (Vec::new(), Some(error.summary())),
            };
            folders.push(FolderRow {
                checked: matches.iter().any(|choice| !choice.existing),
                index,
                name: folder.name.clone(),
                path: folder.path.clone(),
                matches,
                message,
            });
        }
        pager = Some(Pager {
            page: i32::try_from(page).unwrap_or(1),
            pages: i32::try_from(total.div_ceil(PAGE_SIZE).max(1)).unwrap_or(1),
            total: i32::try_from(total).unwrap_or(i32::MAX),
            link: format!("{here}?root={}&page=", ui_access::percent_encode(&root)),
        });
    }
    let profiles: Vec<NamedItem> = match api.get("/api/v5/qualityprofile").await {
        Ok(profiles) => profiles,
        Err(error) => return page_frame::server_error(&error),
    };
    let first_profile = profiles.first().map_or(0, |profile| profile.id);
    let page = ImportPage {
        frame: PageFrame::new(ui, viewer, "Library Import", PATH),
        roots: roots
            .iter()
            .map(|root| RootRow {
                href: format!("{here}?root={}", ui_access::percent_encode(&root.path)),
                path: root.path.clone(),
                unmapped: root.unmapped_folders.len(),
            })
            .collect(),
        here,
        root,
        folders,
        pager,
        error,
        profiles: series_edit_page::profile_choices(profiles, first_profile),
        monitor_options: series_edit_page::choices(MONITOR_OPTIONS, "all"),
        series_types: series_edit_page::choices(series_edit_page::SERIES_TYPES, "standard"),
    };
    let status = if page.error.is_some() {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    page_frame::render(&page, status)
}

/// `GET /add/import`: the root folders, and with `root`, its folders.
pub async fn page(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<ImportQuery>,
) -> Response {
    render(&ui, &viewer, &query, None).await
}

/// `POST /add/import`: the checked folders with their picked matches.
pub async fn submit(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Form(fields): Form<Vec<(String, String)>>,
) -> Response {
    let value = |name: &str| {
        fields
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    };
    let query = ImportQuery {
        root: value("root"),
        page: value("page").and_then(|page| page.parse().ok()),
    };
    let monitor = value("monitor").unwrap_or_else(|| "all".to_owned());
    let profile: i32 = value("qualityProfileId")
        .and_then(|id| id.parse().ok())
        .unwrap_or_default();
    let series_type = value("seriesType").unwrap_or_else(|| "standard".to_owned());
    let season_folder = value("seasonFolder").is_some();
    let search = value("search").is_some();
    let mut series: Vec<Value> = Vec::new();
    for (name, _) in fields
        .iter()
        .filter(|(name, _)| name.starts_with("import_"))
    {
        let index = &name["import_".len()..];
        let (Some(path), Some(picked)) = (
            value(&format!("path_{index}")),
            value(&format!("match_{index}")),
        ) else {
            continue;
        };
        let Some((tmdb_id, title)) = picked
            .split_once('|')
            .and_then(|(id, title)| Some((id.parse::<i32>().ok()?, title.to_owned())))
        else {
            continue;
        };
        series.push(json!({
            "title": title,
            "tmdbId": tmdb_id,
            "path": path,
            "qualityProfileId": profile,
            "seriesType": series_type,
            "seasonType": "official",
            "seasonFolder": season_folder,
            "monitored": monitor != "none",
            "addOptions": {"monitor": monitor, "searchForMissingEpisodes": search},
        }));
    }
    if series.is_empty() {
        return render(
            &ui,
            &viewer,
            &query,
            Some("Pick at least one folder with a match to import.".to_owned()),
        )
        .await;
    }
    let count = series.len();
    match ui
        .api()
        .send(
            Method::POST,
            "/api/v5/series/import",
            Some(&json!(series)),
            Some(&client),
        )
        .await
    {
        Ok(_) => {
            Redirect::to(&format!("{}/?notice=imported&count={count}", ui.url_base)).into_response()
        }
        Err(error) => render(&ui, &viewer, &query, Some(error.summary())).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_become_lookup_terms() {
        assert_eq!(lookup_term("Possible Agents (2002)"), "Possible Agents");
        assert_eq!(lookup_term("Possible Agents"), "Possible Agents");
        assert_eq!(lookup_term("Show [tmdbid-900001]"), "tmdb:900001");
        assert_eq!(lookup_term("Show {tvdbid-70001}"), "tvdb:70001");
        assert_eq!(lookup_term("Show (US)"), "Show (US)");
    }
}
