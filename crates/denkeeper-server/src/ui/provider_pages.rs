//! `/settings/indexers`, `/settings/downloadclients`, `/settings/connect`,
//! `/settings/importlists` and `/settings/metadata`: upstream's provider
//! settings, with each kind's form built from its API field list (step 8e2).
//! Indexers, download clients and connections have a copy per library
//! (D129–D131): a page lists each once, and its form edits one copy with
//! a checkbox adding or removing the other library's (D132). Metadata
//! consumers have their own pages (`metadata_pages`, D229).

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use denkeeper_profiles::Library;
use serde::Deserialize;
use serde_json::Value;

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::field_form::{self, FormField, Posted, number};
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame, SettingsTabs, Tab};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// Which provider list a page is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    Indexers,
    DownloadClients,
    Connections,
    ImportLists,
    /// Radarr's import lists (D163), the movies' own.
    MovieImportLists,
    /// Lidarr's import lists (D177), the music's own.
    MusicImportLists,
}

impl ProviderKind {
    /// Where the library's copies are served: Radarr's `/api/v3` for the
    /// movies', Lidarr's `/api/v1` for the music's. Import lists are the
    /// shows' only.
    fn api(self, library: Library) -> &'static str {
        match (self, library) {
            (Self::Indexers, Library::Music) => "/api/v1/indexer",
            (Self::DownloadClients, Library::Music) => "/api/v1/downloadclient",
            (Self::Connections, Library::Music) => "/api/v1/notification",
            (Self::Indexers, Library::Movies) => "/api/v3/indexer",
            (Self::DownloadClients, Library::Movies) => "/api/v3/downloadclient",
            (Self::Connections, Library::Movies) => "/api/v3/notification",
            (Self::Indexers, _) => "/api/v5/indexer",
            (Self::DownloadClients, _) => "/api/v5/downloadclient",
            (Self::Connections, _) => "/api/v5/connection",
            (Self::ImportLists, _) => "/api/v5/importlist",
            (Self::MovieImportLists, _) => "/api/v3/importlist",
            (Self::MusicImportLists, _) => "/api/v1/importlist",
        }
    }

    /// Kept as a copy per library, linked (D129–D131).
    fn linked(self) -> bool {
        matches!(
            self,
            Self::Indexers | Self::DownloadClients | Self::Connections
        )
    }

    /// The libraries with providers of this kind.
    fn libraries(self) -> &'static [Library] {
        if self.linked() {
            &[Library::Series, Library::Movies, Library::Music]
        } else if self == Self::MovieImportLists {
            &[Library::Movies]
        } else if self == Self::MusicImportLists {
            &[Library::Music]
        } else {
            &[Library::Series]
        }
    }

    fn page(self) -> &'static str {
        match self {
            Self::Indexers => "/settings/indexers",
            Self::DownloadClients => "/settings/downloadclients",
            Self::Connections => "/settings/connect",
            Self::ImportLists => "/settings/importlists",
            Self::MovieImportLists => "/settings/movies/importlists",
            Self::MusicImportLists => "/settings/music/importlists",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Indexers => "Indexers",
            Self::DownloadClients => "Download Clients",
            Self::Connections => "Connect",
            Self::ImportLists => "Import Lists",
            Self::MovieImportLists => "Movie Import Lists",
            Self::MusicImportLists => "Music Import Lists",
        }
    }

    fn singular(self) -> &'static str {
        match self {
            Self::Indexers => "Indexer",
            Self::DownloadClients => "Download Client",
            Self::Connections => "Connection",
            Self::ImportLists | Self::MovieImportLists | Self::MusicImportLists => "Import List",
        }
    }

    /// The kind's own switches (upstream's resource properties outside
    /// `fields`), as (JSON name, label); a movie connection's are Radarr's
    /// triggers, a music connection's Lidarr's.
    fn switches(self, library: Library) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Connections if library == Library::Movies => MOVIE_TRIGGERS,
            Self::Connections if library == Library::Music => MUSIC_TRIGGERS,
            Self::Indexers => &[
                ("enableRss", "Enable RSS"),
                ("enableAutomaticSearch", "Enable Automatic Search"),
                ("enableInteractiveSearch", "Enable Interactive Search"),
            ],
            Self::DownloadClients => &[
                ("enable", "Enable"),
                ("removeCompletedDownloads", "Remove Completed"),
                ("removeFailedDownloads", "Remove Failed"),
            ],
            // Radarr's add list form, in its order and words.
            Self::MovieImportLists => &[
                ("enabled", "Enable"),
                ("enableAuto", "Enable Automatic Add"),
                ("searchOnAdd", "Search on Add"),
            ],
            // Lidarr's list form, in its order and words.
            Self::MusicImportLists => &[
                ("enableAutomaticAdd", "Enable Automatic Add"),
                ("shouldMonitorExisting", "Monitor existing albums"),
                ("shouldSearch", "Search for New Items"),
            ],
            Self::ImportLists => &[
                ("enableAutomaticAdd", "Enable Automatic Add"),
                ("searchForMissingEpisodes", "Search for Missing Episodes"),
                ("seasonFolder", "Season Folder"),
            ],
            // Upstream's notification triggers, in its order and words.
            Self::Connections => &[
                ("onGrab", "On Grab"),
                ("onDownload", "On File Import"),
                ("onUpgrade", "On File Upgrade"),
                ("onImportComplete", "On Import Complete"),
                ("onRename", "On Rename"),
                ("onSeriesAdd", "On Series Add"),
                ("onSeriesDelete", "On Series Delete"),
                ("onEpisodeFileDelete", "On Episode File Delete"),
                (
                    "onEpisodeFileDeleteForUpgrade",
                    "On Episode File Delete For Upgrade",
                ),
                ("onHealthIssue", "On Health Issue"),
                ("includeHealthWarnings", "Include Health Warnings"),
                ("onHealthRestored", "On Health Restored"),
                ("onApplicationUpdate", "On Application Update"),
                (
                    "onManualInteractionRequired",
                    "On Manual Interaction Required",
                ),
            ],
        }
    }

    /// Indexers and download clients have a protocol and a priority;
    /// connections neither.
    fn has_priority(self) -> bool {
        matches!(self, Self::Indexers | Self::DownloadClients)
    }
}

/// Lidarr's notification triggers, in its order and words.
const MUSIC_TRIGGERS: &[(&str, &str)] = &[
    ("onGrab", "On Grab"),
    ("onReleaseImport", "On Release Import"),
    ("onUpgrade", "On Upgrade"),
    ("onRename", "On Rename"),
    ("onArtistAdd", "On Artist Add"),
    ("onArtistDelete", "On Artist Delete"),
    ("onAlbumDelete", "On Album Delete"),
    ("onHealthIssue", "On Health Issue"),
    ("includeHealthWarnings", "Include Health Warnings"),
    ("onHealthRestored", "On Health Restored"),
    ("onDownloadFailure", "On Download Failure"),
    ("onImportFailure", "On Import Failure"),
    ("onTrackRetag", "On Track Retag"),
    ("onApplicationUpdate", "On Application Update"),
];

