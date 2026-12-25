//! Music > Library Import (D196, 22h): a music root folder's folders no
//! artist has, each with the artist Denkeeper takes it for, to confirm,
//! correct (another candidate, or a search on MusicBrainz) or leave out
//! before anything is added. Identifying the folders and adding the
//! confirmed artists run in the background (`IdentifyMusicFolders`,
//! `AddMusicFolders`, queued through the API, D30); the page shows how
//! far they are and refreshes itself as the folders change (live topic
//! `musicfolders`). Each choice is written at once, so a refresh keeps
//! it.

use std::collections::HashSet;

use askama::Template;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form};
use denkeeper_db::music::{
    self, FolderIdentification, MusicFolderMatch, MusicRootFolder, MusicRootFolderSettings,
};
use denkeeper_db::sqlx;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::music_library_import::folder_identity::{self, ArtistHit, Basis, Verdict};
use crate::music_library_import::{add_job, identify_job};
use crate::ui::activity_pages::Pager;
use crate::ui::music_pages::{MONITOR, MONITOR_NEW};
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::{self, Viewer};
use crate::ui::ui_state::UiState;

const PATH: &str = "/music/libraryimport";
/// Folders per page.
const PAGE_SIZE: usize = 50;

#[derive(Template)]
#[template(path = "music_library_import.html")]
struct LibraryImportPage {
    frame: PageFrame,
    here: String,
    /// Settings > Music, where music root folders are added.
    settings: String,
    notice: Option<String>,
    error: Option<String>,
    roots: Vec<RootRow>,
    root: Option<RootView>,
    pager: Option<Pager>,
}

struct RootRow {
    href: String,
    name: String,
    path: String,
    /// Folders listed so far.
    total: i64,
    pending: i64,
    review: i64,
}

/// The chosen root folder and its folders.
struct RootView {
    id: i32,
    name: String,
    path: String,
    /// What its artists are added with, in words.
    defaults: String,
    total: usize,
    identified: usize,
    percent: usize,
    identifying: bool,
    /// Folders are still pending, and nothing is identifying them.
    stopped: bool,
    adding: bool,
    /// Queued or being added.
    queued: usize,
    /// Folders are queued, and nothing is adding them.
    stranded: bool,
    /// Proposed: sure matches to confirm at once.
    sure: usize,
    /// What Add adds: the confirmed, and the stranded queued ones.
    to_add: usize,
    /// Refresh on a timer too while something runs.
    running: bool,
    page: usize,
    folders: Vec<FolderRow>,
}

struct FolderRow {
    id: i64,
    name: String,
    /// The status in words, and its badge's class.
    status: &'static str,
    badge: &'static str,
    /// Not identified yet.
    pending: bool,
    /// How its candidates were found, in words; empty before.
    found_by: &'static str,
    term: String,
    message: Option<String>,
    choices: Vec<CandidateChoice>,
    /// The chosen artist's label.
    chosen: Option<String>,
    /// No candidate chosen: the menu starts on "Pick the artist".
    none_chosen: bool,
    /// The user can still change it: confirm, search, leave out.
    open: bool,
    skipped: bool,
    /// The artist's page, once added.
    artist_link: Option<String>,
}

struct CandidateChoice {
    value: String,
    label: String,
    selected: bool,
    /// In the library already: shown, not choosable.
    existing: bool,
}

#[derive(Debug, Default, Deserialize)]
pub struct LibraryImportQuery {
    root: Option<i32>,
    page: Option<usize>,
    notice: Option<String>,
    count: Option<u64>,
}

/// The fields of the lookup's `ArtistResource` a search reads.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LookupArtist {
    /// Above 0 when the library has the artist.
    #[serde(default)]
    id: i32,
    #[serde(default)]
    artist_name: String,
    #[serde(default)]
    foreign_artist_id: String,
    #[serde(default)]
    disambiguation: String,
    #[serde(default)]
    artist_type: Option<String>,
}

impl LookupArtist {
    fn hit(&self) -> ArtistHit {
        ArtistHit {
            foreign_artist_id: self.foreign_artist_id.clone(),
            name: self.artist_name.clone(),
            disambiguation: self.disambiguation.clone(),
            artist_type: self.artist_type.clone(),
            ..ArtistHit::default()
        }
    }
}

fn option_label(options: &[(&'static str, &'static str)], value: &str) -> &'static str {
    options
        .iter()
        .find(|(key, _)| *key == value)
        .map_or("", |(_, label)| label)
}