/// Radarr's notification triggers, in its order and words.
const MOVIE_TRIGGERS: &[(&str, &str)] = &[
    ("onGrab", "On Grab"),
    ("onDownload", "On File Import"),
    ("onUpgrade", "On File Upgrade"),
    ("onRename", "On Rename"),
    ("onMovieAdded", "On Movie Added"),
    ("onMovieDelete", "On Movie Delete"),
    ("onMovieFileDelete", "On Movie File Delete"),
    (
        "onMovieFileDeleteForUpgrade",
        "On Movie File Delete For Upgrade",
    ),
    ("onHealthIssue", "On Health Issue"),
    ("includeHealthWarnings", "Include Health Warnings"),
    ("onHealthRestored", "On Health Restored"),
    ("onApplicationUpdate", "On Application Update"),
    (
        "onManualInteractionRequired",
        "On Manual Interaction Required",
    ),
];

fn library_label(library: Library) -> &'static str {
    match library {
        Library::Series => "Shows",
        Library::Movies => "Movies",
        Library::Music => "Music",
    }
}

/// The library's name in a form and a query.
fn library_key(library: Library) -> &'static str {
    match library {
        Library::Series => "series",
        Library::Movies => "movies",
        Library::Music => "music",
    }
}

/// One library's copy of a provider (D132).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LibraryCopy {
    id: i32,
    library: Library,
    link_id: i32,
}

/// Every copy of the kind's providers, every library's; empty for a kind
/// that isn't linked.
async fn copies(
    ui: &UiState,
    kind: ProviderKind,
) -> Result<Vec<LibraryCopy>, denkeeper_db::sqlx::Error> {
    let mut copies = Vec::new();
    for &library in kind.libraries() {
        let rows: Vec<(i32, i32)> = match kind {
            ProviderKind::Indexers => denkeeper_db::indexers::indexers(&ui.pool, library)
                .await?
                .into_iter()
                .map(|row| (row.id, row.link_id))
                .collect(),
            ProviderKind::DownloadClients => {
                denkeeper_db::downloads::download_clients(&ui.pool, library)
                    .await?
                    .into_iter()
                    .map(|row| (row.id, row.link_id))
                    .collect()
            }
            ProviderKind::Connections => denkeeper_db::connections::connections(&ui.pool, library)
                .await?
                .into_iter()
                .map(|row| (row.id, row.link_id))
                .collect(),
            ProviderKind::ImportLists
            | ProviderKind::MovieImportLists
            | ProviderKind::MusicImportLists => Vec::new(),
        };
        copies.extend(rows.into_iter().map(|(id, link_id)| LibraryCopy {
            id,
            library,
            link_id,
        }));
    }
    Ok(copies)
}

/// The library of the copy `id`: the shows' for a kind that isn't
/// linked, `None` when there is no such copy.
async fn library_of(
    ui: &UiState,
    kind: ProviderKind,
    id: i32,
) -> Result<Option<Library>, denkeeper_db::sqlx::Error> {
    if kind == ProviderKind::MovieImportLists {
        return Ok(Some(Library::Movies));
    }
    if kind == ProviderKind::MusicImportLists {
        return Ok(Some(Library::Music));
    }
    if !kind.linked() {
        return Ok(Some(Library::Series));
    }
    Ok(copies(ui, kind)
        .await?
        .into_iter()
        .find(|copy| copy.id == id)
        .map(|copy| copy.library))
}

/// `library`'s copy linked to the copy `id`, if another library's.
fn linked_copy(copies: &[LibraryCopy], id: i32, library: Library) -> Option<LibraryCopy> {
    let copy = copies.iter().find(|copy| copy.id == id)?;
    copies
        .iter()
        .find(|other| {
            other.link_id == copy.link_id && other.id != copy.id && other.library == library
        })
        .copied()
}

/// Messages a redirect may ask for.
fn notice(key: Option<&str>) -> Option<&'static str> {
    Some(match key? {
        "saved" => "Saved.",
        "savedlinked" => {
            "Saved. Another library's existing copy with the same name and connection settings \
             is linked to it now and was kept; untick that library on the form to remove it."
        }
        "deleted" => "Removed.",
        "synctag" => "Not saved: Keep and Tag needs a tag.",
        "excluded" => "Exclusion added.",
        "notexcluded" => "Not added: give a TMDB id and a title not excluded yet.",
        "notexcludedmusic" => "Not added: give a MusicBrainz id and a name, not excluded yet.",
        "syncing" => {
            "Import list sync queued. Lists synced within their minimum refresh interval wait for it."
        }
        _ => return None,
    })
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    notice: Option<String>,
}

// ---- List ----

#[derive(Template)]
#[template(path = "settings_providers.html")]
struct ProvidersPage {
    frame: PageFrame,
    /// No adding or removing.
    notice: Option<&'static str>,
    /// Indexers and download clients: their options page (D92).
    options: Option<String>,
    /// Every section's providers, for the toolbar's count.
    total: usize,
    /// One per kind: import lists show the shows', the movies' and the
    /// music's on one page (D251), every other kind one.
    sections: Vec<ProviderSection>,
}

/// One kind's providers and what goes with them.
struct ProviderSection {
    /// The library's heading where a page holds several (D251).
    heading: Option<&'static str>,
    /// The section's id, and the prefix of its fields' ids.
    anchor: &'static str,
    /// The subsections' heading level: `h3` under a heading, else `h2`.
    sub: &'static str,
    /// Protocol and priority columns.
    has_priority: bool,
    /// The libraries column and the other libraries' add links.
    linked: bool,
    /// The other libraries' add links: (query value, label).
    add_for: Vec<(&'static str, &'static str)>,
    /// The library a plain add link adds for, named beside `add_for`.
    default_for: &'static str,
    here: String,
    singular: &'static str,
    rows: Vec<ProviderRow>,
    implementations: Vec<(String, String)>,
    /// Download clients only (D41).
    mappings: Option<Vec<crate::ui::remote_path_pages::MappingRow>>,
    /// Import lists only (D46).
    exclusions: Option<Vec<crate::ui::exclusion_pages::ExclusionRow>>,
    /// Import lists only (D47).
    list_sync: Option<crate::ui::list_sync_pages::ListSyncSection>,
    /// Movie import lists only (D163): the sync level and exclusions.
    movie_lists: Option<crate::ui::movie_list_pages::MovieListSection>,
    /// Music import lists only (D177): the music exclusions.
    music_exclusions: Option<Vec<crate::ui::music_list_pages::MusicExclusionRow>>,
}

struct ProviderRow {
    id: i64,
    /// The libraries with a copy, as labels.
    libraries: Vec<&'static str>,
    name: String,
    implementation: String,
    protocol: String,
    /// The switches that are on, as labels.
    enabled: Vec<&'static str>,
    priority: i64,
}

async fn list(ui: &UiState, viewer: &Viewer, kind: ProviderKind, query: ListQuery) -> Response {
    // Each library's import lists are a tab of Import Lists (D269).
    let tab = match kind {
        ProviderKind::ImportLists => Some(Tab::Series),
        ProviderKind::MovieImportLists => Some(Tab::Movies),
        ProviderKind::MusicImportLists => Some(Tab::Music),
        _ => None,
    };
    let parts: &[(ProviderKind, Option<&'static str>, &'static str)] = match kind {
        ProviderKind::ImportLists => &[(ProviderKind::ImportLists, Some("TV"), "tv")],
        ProviderKind::MovieImportLists => {
            &[(ProviderKind::MovieImportLists, Some("Movies"), "movies")]
        }
        ProviderKind::MusicImportLists => {
            &[(ProviderKind::MusicImportLists, Some("Music"), "music")]
        }
        _ => &[(kind, None, "providers")],
    };
    let mut sections = Vec::with_capacity(parts.len());
    for &(part, heading, anchor) in parts {
        match section(ui, part, heading, anchor).await {
            Ok(section) => sections.push(section),
            Err(response) => return response,
        }
    }
    let page = ProvidersPage {
        options: matches!(kind, ProviderKind::Indexers | ProviderKind::DownloadClients)
            .then(|| format!("{}{}/options", ui.url_base, kind.page())),
        frame: match tab {
            Some(tab) => PageFrame::new(ui, viewer, "Import Lists", kind.page())
                .with_tabs(SettingsTabs::ImportLists, tab),
            None => PageFrame::new(ui, viewer, kind.title(), kind.page()),
        },
        notice: notice(query.notice.as_deref()),
        total: sections.iter().map(|section| section.rows.len()).sum(),
        sections,
    };
    page_frame::render(&page, StatusCode::OK)
}