fn status_words(status: &str) -> (&'static str, &'static str) {
    match status {
        "pending" => ("Waiting", "muted"),
        "proposed" => ("Match", "info"),
        "guessed" => ("Check", "warning"),
        "unmatched" => ("Needs you", "warning"),
        "error" => ("Lookup failed", "danger"),
        "confirmed" => ("Confirmed", "success"),
        "skipped" => ("Left out", "muted"),
        "queued" => ("To add", "info"),
        "adding" => ("Adding", "info"),
        "added" => ("Added", "success"),
        "failed" => ("Not added", "danger"),
        _ => ("Unknown", "muted"),
    }
}

fn found_by(basis: Option<&str>) -> &'static str {
    match basis {
        Some("tag-id") => "by the MusicBrainz id in its tags",
        Some("tags") => "by its tags",
        Some("folder") => "by the folder's name",
        Some("search") => "by your search",
        _ => "",
    }
}

fn notice_text(query: &LibraryImportQuery) -> Option<String> {
    let count = query.count.unwrap_or(0);
    let text = match query.notice.as_deref()? {
        "identifying" => {
            "Identifying the folders in the background; they appear here as they're identified."
                .to_owned()
        }
        "confirmed" => "Confirmed.".to_owned(),
        "confirmedAll" => format!("Confirmed {count} matches."),
        "adding" => {
            format!("Adding {count} artists in the background; each shows here once added.")
        }
        "skipped" => "Left out.".to_owned(),
        "included" => "Back for review.".to_owned(),
        "searched" => "Searched MusicBrainz: check the artist, then confirm it.".to_owned(),
        _ => return None,
    };
    Some(text)
}

fn folder_row(ui: &UiState, folder: &MusicFolderMatch) -> FolderRow {
    let candidates = folder_identity::candidates_of(&folder.candidates);
    let chosen = folder.chosen.as_deref();
    let choices: Vec<CandidateChoice> = candidates
        .iter()
        .map(|candidate| CandidateChoice {
            value: candidate.foreign_artist_id.clone(),
            label: candidate.label(),
            selected: Some(candidate.foreign_artist_id.as_str()) == chosen,
            existing: candidate.existing,
        })
        .collect();
    let (status, badge) = status_words(&folder.status);
    FolderRow {
        id: folder.id,
        name: folder.name.clone(),
        status,
        badge,
        pending: folder.status == "pending",
        found_by: found_by(folder.basis.as_deref()),
        term: folder.term.clone().unwrap_or_default(),
        message: folder.message.clone(),
        chosen: choices
            .iter()
            .find(|choice| choice.selected)
            .map(|choice| choice.label.clone()),
        none_chosen: !choices.iter().any(|choice| choice.selected),
        choices,
        open: matches!(
            folder.status.as_str(),
            "pending" | "proposed" | "guessed" | "unmatched" | "error" | "confirmed" | "failed"
        ),
        skipped: folder.status == "skipped",
        artist_link: chosen
            .filter(|_| folder.status == "added")
            .map(|id| format!("{}/music/{id}", ui.url_base)),
    }
}

/// What the root folder's artists are added with, in words.
async fn defaults_text(
    ui: &UiState,
    settings: &MusicRootFolderSettings,
) -> Result<String, sqlx::Error> {
    let quality = music::music_quality_profiles(&ui.pool)
        .await?
        .into_iter()
        .find(|profile| profile.id == settings.default_quality_profile_id)
        .map(|profile| profile.name)
        .unwrap_or_default();
    let metadata = music::music_metadata_profiles(&ui.pool)
        .await?
        .into_iter()
        .find(|profile| profile.id == settings.default_metadata_profile_id)
        .map(|profile| profile.name)
        .unwrap_or_default();
    let tags: Vec<String> = denkeeper_db::library::tags(&ui.pool)
        .await?
        .into_iter()
        .filter(|tag| settings.default_tags.contains(&tag.id))
        .map(|tag| tag.label)
        .collect();
    let mut text = format!(
        "quality profile {quality}, metadata profile {metadata}, monitoring {}, new albums {}",
        option_label(MONITOR, &settings.default_monitor_option),
        option_label(MONITOR_NEW, &settings.default_new_item_monitor_option),
    );
    if !tags.is_empty() {
        text = format!("{text}, tags {}", tags.join(", "));
    }
    Ok(text)
}