/// One kind's section. A failure comes back as the error page.
async fn section(
    ui: &UiState,
    kind: ProviderKind,
    heading: Option<&'static str>,
    anchor: &'static str,
) -> Result<ProviderSection, Response> {
    let api = ui.api();
    let copies = match copies(ui, kind).await {
        Ok(copies) => copies,
        Err(error) => return Err(page_frame::server_error(&error)),
    };
    // One row per provider: a linked pair is listed once, as its shows'
    // copy when it has one.
    let mut rows: Vec<ProviderRow> = Vec::new();
    let mut links: Vec<Option<i32>> = Vec::new();
    for &library in kind.libraries() {
        let providers: Vec<Value> = match api.get(kind.api(library)).await {
            Ok(providers) => providers,
            Err(error) => return Err(page_frame::server_error(&error)),
        };
        for provider in &providers {
            let id = provider["id"].as_i64().unwrap_or_default();
            let link = copies
                .iter()
                .find(|copy| i64::from(copy.id) == id)
                .map(|copy| copy.link_id);
            if let Some(row) = links
                .iter()
                .position(|known| link.is_some() && *known == link)
            {
                rows[row].libraries.push(library_label(library));
                continue;
            }
            links.push(link);
            rows.push(ProviderRow {
                id,
                libraries: vec![library_label(library)],
                name: text(&provider["name"]),
                implementation: text(&provider["implementationName"]),
                protocol: text(&provider["protocol"]),
                enabled: kind
                    .switches(library)
                    .iter()
                    .filter(|(key, _)| provider[*key] == true)
                    .map(|(_, label)| *label)
                    .collect(),
                priority: provider["priority"].as_i64().unwrap_or_default(),
            });
        }
    }
    let schema: Vec<Value> = match api
        .get(&format!("{}/schema", kind.api(Library::Series)))
        .await
    {
        Ok(schema) => schema,
        Err(error) => return Err(page_frame::server_error(&error)),
    };
    let implementations = schema
        .iter()
        .map(|template| {
            (
                text(&template["implementation"]),
                text(&template["implementationName"]),
            )
        })
        .collect();
    let mappings = if matches!(kind, ProviderKind::DownloadClients) {
        match crate::ui::remote_path_pages::mapping_rows(ui).await {
            Ok(rows) => Some(rows),
            Err(error) => return Err(page_frame::server_error(&error)),
        }
    } else {
        None
    };
    let exclusions = if matches!(kind, ProviderKind::ImportLists) {
        match crate::ui::exclusion_pages::exclusion_rows(ui).await {
            Ok(rows) => Some(rows),
            Err(error) => return Err(page_frame::server_error(&error)),
        }
    } else {
        None
    };
    let list_sync = if matches!(kind, ProviderKind::ImportLists) {
        match crate::ui::list_sync_pages::list_sync_section(ui).await {
            Ok(section) => Some(section),
            Err(error) => return Err(page_frame::server_error(&error)),
        }
    } else {
        None
    };
    let movie_lists = if matches!(kind, ProviderKind::MovieImportLists) {
        match crate::ui::movie_list_pages::movie_list_section(ui).await {
            Ok(section) => Some(section),
            Err(error) => return Err(page_frame::server_error(&error)),
        }
    } else {
        None
    };
    let music_exclusions = if matches!(kind, ProviderKind::MusicImportLists) {
        match crate::ui::music_list_pages::music_exclusion_rows(ui).await {
            Ok(rows) => Some(rows),
            Err(error) => return Err(page_frame::server_error(&error)),
        }
    } else {
        None
    };
    Ok(ProviderSection {
        heading,
        anchor,
        sub: if heading.is_some() { "h3" } else { "h2" },
        movie_lists,
        music_exclusions,
        list_sync,
        mappings,
        exclusions,
        has_priority: kind.has_priority(),
        linked: kind.linked(),
        add_for: kind
            .libraries()
            .iter()
            .skip(1)
            .filter(|_| kind.linked())
            .map(|&library| (library_key(library), library_label(library)))
            .collect(),
        default_for: kind
            .libraries()
            .first()
            .map_or("", |&library| library_label(library)),
        here: format!("{}{}", ui.url_base, kind.page()),
        singular: kind.singular(),
        rows,
        implementations,
    })
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

pub async fn indexers(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<ListQuery>,
) -> Response {
    list(&ui, &viewer, ProviderKind::Indexers, query).await
}

pub async fn download_clients(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<ListQuery>,
) -> Response {
    list(&ui, &viewer, ProviderKind::DownloadClients, query).await
}

pub async fn connections(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<ListQuery>,
) -> Response {
    list(&ui, &viewer, ProviderKind::Connections, query).await
}

pub async fn import_lists(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<ListQuery>,
) -> Response {
    list(&ui, &viewer, ProviderKind::ImportLists, query).await
}

pub async fn new_import_list(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NewQuery>,
) -> Response {
    new(&ui, &viewer, ProviderKind::ImportLists, &query).await
}

pub async fn edit_import_list(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit(&ui, &viewer, ProviderKind::ImportLists, id).await
}

/// `POST /settings/importlists/save`.
pub async fn save_import_list(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save(&ui, &viewer, &client, ProviderKind::ImportLists, &body).await
}

pub async fn delete_import_list(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete(&ui, &client, ProviderKind::ImportLists, id).await
}

/// `GET /settings/movies/importlists`: their section of the import lists page
/// (D251).
pub async fn movie_import_lists(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<ListQuery>,
) -> Response {
    list(&ui, &viewer, ProviderKind::MovieImportLists, query).await
}

pub async fn new_movie_import_list(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NewQuery>,
) -> Response {
    new(&ui, &viewer, ProviderKind::MovieImportLists, &query).await
}

pub async fn edit_movie_import_list(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit(&ui, &viewer, ProviderKind::MovieImportLists, id).await
}

/// `POST /settings/movies/importlists/save`.
pub async fn save_movie_import_list(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save(&ui, &viewer, &client, ProviderKind::MovieImportLists, &body).await
}

pub async fn delete_movie_import_list(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete(&ui, &client, ProviderKind::MovieImportLists, id).await
}

/// `GET /settings/music/importlists`: their section of the import lists page
/// (D251).
pub async fn music_import_lists(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<ListQuery>,
) -> Response {
    list(&ui, &viewer, ProviderKind::MusicImportLists, query).await
}

pub async fn new_music_import_list(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NewQuery>,
) -> Response {
    new(&ui, &viewer, ProviderKind::MusicImportLists, &query).await
}

pub async fn edit_music_import_list(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit(&ui, &viewer, ProviderKind::MusicImportLists, id).await
}

/// `POST /settings/music/importlists/save`.
pub async fn save_music_import_list(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save(&ui, &viewer, &client, ProviderKind::MusicImportLists, &body).await
}

pub async fn delete_music_import_list(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete(&ui, &client, ProviderKind::MusicImportLists, id).await
}

pub async fn new_connection(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NewQuery>,
) -> Response {
    new(&ui, &viewer, ProviderKind::Connections, &query).await
}

pub async fn edit_connection(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit(&ui, &viewer, ProviderKind::Connections, id).await
}

/// `POST /settings/connect/save`.
pub async fn save_connection(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save(&ui, &viewer, &client, ProviderKind::Connections, &body).await
}

pub async fn delete_connection(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete(&ui, &client, ProviderKind::Connections, id).await
}

// ---- Form ----

#[derive(Template)]
#[template(path = "settings_provider_form.html")]
struct ProviderFormPage {
    frame: PageFrame,
    /// The list page, with the URL base.
    back: String,
    /// Where the form posts.
    action: String,
    singular: &'static str,
    id: i64,
    /// This copy's library, as posted (`series`, `movies`, `music`) and
    /// as shown.
    library: &'static str,
    library_label: &'static str,
    /// A linked kind's other libraries.
    others: Vec<OtherLibrary>,
    implementation: String,
    implementation_name: String,
    info_link: String,
    name: String,
    priority: i64,
    has_priority: bool,
    switches: Vec<(&'static str, &'static str, bool)>,
    /// Indexers only: the client choices (id, name, selected).
    clients: Option<Vec<(i64, String, bool)>>,
    /// Import lists: the series options as selects.
    selects: Vec<SelectField>,
    fields: Vec<FormField>,
    errors: Vec<String>,
    /// What happened to the other libraries' copies that the user should
    /// know of (a copy kept linked).
    notices: Vec<String>,
    /// A test that passed.
    tested: bool,
}

/// Another library's checkbox on a linked kind's form.
struct OtherLibrary {
    /// The checkbox's name, `copy.<library>`.
    name: String,
    /// The hidden field naming the copy shown as linked, `linked.<library>`.
    shown_name: String,
    label: &'static str,
    checked: bool,
    /// The copy linked when the form was rendered, posted back so that
    /// unticking removes only that copy.
    linked: Option<i32>,
    /// Its copy's form, when it has one.
    url: Option<String>,
}

/// A select among a kind's own properties.
struct SelectField {
    name: &'static str,
    label: &'static str,
    /// (value, label, selected).
    options: Vec<(String, String, bool)>,
}

/// Upstream's choices for an import list's series options (D45).
const MONITOR_CHOICES: &[(&str, &str)] = &[
    ("all", "All Episodes"),
    ("future", "Future Episodes"),
    ("missing", "Missing Episodes"),
    ("existing", "Existing Episodes"),
    ("recent", "Recent Episodes"),
    ("pilot", "Pilot Episode"),
    ("firstSeason", "First Season"),
    ("lastSeason", "Last Season"),
    ("monitorSpecials", "Monitor Specials"),
    ("unmonitorSpecials", "Unmonitor Specials"),
    ("none", "None"),
];
const NEW_ITEM_CHOICES: &[(&str, &str)] = &[("all", "All Seasons"), ("none", "None")];
const SERIES_TYPE_CHOICES: &[(&str, &str)] = &[
    ("standard", "Standard"),
    ("daily", "Daily"),
    ("anime", "Anime"),
];
/// Radarr's choices for a movie list's options (D163).
const MOVIE_MONITOR_CHOICES: &[(&str, &str)] = &[
    ("movieOnly", "Movie Only"),
    ("movieAndCollection", "Movie and Collection"),
    ("none", "None"),
];
const AVAILABILITY_CHOICES: &[(&str, &str)] = &[
    ("announced", "Announced"),
    ("inCinemas", "In Cinemas"),
    ("released", "Released"),
];
const TAG_EXISTING_CHOICES: &[(&str, &str)] = &[
    ("none", "Don't tag existing series"),
    ("add", "Add the list's tags"),
    ("sync", "Sync the list's tags"),
];

fn fixed_select(
    name: &'static str,
    label: &'static str,
    choices: &[(&str, &str)],
    resource: &Value,
) -> SelectField {
    let chosen = resource[name].as_str().unwrap_or_default();
    SelectField {
        name,
        label,
        options: choices
            .iter()
            .map(|(value, text)| ((*value).to_owned(), (*text).to_owned(), *value == chosen))
            .collect(),
    }
}

/// An import list's selects: root folder and quality profile from the API,
/// the rest upstream's choices.
async fn import_list_selects(
    ui: &UiState,
    resource: &Value,
) -> Result<Vec<SelectField>, ApiCallError> {
    let folders: Vec<Value> = ui.api().get("/api/v5/rootfolder").await?;
    let profiles: Vec<Value> = ui.api().get("/api/v5/qualityprofile").await?;
    let root = resource["rootFolderPath"].as_str().unwrap_or_default();
    let profile = resource["qualityProfileId"].as_i64().unwrap_or_default();
    Ok(vec![
        SelectField {
            name: "rootFolderPath",
            label: "Root Folder",
            options: folders
                .iter()
                .map(|folder| {
                    let path = text(&folder["path"]);
                    let selected = path == root;
                    (path.clone(), path, selected)
                })
                .collect(),
        },
        SelectField {
            name: "qualityProfileId",
            label: "Quality Profile",
            options: profiles
                .iter()
                .map(|found| {
                    let id = found["id"].as_i64().unwrap_or_default();
                    (id.to_string(), text(&found["name"]), id == profile)
                })
                .collect(),
        },
        fixed_select("shouldMonitor", "Monitor", MONITOR_CHOICES, resource),
        fixed_select(
            "monitorNewItems",
            "Monitor New Seasons",
            NEW_ITEM_CHOICES,
            resource,
        ),
        fixed_select("seriesType", "Series Type", SERIES_TYPE_CHOICES, resource),
        fixed_select(
            "tagExisting",
            "Tag Existing Series",
            TAG_EXISTING_CHOICES,
            resource,
        ),
    ])
}

/// A movie list's selects (D163): Radarr's form's monitor and minimum
/// availability, then the movie root folders and profiles.
async fn movie_import_list_selects(
    ui: &UiState,
    resource: &Value,
) -> Result<Vec<SelectField>, ApiCallError> {
    let folders: Vec<Value> = ui.api().get("/api/v3/rootfolder").await?;
    let profiles: Vec<Value> = ui.api().get("/api/v3/qualityprofile").await?;
    let root = resource["rootFolderPath"].as_str().unwrap_or_default();
    let profile = resource["qualityProfileId"].as_i64().unwrap_or_default();
    Ok(vec![
        fixed_select("monitor", "Monitor", MOVIE_MONITOR_CHOICES, resource),
        fixed_select(
            "minimumAvailability",
            "Minimum Availability",
            AVAILABILITY_CHOICES,
            resource,
        ),
        SelectField {
            name: "qualityProfileId",
            label: "Quality Profile",
            options: profiles
                .iter()
                .map(|found| {
                    let id = found["id"].as_i64().unwrap_or_default();
                    (id.to_string(), text(&found["name"]), id == profile)
                })
                .collect(),
        },
        SelectField {
            name: "rootFolderPath",
            label: "Root Folder",
            options: folders
                .iter()
                .map(|folder| {
                    let path = text(&folder["path"]);
                    let selected = path == root;
                    (path.clone(), path, selected)
                })
                .collect(),
        },
    ])
}

/// Lidarr's `ImportListMonitorType` with its labels.
const MUSIC_LIST_MONITOR_CHOICES: &[(&str, &str)] = &[
    ("none", "None"),
    ("specificAlbum", "Specific Album"),
    ("entireArtist", "All Artist Albums"),
];

/// A music list's selects: Lidarr's monitoring choices, then the root
/// folder and both profiles from `/api/v1`.
async fn music_import_list_selects(
    ui: &UiState,
    resource: &Value,
) -> Result<Vec<SelectField>, ApiCallError> {
    let folders: Vec<Value> = ui.api().get("/api/v1/rootfolder").await?;
    let qualities: Vec<Value> = ui.api().get("/api/v1/qualityprofile").await?;
    let metadatas: Vec<Value> = ui.api().get("/api/v1/metadataprofile").await?;
    let root = resource["rootFolderPath"].as_str().unwrap_or_default();
    let profiles = |name: &'static str, label: &'static str, found: &[Value]| {
        let chosen = resource[name].as_i64().unwrap_or_default();
        SelectField {
            name,
            label,
            options: found
                .iter()
                .map(|profile| {
                    let id = profile["id"].as_i64().unwrap_or_default();
                    (id.to_string(), text(&profile["name"]), id == chosen)
                })
                .collect(),
        }
    };
    Ok(vec![
        fixed_select(
            "shouldMonitor",
            "Monitor",
            MUSIC_LIST_MONITOR_CHOICES,
            resource,
        ),
        SelectField {
            name: "rootFolderPath",
            label: "Root Folder",
            options: folders
                .iter()
                .map(|folder| {
                    let path = text(&folder["path"]);
                    let selected = path == root;
                    (path.clone(), path, selected)
                })
                .collect(),
        },
        fixed_select(
            "monitorNewItems",
            "Monitor New Albums",
            crate::ui::music_pages::MONITOR_NEW,
            resource,
        ),
        profiles("qualityProfileId", "Quality Profile", &qualities),
        profiles("metadataProfileId", "Metadata Profile", &metadatas),
    ])
}

/// What a form shows besides the resource: its library, what the posted
/// form said of the other libraries (`None`: a fresh form, as stored), its
/// errors and whether a test passed.
struct FormState {
    library: Library,
    others: Option<PostedOthers>,
    errors: Vec<String>,
    tested: bool,
}

impl FormState {
    fn new(library: Library) -> Self {
        Self {
            library,
            others: None,
            errors: Vec::new(),
            tested: false,
        }
    }
}

/// The other libraries as a posted form had them.
#[derive(Debug, Clone, Default)]
struct PostedOthers {
    /// The libraries whose boxes were ticked.
    want: Vec<Library>,
    /// The other libraries' copies the form showed as linked (its
    /// `linked.<library>` fields), plus any the save itself added. Only
    /// these may be removed by unticking: a copy linked since, or one the
    /// API linked a new copy to (D129–D131), was never shown to the user.
    shown: Vec<i32>,
}

impl PostedOthers {
    fn from_form(kind: ProviderKind, library: Library, posted: &Posted) -> Self {
        let mut others = Self::default();
        for &other in kind.libraries().iter().filter(|other| **other != library) {
            if posted
                .first(&format!("copy.{}", library_key(other)))
                .is_some()
            {
                others.want.push(other);
            }
            if let Some(id) = posted
                .first(&format!("linked.{}", library_key(other)))
                .and_then(|id| id.parse::<i32>().ok())
            {
                others.shown.push(id);
            }
        }
        others
    }
}

/// The notice for another library's copy that is linked but wasn't shown.
fn kept_notice(other: Library) -> String {
    format!(
        "The {} copy is linked to this one now: an existing copy with the same name and \
         connection settings, or one linked since the form was shown. It was kept; untick \
         {} and save to remove it.",
        library_label(other),
        library_label(other)
    )
}

async fn form_page(
    ui: &UiState,
    viewer: &Viewer,
    kind: ProviderKind,
    resource: &Value,
    state: FormState,
) -> Response {
    let FormState {
        library,
        others: posted_others,
        errors,
        tested,
    } = state;
    let id = resource["id"].as_i64().unwrap_or_default();
    let mut others = Vec::new();
    let mut notices = Vec::new();
    if kind.linked() {
        let copies = match copies(ui, kind).await {
            Ok(copies) => copies,
            Err(error) => return page_frame::server_error(&error),
        };
        for &other in kind.libraries().iter().filter(|other| **other != library) {
            let linked = i32::try_from(id)
                .ok()
                .and_then(|id| linked_copy(&copies, id, other));
            let checked = match (&posted_others, linked) {
                (None, _) => linked.is_some(),
                // A copy the posted form didn't show is shown ticked now,
                // as it is: the user hasn't chosen to remove it.
                (Some(posted), Some(copy)) if !posted.shown.contains(&copy.id) => {
                    notices.push(kept_notice(other));
                    true
                }
                (Some(posted), _) => posted.want.contains(&other),
            };
            others.push(OtherLibrary {
                name: format!("copy.{}", library_key(other)),
                shown_name: format!("linked.{}", library_key(other)),
                label: library_label(other),
                checked,
                linked: linked.map(|copy| copy.id),
                url: linked.map(|copy| format!("{}{}/{}", ui.url_base, kind.page(), copy.id)),
            });
        }
    }
    let clients = if kind == ProviderKind::Indexers {
        let clients: Vec<Value> = match ui
            .api()
            .get(ProviderKind::DownloadClients.api(library))
            .await
        {
            Ok(clients) => clients,
            Err(error) => return page_frame::server_error(&error),
        };
        let chosen = resource["downloadClientId"].as_i64().unwrap_or_default();
        let mut choices = vec![(0, "Any".to_owned(), chosen == 0)];
        for client in clients {
            let client_id = client["id"].as_i64().unwrap_or_default();
            choices.push((client_id, text(&client["name"]), client_id == chosen));
        }
        Some(choices)
    } else {
        None
    };
    let selects = match kind {
        ProviderKind::ImportLists => import_list_selects(ui, resource).await,
        ProviderKind::MovieImportLists => movie_import_list_selects(ui, resource).await,
        ProviderKind::MusicImportLists => music_import_list_selects(ui, resource).await,
        _ => Ok(Vec::new()),
    };
    let selects = match selects {
        Ok(selects) => selects,
        Err(error) => return page_frame::server_error(&error),
    };
    let fields: Vec<Value> = resource["fields"].as_array().cloned().unwrap_or_default();
    let path = format!(
        "{}/{}",
        kind.page(),
        if id > 0 {
            id.to_string()
        } else {
            "new".to_owned()
        }
    );
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    let page = ProviderFormPage {
        frame: PageFrame::new(
            ui,
            viewer,
            &format!(
                "{} - {}",
                kind.singular(),
                text(&resource["implementationName"])
            ),
            &path,
        ),
        back: format!("{}{}", ui.url_base, kind.page()),
        action: format!("{}{}/save", ui.url_base, kind.page()),
        singular: kind.singular(),
        id,
        library: library_key(library),
        library_label: library_label(library),
        others,
        implementation: text(&resource["implementation"]),
        implementation_name: text(&resource["implementationName"]),
        info_link: text(&resource["infoLink"]),
        name: text(&resource["name"]),
        priority: resource["priority"].as_i64().unwrap_or(25),
        has_priority: kind.has_priority(),
        switches: kind
            .switches(library)
            .iter()
            .map(|(key, label)| (*key, *label, resource[*key] == true))
            .collect(),
        clients,
        selects,
        fields: field_form::form_fields(&fields, "field."),
        errors,
        notices,
        tested,
    };
    page_frame::render(&page, status)
}

/// The schema entry for `implementation`, as upstream's "add" starts from.
async fn template(
    ui: &UiState,
    kind: ProviderKind,
    library: Library,
    implementation: &str,
) -> Result<Option<Value>, ApiCallError> {
    let schema: Vec<Value> = ui
        .api()
        .get(&format!("{}/schema", kind.api(library)))
        .await?;
    Ok(schema
        .into_iter()
        .find(|entry| entry["implementation"].as_str() == Some(implementation)))
}

#[derive(Debug, Deserialize)]
pub struct NewQuery {
    /// Missing on a bare `/new` link: the list, whose Add cards name one.
    #[serde(default)]
    implementation: String,
    /// `movies` or `music` for that library's copy; the shows' otherwise.
    library: Option<String>,
}

/// The library a form posts or a query names, among the kind's: the
/// kind's first when it names none of them.
fn posted_library(kind: ProviderKind, value: Option<&str>) -> Library {
    kind.libraries()
        .iter()
        .copied()
        .find(|&library| value == Some(library_key(library)))
        .unwrap_or(kind.libraries()[0])
}

async fn new(ui: &UiState, viewer: &Viewer, kind: ProviderKind, query: &NewQuery) -> Response {
    if query.implementation.is_empty() {
        return Redirect::to(&format!("{}{}", ui.url_base, kind.page())).into_response();
    }
    let library = posted_library(kind, query.library.as_deref());
    match template(ui, kind, library, &query.implementation).await {
        Ok(Some(mut resource)) => {
            // Upstream enables a new provider's switches by default.
            for (key, _) in kind.switches(library) {
                if matches!(
                    *key,
                    "enable"
                        | "enableRss"
                        | "enableAutomaticSearch"
                        | "enableInteractiveSearch"
                        | "enableAutomaticAdd"
                        | "enabled"
                        | "enableAuto"
                ) {
                    resource[*key] = Value::Bool(true);
                }
            }
            if kind == ProviderKind::ImportLists {
                // Upstream's add modal's starting values.
                resource["shouldMonitor"] = Value::String("all".to_owned());
                resource["searchForMissingEpisodes"] = Value::Bool(true);
                resource["seasonFolder"] = Value::Bool(true);
            }
            if kind == ProviderKind::MusicImportLists {
                // Lidarr's add form's starting values.
                resource["shouldMonitor"] = Value::String("entireArtist".to_owned());
            }
            if kind == ProviderKind::MovieImportLists {
                // Radarr's add form's starting values.
                resource["monitor"] = Value::String("movieOnly".to_owned());
                resource["minimumAvailability"] = Value::String("released".to_owned());
            }
            form_page(ui, viewer, kind, &resource, FormState::new(library)).await
        }
        Ok(None) => other_pages::not_found_page(ui, viewer, kind.page()),
        Err(error) => page_frame::server_error(&error),
    }
}

async fn edit(ui: &UiState, viewer: &Viewer, kind: ProviderKind, id: i32) -> Response {
    let library = match library_of(ui, kind, id).await {
        Ok(Some(library)) => library,
        Ok(None) => return other_pages::not_found_page(ui, viewer, kind.page()),
        Err(error) => return page_frame::server_error(&error),
    };
    match ui
        .api()
        .get::<Value>(&format!("{}/{id}", kind.api(library)))
        .await
    {
        Ok(resource) => form_page(ui, viewer, kind, &resource, FormState::new(library)).await,
        Err(ApiCallError::NotFound) => other_pages::not_found_page(ui, viewer, kind.page()),
        Err(error) => page_frame::server_error(&error),
    }
}

pub async fn new_indexer(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NewQuery>,
) -> Response {
    new(&ui, &viewer, ProviderKind::Indexers, &query).await
}

pub async fn new_download_client(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NewQuery>,
) -> Response {
    new(&ui, &viewer, ProviderKind::DownloadClients, &query).await
}

pub async fn edit_indexer(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit(&ui, &viewer, ProviderKind::Indexers, id).await
}

pub async fn edit_download_client(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit(&ui, &viewer, ProviderKind::DownloadClients, id).await
}

/// Writes the posted values into `resource`, field by field as each field's
/// type reads them.
fn apply_form(resource: &mut Value, kind: ProviderKind, library: Library, posted: &Posted) {
    if let Some(name) = posted.first("name") {
        resource["name"] = Value::String(name.trim().to_owned());
    }
    if let Some(priority) = posted.first("priority") {
        resource["priority"] = number(priority, false);
    }
    for (key, _) in kind.switches(library) {
        resource[*key] = Value::Bool(posted.first(key).is_some());
    }
    if kind == ProviderKind::Indexers
        && let Some(client) = posted.first("downloadClientId")
    {
        resource["downloadClientId"] = number(client, false);
    }
    if kind == ProviderKind::ImportLists {
        for key in [
            "rootFolderPath",
            "shouldMonitor",
            "monitorNewItems",
            "seriesType",
            "tagExisting",
        ] {
            if let Some(value) = posted.first(key) {
                resource[key] = Value::String(value.to_owned());
            }
        }
        if let Some(profile) = posted.first("qualityProfileId") {
            resource["qualityProfileId"] = number(profile, false);
        }
    }
    if kind == ProviderKind::MovieImportLists {
        for key in ["rootFolderPath", "monitor", "minimumAvailability"] {
            if let Some(value) = posted.first(key) {
                resource[key] = Value::String(value.to_owned());
            }
        }
        if let Some(profile) = posted.first("qualityProfileId") {
            resource["qualityProfileId"] = number(profile, false);
        }
    }
    if kind == ProviderKind::MusicImportLists {
        for key in ["rootFolderPath", "shouldMonitor", "monitorNewItems"] {
            if let Some(value) = posted.first(key) {
                resource[key] = Value::String(value.to_owned());
            }
        }
        for key in ["qualityProfileId", "metadataProfileId"] {
            if let Some(profile) = posted.first(key) {
                resource[key] = number(profile, false);
            }
        }
    }
    if let Some(fields) = resource["fields"].as_array_mut() {
        field_form::apply_fields(fields, posted, "field.");
    }
}

async fn save(
    ui: &UiState,
    viewer: &Viewer,
    client: &ClientInfo,
    kind: ProviderKind,
    body: &Bytes,
) -> Response {
    let posted = Posted(form_urlencoded::parse(body).into_owned().collect());
    let id: i32 = posted
        .first("id")
        .and_then(|id| id.parse().ok())
        .unwrap_or(0);
    // A copy's library is where it is stored; a new one's is posted.
    let library = if id > 0 {
        match library_of(ui, kind, id).await {
            Ok(Some(library)) => library,
            Ok(None) => return other_pages::not_found_page(ui, viewer, kind.page()),
            Err(error) => return page_frame::server_error(&error),
        }
    } else {
        posted_library(kind, posted.first("library"))
    };
    let base = if id > 0 {
        ui.api()
            .get::<Value>(&format!("{}/{id}", kind.api(library)))
            .await
            .map(Some)
    } else {
        template(
            ui,
            kind,
            library,
            posted.first("implementation").unwrap_or_default(),
        )
        .await
    };
    let mut resource = match base {
        Ok(Some(resource)) => resource,
        Ok(None) | Err(ApiCallError::NotFound) => {
            return other_pages::not_found_page(ui, viewer, kind.page());
        }
        Err(error) => return page_frame::server_error(&error),
    };
    apply_form(&mut resource, kind, library, &posted);
    if let Value::Object(map) = &mut resource {
        // Presets are part of the schema entry, not of a provider.
        map.remove("presets");
    }
    let others = PostedOthers::from_form(kind, library, &posted);
    let state = |errors: Vec<String>, tested: bool| FormState {
        library,
        others: Some(others.clone()),
        errors,
        tested,
    };
    let testing = posted.first("intent") == Some("test");
    let api = kind.api(library);
    let (method, path) = match (testing, id) {
        (true, _) => (Method::POST, format!("{api}/test")),
        (false, 0) => (Method::POST, api.to_owned()),
        (false, id) => (Method::PUT, format!("{api}/{id}")),
    };
    match ui
        .api()
        .send(method, &path, Some(&resource), Some(client))
        .await
    {
        Ok(_) if testing => form_page(ui, viewer, kind, &resource, state(Vec::new(), true)).await,
        Ok(saved) => {
            let mut notice = "saved";
            if kind.linked() {
                let saved_id =
                    i32::try_from(saved["id"].as_i64().unwrap_or_default()).unwrap_or(id);
                let mut errors = Vec::new();
                // The copies the re-rendered form shows: those shown, and
                // those this save added.
                let mut after = others.clone();
                for &other in kind.libraries().iter().filter(|other| **other != library) {
                    match other_copy(ui, client, kind, library, saved_id, other, &others).await {
                        Ok(OtherCopy::Added(id)) => after.shown.push(id),
                        Ok(OtherCopy::Kept) => notice = "savedlinked",
                        Ok(OtherCopy::AsAsked) => {}
                        Err(more) => errors.extend(more),
                    }
                }
                if !errors.is_empty() {
                    let state = FormState {
                        library,
                        others: Some(after),
                        errors,
                        tested: false,
                    };
                    return form_page(ui, viewer, kind, &saved, state).await;
                }
            }
            Redirect::to(&format!("{}{}?notice={notice}", ui.url_base, kind.page())).into_response()
        }
        Err(ApiCallError::Validation(errors)) => {
            let messages = errors.into_iter().map(|error| error.message).collect();
            form_page(ui, viewer, kind, &resource, state(messages, false)).await
        }
        Err(error) => {
            form_page(
                ui,
                viewer,
                kind,
                &resource,
                state(vec![error.summary()], false),
            )
            .await
        }
    }
}

/// What [`other_copy`] did with another library's copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OtherCopy {
    /// Nothing was needed, or the copy shown was removed as asked.
    AsAsked,
    /// A copy was added through the other library's API: its id.
    Added(i32),
    /// A copy the form didn't show is linked (the save joined an existing
    /// copy, or one was linked since the form was shown): kept, ticked or
    /// not.
    Kept,
}