async fn root_view(
    ui: &UiState,
    root: &MusicRootFolder,
    folders: &[MusicFolderMatch],
    page: usize,
) -> Result<RootView, sqlx::Error> {
    let identifying = music::music_folder_job_active(
        &ui.pool,
        identify_job::COMMAND,
        &identify_job::command_body(root.id),
    )
    .await?;
    let adding =
        music::music_folder_job_active(&ui.pool, add_job::COMMAND, &add_job::command_body())
            .await?;
    let count = |statuses: &[&str]| {
        folders
            .iter()
            .filter(|folder| statuses.contains(&folder.status.as_str()))
            .count()
    };
    let pending = count(&["pending"]);
    let queued = count(&["queued", "adding"]);
    let stranded = queued > 0 && !adding;
    let total = folders.len();
    let identified = total - pending;
    Ok(RootView {
        id: root.id,
        name: root.settings.name.clone(),
        path: root.path.clone(),
        defaults: defaults_text(ui, &root.settings).await?,
        total,
        identified,
        percent: identified * 100 / total.max(1),
        identifying,
        stopped: pending > 0 && !identifying,
        adding,
        queued,
        stranded,
        sure: count(&["proposed"]),
        to_add: count(&["confirmed"]) + if stranded { queued } else { 0 },
        running: identifying || adding,
        page,
        folders: folders
            .iter()
            .skip((page - 1) * PAGE_SIZE)
            .take(PAGE_SIZE)
            .map(|folder| folder_row(ui, folder))
            .collect(),
    })
}

async fn build(
    ui: &UiState,
    viewer: &Viewer,
    query: &LibraryImportQuery,
    error: Option<String>,
) -> Result<LibraryImportPage, sqlx::Error> {
    let here = format!("{}{PATH}", ui.url_base);
    let roots = music::music_root_folders(&ui.pool).await?;
    let counts = music::music_folder_counts(&ui.pool).await?;
    let rows = roots
        .iter()
        .map(|root| {
            let count = counts
                .iter()
                .find(|count| count.root_folder_id == root.id)
                .cloned()
                .unwrap_or_default();
            RootRow {
                href: format!("{here}?root={}", root.id),
                name: root.settings.name.clone(),
                path: root.path.clone(),
                total: count.total,
                pending: count.pending,
                review: count.review,
            }
        })
        .collect();
    let mut view = None;
    let mut pager = None;
    if let Some(root) = query
        .root
        .and_then(|id| roots.iter().find(|root| root.id == id))
    {
        let folders = music::music_folder_matches(&ui.pool, root.id).await?;
        let pages = folders.len().div_ceil(PAGE_SIZE).max(1);
        let page = query.page.unwrap_or(1).clamp(1, pages);
        pager = Some(Pager {
            page: i32::try_from(page).unwrap_or(1),
            pages: i32::try_from(pages).unwrap_or(1),
            total: i32::try_from(folders.len()).unwrap_or(i32::MAX),
            link: format!("{here}?root={}&page=", root.id),
        });
        view = Some(root_view(ui, root, &folders, page).await?);
    }
    Ok(LibraryImportPage {
        frame: PageFrame::new(ui, viewer, "Library Import", PATH),
        settings: format!("{}/settings/music", ui.url_base),
        here,
        notice: notice_text(query),
        error,
        roots: rows,
        root: view,
        pager,
    })
}

async fn render(
    ui: &UiState,
    viewer: &Viewer,
    query: &LibraryImportQuery,
    error: Option<String>,
) -> Response {
    let status = if error.is_some() {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    match build(ui, viewer, query, error).await {
        Ok(page) => page_frame::render(&page, status),
        Err(error) => page_frame::server_error(&error),
    }
}

/// `GET /music/libraryimport`: the music root folders, and with `root`,
/// its folders for review.
pub async fn page(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<LibraryImportQuery>,
) -> Response {
    render(&ui, &viewer, &query, None).await
}

/// Why an action on the page didn't happen.
enum Refusal {
    /// Said on the page.
    Said(String),
    Broken(sqlx::Error),
}

impl From<sqlx::Error> for Refusal {
    fn from(error: sqlx::Error) -> Self {
        Self::Broken(error)
    }
}

/// What a done action says on the page that follows.
struct Done {
    notice: &'static str,
    count: Option<u64>,
}

impl Done {
    fn said(notice: &'static str) -> Self {
        Self {
            notice,
            count: None,
        }
    }
}

const BUSY: &str = "That folder can't be changed now: it's being added, or was.";
const GONE: &str = "That folder is no longer listed.";

fn field(fields: &[(String, String)], name: &str) -> Option<String> {
    fields
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.trim().to_owned())
}