/// Adds or removes the `other` library's copy of the saved copy `id`, as
/// its checkbox in `posted` asks (D132). Unticking removes only the copy
/// the form showed as linked: a copy the API linked this save to, or one
/// linked since the form was rendered, is kept and reported. The errors
/// say the save went through and what stopped the other copy.
async fn other_copy(
    ui: &UiState,
    client: &ClientInfo,
    kind: ProviderKind,
    library: Library,
    id: i32,
    other: Library,
    posted: &PostedOthers,
) -> Result<OtherCopy, Vec<String>> {
    let failed = |error: &dyn std::fmt::Display| {
        vec![format!(
            "Saved for {}; the {} copy was not changed: {error}",
            library_label(library),
            library_label(other)
        )]
    };
    let copies = copies(ui, kind).await.map_err(|error| failed(&error))?;
    let want = posted.want.contains(&other);
    match linked_copy(&copies, id, other) {
        None if want => add_copy(ui, client, kind, library, id, other)
            .await
            .map(OtherCopy::Added)
            .map_err(|errors| {
                errors
                    .into_iter()
                    .flat_map(|error| failed(&error))
                    .collect()
            }),
        Some(copy) if !posted.shown.contains(&copy.id) => Ok(OtherCopy::Kept),
        Some(copy) if !want => ui
            .api()
            .send(
                Method::DELETE,
                &format!("{}/{}", kind.api(other), copy.id),
                None,
                Some(client),
            )
            .await
            .map(|_| OtherCopy::AsAsked)
            .map_err(|error| failed(&error.summary())),
        None | Some(_) => Ok(OtherCopy::AsAsked),
    }
}

/// Adds the `other` library's copy of copy `id` through that library's
/// API: its schema entry with this copy's name, tags, switches both have,
/// and the settings linked copies share, read as stored (not masked). The
/// API links the two (D129–D131, D177). Returns the new copy's id.
async fn add_copy(
    ui: &UiState,
    client: &ClientInfo,
    kind: ProviderKind,
    library: Library,
    id: i32,
    other: Library,
) -> Result<i32, Vec<String>> {
    let one = |error: &dyn std::fmt::Display| vec![error.to_string()];
    let source: Value = ui
        .api()
        .get(&format!("{}/{id}", kind.api(library)))
        .await
        .map_err(|error| one(&error.summary()))?;
    let implementation = text(&source["implementation"]);
    let (stored, shared) = stored_settings(ui, kind, library, id, &implementation)
        .await
        .map_err(|error| one(&error))?;
    let Some(mut copy) = template(ui, kind, other, &implementation)
        .await
        .map_err(|error| one(&error.summary()))?
    else {
        return Err(vec![format!("no {implementation} here")]);
    };
    copy["name"] = source["name"].clone();
    copy["tags"] = source["tags"].clone();
    let own = kind.switches(other);
    for key in own.iter().map(|(key, _)| *key).chain([
        "priority",
        "removeCompletedDownloads",
        "removeFailedDownloads",
    ]) {
        if !source[key].is_null() && !copy[key].is_null() {
            copy[key] = source[key].clone();
        }
    }
    if let Some(fields) = copy["fields"].as_array_mut() {
        for field in fields {
            let name = text(&field["name"]);
            if shared.contains(&name.as_str())
                && let Some(value) = stored.get(&name)
            {
                field["value"] = value.clone();
            }
        }
    }
    if let Value::Object(map) = &mut copy {
        map.remove("presets");
    }
    match ui
        .api()
        .send(Method::POST, kind.api(other), Some(&copy), Some(client))
        .await
    {
        Ok(added) => Ok(added["id"]
            .as_i64()
            .and_then(|id| i32::try_from(id).ok())
            .unwrap_or_default()),
        Err(ApiCallError::Validation(errors)) => {
            Err(errors.into_iter().map(|error| error.message).collect())
        }
        Err(error) => Err(vec![error.summary()]),
    }
}