/// `POST /music/libraryimport`: one action, by the button pressed:
/// `identify`, `confirmAll` and `add` for the root folder;
/// `confirm:<id>`, `skip:<id>`, `include:<id>` and `search:<id>` for a
/// folder. Enter in a search field searches for that folder. Back to the
/// page, saying what was done.
pub async fn submit(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Form(fields): Form<Vec<(String, String)>>,
) -> Response {
    let query = LibraryImportQuery {
        root: field(&fields, "root").and_then(|root| root.parse().ok()),
        page: field(&fields, "page").and_then(|page| page.parse().ok()),
        ..LibraryImportQuery::default()
    };
    let Some(root_id) = query.root else {
        return render(
            &ui,
            &viewer,
            &query,
            Some("Pick a music root folder first.".to_owned()),
        )
        .await;
    };
    match act(&ui, &client, root_id, &fields).await {
        Ok(done) => {
            let mut link = format!(
                "{}{PATH}?root={root_id}&page={}&notice={}",
                ui.url_base,
                query.page.unwrap_or(1),
                done.notice
            );
            if let Some(count) = done.count {
                link = format!("{link}&count={count}");
            }
            Redirect::to(&link).into_response()
        }
        Err(Refusal::Said(message)) => render(&ui, &viewer, &query, Some(message)).await,
        Err(Refusal::Broken(error)) => page_frame::server_error(&error),
    }
}

async fn act(
    ui: &UiState,
    client: &ClientInfo,
    root_id: i32,
    fields: &[(String, String)],
) -> Result<Done, Refusal> {
    let action = field(fields, "action").unwrap_or_default();
    let (verb, id) = match action.split_once(':') {
        Some((verb, id)) => (verb, id.parse::<i64>().ok()),
        None => (action.as_str(), None),
    };
    match (verb, id) {
        ("identify", _) => {
            queue(ui, client, identify_command(root_id)).await?;
            Ok(Done::said("identifying"))
        }
        ("confirmAll", _) => {
            let count = music::confirm_proposed_music_folders(&ui.pool, root_id).await?;
            Ok(Done {
                notice: "confirmedAll",
                count: Some(count),
            })
        }
        ("add", _) => add(ui, client, root_id).await,
        ("confirm", Some(id)) => confirm(ui, id, field(fields, &format!("choice_{id}"))).await,
        ("skip", Some(id)) => {
            if music::skip_music_folder(&ui.pool, id).await? {
                Ok(Done::said("skipped"))
            } else {
                Err(Refusal::Said(BUSY.to_owned()))
            }
        }
        ("include", Some(id)) => match music::include_music_folder(&ui.pool, id).await? {
            Some(status) => {
                // Never identified: identifying goes on with it.
                if status == "pending" {
                    queue(ui, client, identify_command(root_id)).await?;
                }
                Ok(Done::said("included"))
            }
            None => Err(Refusal::Said("That folder isn't left out.".to_owned())),
        },
        ("search", Some(id)) => search(ui, id, field(fields, &format!("term_{id}"))).await,
        // Enter in a search field: the folder whose field has text.
        ("search" | "", None) => {
            let typed = fields.iter().find_map(|(key, value)| {
                let id = key.strip_prefix("term_")?.parse::<i64>().ok()?;
                (!value.trim().is_empty()).then_some(id)
            });
            match typed {
                Some(id) => search(ui, id, field(fields, &format!("term_{id}"))).await,
                None => Err(Refusal::Said("Type a name to search for.".to_owned())),
            }
        }
        _ => Err(Refusal::Said(format!(
            "Unknown action \u{201c}{action}\u{201d}."
        ))),
    }
}

fn identify_command(root_id: i32) -> Value {
    json!({ "name": identify_job::COMMAND, "rootFolderId": root_id })
}

/// Queues a command through the API (D30).
async fn queue(ui: &UiState, client: &ClientInfo, body: Value) -> Result<(), Refusal> {
    ui.api()
        .send(Method::POST, "/api/v5/command", Some(&body), Some(client))
        .await
        .map(|_| ())
        .map_err(|error| Refusal::Said(error.summary()))
}