/// Copy `id`'s stored settings and the keys linked copies share.
async fn stored_settings(
    ui: &UiState,
    kind: ProviderKind,
    library: Library,
    id: i32,
    implementation: &str,
) -> Result<(serde_json::Map<String, Value>, Vec<&'static str>), denkeeper_db::sqlx::Error> {
    Ok(match kind {
        ProviderKind::Indexers => (
            denkeeper_db::indexers::indexer(&ui.pool, library, id)
                .await?
                .map(|row| row.definition.settings)
                .unwrap_or_default(),
            denkeeper_indexers::SHARED_SETTINGS.to_vec(),
        ),
        ProviderKind::DownloadClients => (
            denkeeper_db::downloads::download_client(&ui.pool, id)
                .await?
                .map(|row| row.definition.settings)
                .unwrap_or_default(),
            denkeeper_download::find_implementation(implementation)
                .map(|implementation| implementation.shared_settings())
                .unwrap_or_default(),
        ),
        ProviderKind::Connections => (
            denkeeper_db::connections::connection(&ui.pool, library, id)
                .await?
                .map(|row| row.definition.settings)
                .unwrap_or_default(),
            denkeeper_notifications::find_implementation(implementation)
                .map(|implementation| implementation.shared_settings())
                .unwrap_or_default(),
        ),
        ProviderKind::ImportLists
        | ProviderKind::MovieImportLists
        | ProviderKind::MusicImportLists => (Default::default(), Vec::new()),
    })
}

/// `POST /settings/indexers/save`: add, update or (with `intent=test`) test.
pub async fn save_indexer(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save(&ui, &viewer, &client, ProviderKind::Indexers, &body).await
}

/// `POST /settings/downloadclients/save`.
pub async fn save_download_client(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save(&ui, &viewer, &client, ProviderKind::DownloadClients, &body).await
}

/// Removes a provider: every library's copy of a linked one (D132).
async fn delete(ui: &UiState, client: &ClientInfo, kind: ProviderKind, id: i32) -> Response {
    let mut doomed = vec![(Library::Series, id)];
    if kind.linked() {
        let copies = match copies(ui, kind).await {
            Ok(copies) => copies,
            Err(error) => return page_frame::server_error(&error),
        };
        let Some(copy) = copies.iter().find(|copy| copy.id == id) else {
            return Redirect::to(&format!("{}{}?notice=deleted", ui.url_base, kind.page()))
                .into_response();
        };
        doomed = copies
            .iter()
            .filter(|other| other.link_id == copy.link_id)
            .map(|other| (other.library, other.id))
            .collect();
    }
    // A client an indexer names stays, every copy of it: checked for all
    // first, so one copy refused doesn't leave the others deleted (I7).
    if kind == ProviderKind::DownloadClients {
        let ids: Vec<i32> = doomed.iter().map(|(_, id)| *id).collect();
        match denkeeper_db::downloads::indexers_naming_clients(&ui.pool, &ids).await {
            Ok(naming) if !naming.is_empty() => {
                return (
                    StatusCode::CONFLICT,
                    crate::api::download_client_provider::in_use(&naming),
                )
                    .into_response();
            }
            Ok(_) => {}
            Err(error) => return page_frame::server_error(&error),
        }
    }
    for (library, id) in doomed {
        let path = format!("{}/{id}", kind.api(library));
        if let Err(error) = ui
            .api()
            .send(Method::DELETE, &path, None, Some(client))
            .await
        {
            return (StatusCode::BAD_REQUEST, error.summary()).into_response();
        }
    }
    Redirect::to(&format!("{}{}?notice=deleted", ui.url_base, kind.page())).into_response()
}

pub async fn delete_indexer(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete(&ui, &client, ProviderKind::Indexers, id).await
}

pub async fn delete_download_client(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete(&ui, &client, ProviderKind::DownloadClients, id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn form_values_become_the_fields_types() {
        let mut resource = json!({
            "name": "old", "priority": 25, "enableRss": true,
            "fields": [
                {"name": "baseUrl", "type": "textbox", "value": "http://a"},
                {"name": "apiKey", "type": "textbox", "privacy": "apiKey", "value": "********"},
                {"name": "categories", "type": "select", "value": [5030]},
                {"name": "minimumSeeders", "type": "number", "value": 1},
                {"name": "seedCriteria.seedRatio", "type": "number", "isFloat": true, "value": null},
                {"name": "addPaused", "type": "checkbox", "value": true},
                {"name": "olderTvPriority", "type": "select", "value": 0,
                 "selectOptions": [{"value": 0, "name": "Last"}, {"value": 1, "name": "First"}]}
            ]
        });
        let posted = Posted(
            [
                ("name", "Jackett"),
                ("priority", "10"),
                ("enableAutomaticSearch", "on"),
                ("field.baseUrl", "http://jackett:9117/api"),
                ("field.apiKey", "********"),
                ("field.categories", "5030, 5040"),
                ("field.minimumSeeders", ""),
                ("field.seedCriteria.seedRatio", "1.5"),
                ("field.olderTvPriority", "1"),
            ]
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect(),
        );
        apply_form(
            &mut resource,
            ProviderKind::Indexers,
            Library::Series,
            &posted,
        );
        assert_eq!(resource["name"], "Jackett");
        assert_eq!(resource["priority"], 10);
        assert_eq!(resource["enableRss"], false, "an unticked box is off");
        assert_eq!(resource["enableAutomaticSearch"], true);
        let fields = &resource["fields"];
        assert_eq!(fields[0]["value"], "http://jackett:9117/api");
        assert_eq!(
            fields[1]["value"], "********",
            "the mask goes back, so the key stays"
        );
        assert_eq!(fields[2]["value"], json!([5030, 5040]));
        assert_eq!(fields[3]["value"], Value::Null);
        assert_eq!(fields[4]["value"], 1.5);
        assert_eq!(fields[5]["value"], false);
        assert_eq!(fields[6]["value"], 1);
    }

    #[test]
    fn fields_get_their_controls() {
        let fields = field_form::form_fields(
            &[
                json!({"name": "apiKey", "label": "API Key", "type": "textbox", "privacy": "apiKey", "value": "********"}),
                json!({"name": "categories", "type": "select", "value": [5030, 5040]}),
                json!({"name": "addPaused", "type": "checkbox", "value": true}),
            ],
            "field.",
        );
        let controls: Vec<&str> = fields.iter().map(|field| field.control).collect();
        assert_eq!(controls, ["password", "list", "checkbox"]);
        assert_eq!(fields[1].value, "5030, 5040");
        assert!(fields[2].checked, "a checkbox set true is checked");
    }
}