async fn add(ui: &UiState, client: &ClientInfo, root_id: i32) -> Result<Done, Refusal> {
    let newly = music::queue_confirmed_music_folders(&ui.pool, root_id).await?;
    if newly == 0 && !music::music_folders_queued(&ui.pool).await? {
        return Err(Refusal::Said(
            "Confirm at least one folder's artist first.".to_owned(),
        ));
    }
    queue(ui, client, json!({ "name": add_job::COMMAND })).await?;
    Ok(Done {
        notice: "adding",
        count: Some(newly),
    })
}

async fn confirm(ui: &UiState, id: i64, choice: Option<String>) -> Result<Done, Refusal> {
    let Some(folder) = music::music_folder_match(&ui.pool, id).await? else {
        return Err(Refusal::Said(GONE.to_owned()));
    };
    let Some(chosen) = choice.filter(|chosen| !chosen.is_empty()) else {
        return Err(Refusal::Said(format!(
            "Pick the artist for {} first.",
            folder.name
        )));
    };
    let candidates = folder_identity::candidates_of(&folder.candidates);
    match candidates
        .iter()
        .find(|candidate| candidate.foreign_artist_id == chosen)
    {
        None => {
            return Err(Refusal::Said(format!(
                "Pick one of the artists offered for {}.",
                folder.name
            )));
        }
        Some(candidate) if candidate.existing => {
            return Err(Refusal::Said(format!(
                "{} is already in the library.",
                candidate.name
            )));
        }
        Some(_) => {}
    }
    if !music::confirm_music_folder(&ui.pool, id, &chosen).await? {
        return Err(Refusal::Said(BUSY.to_owned()));
    }
    Ok(Done::said("confirmed"))
}

/// The user's search for a folder's artist, through the API's lookup:
/// its candidates replaced by what it found, ranked, the best chosen for
/// the user to confirm.
async fn search(ui: &UiState, id: i64, term: Option<String>) -> Result<Done, Refusal> {
    let Some(term) = term.filter(|term| !term.is_empty()) else {
        return Err(Refusal::Said("Type a name to search for.".to_owned()));
    };
    if music::music_folder_match(&ui.pool, id).await?.is_none() {
        return Err(Refusal::Said(GONE.to_owned()));
    }
    let path = format!(
        "/api/v1/artist/lookup?term={}",
        ui_access::percent_encode(&term)
    );
    let found: Vec<LookupArtist> = ui
        .api()
        .get(&path)
        .await
        .map_err(|error| Refusal::Said(error.summary()))?;
    let hits: Vec<ArtistHit> = found.iter().map(LookupArtist::hit).collect();
    let library: HashSet<String> = found
        .iter()
        .filter(|artist| artist.id > 0)
        .map(|artist| artist.foreign_artist_id.clone())
        .collect();
    let candidates = folder_identity::rank_candidates(&term, &hits, &library);
    let proposal = folder_identity::propose(Basis::Search, &candidates);
    // The user confirms what a search found, whatever its match.
    let verdict = if proposal.chosen.is_some() {
        Verdict::Guessed
    } else {
        Verdict::Unmatched
    };
    let identification = FolderIdentification {
        status: verdict.as_str().to_owned(),
        basis: Some(Basis::Search.as_str().to_owned()),
        term: Some(term),
        candidates: folder_identity::candidates_value(&candidates),
        chosen: proposal.chosen,
        message: proposal.message,
    };
    if !music::replace_folder_candidates(&ui.pool, id, &identification).await? {
        return Err(Refusal::Said(BUSY.to_owned()));
    }
    Ok(Done::said("searched"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_status_has_words() {
        for status in [
            "pending",
            "proposed",
            "guessed",
            "unmatched",
            "error",
            "confirmed",
            "skipped",
            "queued",
            "adding",
            "added",
            "failed",
        ] {
            assert_ne!(status_words(status).0, "Unknown", "{status} has words");
        }
    }

    #[test]
    fn notices_say_what_was_done() {
        let query = LibraryImportQuery {
            notice: Some("adding".to_owned()),
            count: Some(3),
            ..LibraryImportQuery::default()
        };
        assert_eq!(
            notice_text(&query).as_deref(),
            Some("Adding 3 artists in the background; each shows here once added."),
            "with the count"
        );
        let unknown = LibraryImportQuery {
            notice: Some("nope".to_owned()),
            ..LibraryImportQuery::default()
        };
        assert_eq!(
            notice_text(&unknown),
            None,
            "an unknown notice says nothing"
        );
    }
}
