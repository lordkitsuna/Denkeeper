//! Music > Library Import (D198, step 23; D196 before it): a music root
//! folder's albums as they are on disk, each with the MusicBrainz
//! release Denkeeper takes it for or as a local album, to confirm,
//! correct (another release, a search on MusicBrainz, a local album) or
//! leave out before anything is added. Walking and identifying the
//! folders and adding the confirmed albums run in the background
//! (`IdentifyMusicFolders`, `AddMusicFolders`, queued through the API,
//! D30); the page shows how far they are and refreshes itself as the
//! albums change (live topic `musicfolders`). It pages (50 a page) and
//! filters by status. Each choice is written at once, so a refresh keeps
//! it.

use askama::Template;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form};
use denkeeper_db::music::{
    self, AddedAlbumLink, FolderAlbumStatusCount, MusicFolderAlbum, MusicRootFolder,
    MusicRootFolderSettings,
};
use denkeeper_db::sqlx;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::music_library_import::album_identity::{self, AlbumCandidate, LOCAL};
use crate::music_library_import::{add_job, identify_job};
use crate::ui::activity_pages::Pager;
use crate::ui::music_pages::{MONITOR, MONITOR_NEW};
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

const PATH: &str = "/music/libraryimport";
/// Albums per page: [`page_frame::PAGE_SIZE`], as the albums' query
/// takes it.
const PAGE_SIZE: i64 = page_frame::PAGE_SIZE as i64;

/// The status filter: its query value, label and the statuses it shows
/// (all of them when empty).
const FILTERS: [(&str, &str, &[&str]); 8] = [
    ("all", "All", &[]),
    ("match", "Match", &["proposed"]),
    ("check", "Check", &["guessed"]),
    ("local", "Local", &["local"]),
    ("needs", "Needs you", &["error", "failed"]),
    ("confirmed", "Confirmed", &["confirmed", "queued", "adding"]),
    ("added", "Added", &["added"]),
    ("skipped", "Skipped", &["skipped"]),
];

#[derive(Template)]
#[template(path = "music_library_import.html")]
struct LibraryImportPage {
    frame: PageFrame,
    here: String,
    /// Media Management's Music tab, where music root folders are added.
    settings: String,
    notice: Option<String>,
    error: Option<String>,
    roots: Vec<RootRow>,
    root: Option<RootView>,
    pager: Option<Pager>,
    /// Music import lists a library reset paused (D217), still off.
    paused_lists: i64,
    /// The chosen root folder's id, for the form that turns them on.
    root_id: Option<i32>,
}

struct RootRow {
    href: String,
    name: String,
    path: String,
    /// Albums listed so far.
    total: i64,
    pending: i64,
    review: i64,
}

struct FilterLink {
    label: &'static str,
    count: i64,
    href: String,
    chosen: bool,
}

/// The chosen root folder and its albums.
struct RootView {
    id: i32,
    name: String,
    path: String,
    /// What new artists are added with, in words.
    defaults: String,
    total: i64,
    identified: i64,
    percent: i64,
    identifying: bool,
    /// Albums are still pending, and nothing is identifying them.
    stopped: bool,
    adding: bool,
    /// Queued or being added.
    queued: i64,
    /// Albums are queued, and nothing is adding them.
    stranded: bool,
    /// Proposed: sure matches to confirm at once.
    sure: i64,
    /// To be local albums, to confirm at once.
    local: i64,
    /// What Add adds: the confirmed, and the stranded queued ones.
    to_add: i64,
    /// Refresh on a timer too while something runs.
    running: bool,
    /// The folders the last walk couldn't read, relative to the root
    /// folder: the albums listed under them were kept as they were.
    unreadable: Vec<String>,
    /// The filter's query value.
    show: String,
    filters: Vec<FilterLink>,
    page: i32,
    albums: Vec<AlbumRow>,
}

struct AlbumRow {
    id: i64,
    /// The row above's id, `0` for the first: an action on this row comes
    /// back scrolled to it, which stays put when this one leaves the
    /// filter.
    previous: i64,
    name: String,
    /// `12 files, FLAC`.
    files: String,
    /// What the tags (else the folder's name) say: `Album · Artist · 2001`.
    tags: String,
    /// The status in words, and its badge's class.
    status: &'static str,
    badge: &'static str,
    /// How its candidates were found, in words; empty before.
    found_by: &'static str,
    term: String,
    message: Option<String>,
    choices: Vec<CandidateChoice>,
    /// The chosen release's label, or the local album's.
    chosen: Option<String>,
    /// Nothing chosen: the menu starts on "Pick the release".
    none_chosen: bool,
    /// The user can still change it: confirm, search, leave out.
    open: bool,
    skipped: bool,
    /// The album's page, once added.
    album_link: Option<String>,
}

struct CandidateChoice {
    value: String,
    label: String,
    selected: bool,
}

#[derive(Debug, Default, Deserialize)]
pub struct LibraryImportQuery {
    root: Option<i32>,
    page: Option<i32>,
    show: Option<String>,
    notice: Option<String>,
    count: Option<u64>,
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
        "local" => ("Local", "warning"),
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
        Some("fingerprint") => "by the files' fingerprints",
        Some("search") => "by your search",
        Some("none") => "by nothing: no tags or name to search by",
        _ => "",
    }
}

/// The filter's statuses for its query value; `all`'s for any other.
fn filter_statuses(show: &str) -> (&'static str, Vec<String>) {
    let &(key, _, statuses) = FILTERS
        .iter()
        .find(|(key, _, _)| *key == show)
        .unwrap_or(&FILTERS[0]);
    (
        key,
        statuses.iter().map(|status| (*status).to_owned()).collect(),
    )
}

fn notice_text(query: &LibraryImportQuery) -> Option<String> {
    let count = query.count.unwrap_or(0);
    let text = match query.notice.as_deref()? {
        "identifying" => {
            "Looking at the folders in the background; the albums appear here as they're identified."
                .to_owned()
        }
        "confirmed" => "Confirmed.".to_owned(),
        "confirmedLocal" => "Confirmed as a local album.".to_owned(),
        "confirmedSure" => format!("Confirmed {count} sure matches."),
        "confirmedLocals" => format!("Confirmed {count} local albums."),
        "adding" => {
            format!("Adding {count} albums in the background; each shows here once added.")
        }
        "skipped" => "Left out.".to_owned(),
        "included" => "Back for review.".to_owned(),
        "searching" => {
            "Searching MusicBrainz in the background; the releases it finds appear here.".to_owned()
        }
        "listsResumed" => format!("Turned {count} import lists back on."),
        _ => return None,
    };
    Some(text)
}

/// `12 files, FLAC and Opus`: how many, of which formats.
fn files_text(files: &[String]) -> String {
    let mut formats: Vec<String> = Vec::new();
    for file in files {
        let format = std::path::Path::new(file)
            .extension()
            .map(|extension| extension.to_string_lossy().to_uppercase())
            .unwrap_or_default();
        if !format.is_empty() && !formats.contains(&format) {
            formats.push(format);
        }
    }
    let count = match files.len() {
        1 => "1 file".to_owned(),
        count => format!("{count} files"),
    };
    if formats.is_empty() {
        count
    } else {
        format!("{count}, {}", formats.join(", "))
    }
}

/// `Album · Artist · 2001`, the parts known.
fn tags_text(album: &MusicFolderAlbum) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.extend(album.tag_album.clone());
    parts.extend(album.tag_artist.clone());
    parts.extend(album.tag_year.map(|year| year.to_string()));
    parts.join(" \u{b7} ")
}

/// `Local album: Album by Artist`.
fn local_label(album: &MusicFolderAlbum) -> String {
    let title = album.tag_album.as_deref().unwrap_or(&album.name);
    match album.tag_artist.as_deref() {
        Some(artist) => format!("Local album: {title} by {artist}"),
        None => format!("Local album: {title}"),
    }
}

fn candidate_label(candidate: &AlbumCandidate) -> String {
    let label = candidate.label();
    if candidate.existing {
        format!("{label} (in your library)")
    } else {
        label
    }
}

fn album_row(
    ui: &UiState,
    album: &MusicFolderAlbum,
    previous: i64,
    links: &[AddedAlbumLink],
) -> AlbumRow {
    let candidates = album_identity::candidates_of(&album.candidates);
    let chosen = album.chosen.as_deref();
    let mut choices: Vec<CandidateChoice> = candidates
        .iter()
        .map(|candidate| CandidateChoice {
            value: candidate.foreign_release_id.clone(),
            label: candidate_label(candidate),
            selected: Some(candidate.foreign_release_id.as_str()) == chosen,
        })
        .collect();
    choices.push(CandidateChoice {
        value: LOCAL.to_owned(),
        label: local_label(album),
        selected: chosen == Some(LOCAL),
    });
    let (status, badge) = status_words(&album.status);
    let chosen_label = match chosen {
        Some(LOCAL) => Some(local_label(album)),
        Some(id) => Some(
            choices
                .iter()
                .find(|choice| choice.value == id)
                .map_or_else(|| id.to_owned(), |choice| choice.label.clone()),
        ),
        None => None,
    };
    AlbumRow {
        id: album.id,
        previous,
        name: album.name.clone(),
        files: files_text(&album.files),
        tags: tags_text(album),
        status,
        badge,
        found_by: found_by(album.basis.as_deref()),
        term: album.term.clone().unwrap_or_default(),
        message: album.message.clone(),
        none_chosen: !choices.iter().any(|choice| choice.selected),
        choices,
        chosen: chosen_label,
        open: matches!(
            album.status.as_str(),
            "pending" | "proposed" | "guessed" | "local" | "error" | "confirmed" | "failed"
        ),
        skipped: album.status == "skipped",
        album_link: album
            .album_id
            .and_then(|id| links.iter().find(|link| link.id == id))
            .map(|link| format!("{}/music/album/{}", ui.url_base, link.foreign_album_id)),
    }
}

/// What the root folder's new artists are added with, in words.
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
    let tags: Vec<String> = denkeeper_db::library::tags(&ui.pool)
        .await?
        .into_iter()
        .filter(|tag| settings.default_tags.contains(&tag.id))
        .map(|tag| tag.label)
        .collect();
    let mut text = format!(
        "quality profile {quality}, monitoring {}, new albums {}",
        option_label(MONITOR, &settings.default_monitor_option),
        option_label(MONITOR_NEW, &settings.default_new_item_monitor_option),
    );
    if !tags.is_empty() {
        text = format!("{text}, tags {}", tags.join(", "));
    }
    Ok(text)
}

fn count_of(counts: &[FolderAlbumStatusCount], statuses: &[&str]) -> i64 {
    counts
        .iter()
        .filter(|count| statuses.contains(&count.status.as_str()))
        .map(|count| count.count)
        .sum()
}

async fn root_view(
    ui: &UiState,
    here: &str,
    root: &MusicRootFolder,
    query: &LibraryImportQuery,
) -> Result<(RootView, Pager), sqlx::Error> {
    let identifying = music::music_folder_job_active(
        &ui.pool,
        identify_job::COMMAND,
        &identify_job::command_body(root.id),
    )
    .await?;
    let adding =
        music::music_folder_job_active(&ui.pool, add_job::COMMAND, &add_job::command_body())
            .await?;
    let counts = music::folder_album_status_counts(&ui.pool, root.id).await?;
    let (show, statuses) = filter_statuses(query.show.as_deref().unwrap_or_default());
    let shown = if statuses.is_empty() {
        counts.iter().map(|count| count.count).sum()
    } else {
        let wanted: Vec<&str> = statuses.iter().map(String::as_str).collect();
        count_of(&counts, &wanted)
    };
    let total_shown = i32::try_from(shown).unwrap_or(i32::MAX);
    let pages = i32::try_from((shown + PAGE_SIZE - 1) / PAGE_SIZE)
        .unwrap_or(i32::MAX)
        .max(1);
    let page = query.page.unwrap_or(1).clamp(1, pages);
    let rows = music::folder_albums(
        &ui.pool,
        root.id,
        &statuses,
        i64::from(page - 1) * PAGE_SIZE,
        PAGE_SIZE,
    )
    .await?;
    let album_ids: Vec<i32> = rows.iter().filter_map(|row| row.album_id).collect();
    let links = music::added_album_links(&ui.pool, &album_ids).await?;
    let total: i64 = counts.iter().map(|count| count.count).sum();
    let pending = count_of(&counts, &["pending"]);
    let queued = count_of(&counts, &["queued", "adding"]);
    let stranded = queued > 0 && !adding;
    let identified = total - pending;
    let unreadable = music::music_root_unreadable_folders(&ui.pool, root.id)
        .await?
        .iter()
        .map(|folder| {
            std::path::Path::new(folder)
                .strip_prefix(&root.path)
                .map_or_else(
                    |_| folder.clone(),
                    |relative| relative.to_string_lossy().into_owned(),
                )
        })
        .collect();
    let link = format!("{here}?root={}&show={show}&page=", root.id);
    let filters = FILTERS
        .iter()
        .map(|&(key, label, statuses)| FilterLink {
            label,
            count: if statuses.is_empty() {
                total
            } else {
                count_of(&counts, statuses)
            },
            href: format!("{here}?root={}&show={key}", root.id),
            chosen: key == show,
        })
        .collect();
    let view = RootView {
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
        sure: count_of(&counts, &["proposed"]),
        local: count_of(&counts, &["local"]),
        to_add: count_of(&counts, &["confirmed"]) + if stranded { queued } else { 0 },
        running: identifying || adding,
        unreadable,
        show: show.to_owned(),
        filters,
        page,
        albums: rows
            .iter()
            .zip(std::iter::once(0).chain(rows.iter().map(|row| row.id)))
            .map(|(row, previous)| album_row(ui, row, previous, &links))
            .collect(),
    };
    Ok((view, Pager::new(page, total_shown, link)))
}

async fn build(
    ui: &UiState,
    viewer: &Viewer,
    query: &LibraryImportQuery,
    error: Option<String>,
) -> Result<LibraryImportPage, sqlx::Error> {
    let here = format!("{}{PATH}", ui.url_base);
    let roots = music::music_root_folders(&ui.pool).await?;
    let counts = music::folder_album_counts(&ui.pool).await?;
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
        let (shown, paged) = root_view(ui, &here, root, query).await?;
        view = Some(shown);
        pager = Some(paged);
    }
    let paused_lists = music::music_import_lists_paused_by_reset(&ui.pool).await?;
    Ok(LibraryImportPage {
        frame: PageFrame::new(ui, viewer, "Library Import", PATH),
        paused_lists,
        root_id: view.as_ref().map(|shown: &RootView| shown.id),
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
/// its albums for review, `show` filtering them by status and `page`
/// paging them.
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

const BUSY: &str = "That album can't be changed now: it's being added, or was.";
const GONE: &str = "That album is no longer listed.";

fn field(fields: &[(String, String)], name: &str) -> Option<String> {
    fields
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.trim().to_owned())
}

/// `POST /music/libraryimport`: one action, by the button pressed:
/// `resumeLists` turns on the import lists a library reset paused (with
/// or without a root folder); `identify`, `confirmSure`, `confirmLocal`
/// and `add` for the root folder; `confirm:<id>` (with `choice_<id>`, a
/// release or `local`), `local:<id>`, `skip:<id>`, `include:<id>` and
/// `search:<id>` (with `term_<id>`) for an album. Enter in a search field
/// searches for that album. Back to the same page and filter, saying
/// what was done.
pub async fn submit(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Form(fields): Form<Vec<(String, String)>>,
) -> Response {
    let query = LibraryImportQuery {
        root: field(&fields, "root").and_then(|root| root.parse::<i32>().ok()),
        page: field(&fields, "page").and_then(|page| page.parse::<i32>().ok()),
        show: field(&fields, "show"),
        ..LibraryImportQuery::default()
    };
    if field(&fields, "action").as_deref() == Some("resumeLists") {
        return match music::resume_music_import_lists_paused_by_reset(&ui.pool).await {
            Ok(count) => {
                let mut link = format!("{}{PATH}?", ui.url_base);
                if let Some(root_id) = query.root {
                    link = format!("{link}root={root_id}&");
                }
                Redirect::to(&format!("{link}notice=listsResumed&count={count}")).into_response()
            }
            Err(error) => page_frame::server_error(&error),
        };
    }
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
            let (show, _) = filter_statuses(query.show.as_deref().unwrap_or_default());
            let mut link = format!(
                "{}{PATH}?root={root_id}&show={show}&page={}&notice={}",
                ui.url_base,
                query.page.unwrap_or(1),
                done.notice
            );
            if let Some(count) = done.count {
                link = format!("{link}&count={count}");
            }
            // Back where the album acted on was, not the top of the page.
            if let Some(anchor) = row_anchor(&fields) {
                link = format!("{link}#{anchor}");
            }
            Redirect::to(&link).into_response()
        }
        Err(Refusal::Said(message)) => render(&ui, &viewer, &query, Some(message)).await,
        Err(Refusal::Broken(error)) => page_frame::server_error(&error),
    }
}

/// Where an album's action comes back to: the row above it (`album-<id>`),
/// or the table's top for the first row; `None` for a root folder's
/// action.
fn row_anchor(fields: &[(String, String)]) -> Option<String> {
    let action = field(fields, "action")?;
    let (_, id) = action.split_once(':')?;
    let id: i64 = id.parse().ok()?;
    let previous = field(fields, &format!("previous_{id}"))
        .and_then(|previous| previous.parse::<i64>().ok())
        .filter(|previous| *previous > 0);
    Some(previous.map_or_else(
        || "albums".to_owned(),
        |previous| format!("album-{previous}"),
    ))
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
        ("confirmSure", _) => {
            let count =
                music::confirm_folder_albums_with_status(&ui.pool, root_id, "proposed").await?;
            Ok(Done {
                notice: "confirmedSure",
                count: Some(count),
            })
        }
        ("confirmLocal", _) => {
            let count =
                music::confirm_folder_albums_with_status(&ui.pool, root_id, "local").await?;
            Ok(Done {
                notice: "confirmedLocals",
                count: Some(count),
            })
        }
        ("add", _) => add(ui, client, root_id).await,
        ("confirm", Some(id)) => confirm(ui, id, field(fields, &format!("choice_{id}"))).await,
        ("local", Some(id)) => confirm(ui, id, Some(LOCAL.to_owned())).await,
        ("skip", Some(id)) => {
            if music::skip_folder_album(&ui.pool, id).await? {
                Ok(Done::said("skipped"))
            } else {
                Err(Refusal::Said(BUSY.to_owned()))
            }
        }
        ("include", Some(id)) => match music::include_folder_album(&ui.pool, id).await? {
            Some(status) => {
                // Never identified: identifying goes on with it.
                if status == "pending" {
                    queue(ui, client, identify_command(root_id)).await?;
                }
                Ok(Done::said("included"))
            }
            None => Err(Refusal::Said("That album isn't left out.".to_owned())),
        },
        ("search", Some(id)) => {
            search(
                ui,
                client,
                root_id,
                id,
                field(fields, &format!("term_{id}")),
            )
            .await
        }
        // Enter in a search field: the album whose field has text.
        ("search" | "", None) => {
            let typed = fields.iter().find_map(|(key, value)| {
                let id = key.strip_prefix("term_")?.parse::<i64>().ok()?;
                (!value.trim().is_empty()).then_some(id)
            });
            match typed {
                Some(id) => {
                    search(
                        ui,
                        client,
                        root_id,
                        id,
                        field(fields, &format!("term_{id}")),
                    )
                    .await
                }
                None => Err(Refusal::Said(
                    "Type an album, or a MusicBrainz release's link, to search for.".to_owned(),
                )),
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
    let newly = music::queue_confirmed_folder_albums(&ui.pool, root_id).await?;
    if newly == 0 && !music::any_folder_albums_to_add(&ui.pool).await? {
        return Err(Refusal::Said(
            "Confirm at least one album first.".to_owned(),
        ));
    }
    queue(ui, client, json!({ "name": add_job::COMMAND })).await?;
    Ok(Done {
        notice: "adding",
        count: Some(newly),
    })
}

/// The user's choice for an album confirmed: one of the releases
/// offered, or a local album.
async fn confirm(ui: &UiState, id: i64, choice: Option<String>) -> Result<Done, Refusal> {
    let Some(album) = music::folder_album(&ui.pool, id).await? else {
        return Err(Refusal::Said(GONE.to_owned()));
    };
    let Some(chosen) = choice.filter(|chosen| !chosen.is_empty()) else {
        return Err(Refusal::Said(format!(
            "Pick the release for {} first.",
            album.name
        )));
    };
    let offered = chosen == LOCAL
        || album_identity::candidates_of(&album.candidates)
            .iter()
            .any(|candidate| candidate.foreign_release_id == chosen);
    if !offered {
        return Err(Refusal::Said(format!(
            "Pick one of the releases offered for {}, or search for another.",
            album.name
        )));
    }
    if !music::confirm_folder_album(&ui.pool, id, &chosen).await? {
        return Err(Refusal::Said(BUSY.to_owned()));
    }
    Ok(Done::said(if chosen == LOCAL {
        "confirmedLocal"
    } else {
        "confirmed"
    }))
}

/// The user's search for an album's release: the album pending again
/// with the term, and the identification queued, which searches
/// MusicBrainz in the background; what it finds shows live.
async fn search(
    ui: &UiState,
    client: &ClientInfo,
    root_id: i32,
    id: i64,
    term: Option<String>,
) -> Result<Done, Refusal> {
    let Some(term) = term.filter(|term| !term.is_empty()) else {
        return Err(Refusal::Said(
            "Type an album, or a MusicBrainz release's link, to search for.".to_owned(),
        ));
    };
    if music::folder_album(&ui.pool, id).await?.is_none() {
        return Err(Refusal::Said(GONE.to_owned()));
    }
    if !music::search_folder_album(&ui.pool, id, &term).await? {
        return Err(Refusal::Said(BUSY.to_owned()));
    }
    queue(ui, client, identify_command(root_id)).await?;
    Ok(Done::said("searching"))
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
            "local",
            "error",
            "confirmed",
            "skipped",
            "queued",
            "adding",
            "added",
            "failed",
        ] {
            assert_ne!(status_words(status).0, "Unknown", "{status} has words");
            assert!(
                FILTERS
                    .iter()
                    .any(|(_, _, statuses)| statuses.is_empty() || statuses.contains(&status)),
                "{status} is under a filter"
            );
        }
    }

    #[test]
    fn filters_read_their_statuses() {
        assert_eq!(
            filter_statuses("needs"),
            ("needs", vec!["error".to_owned(), "failed".to_owned()]),
            "needs you"
        );
        assert_eq!(
            filter_statuses("nope"),
            ("all", Vec::new()),
            "anything else is all"
        );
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
            Some("Adding 3 albums in the background; each shows here once added."),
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

    #[test]
    fn files_say_how_many_of_which_formats() {
        let files = ["/m/a/01.flac", "/m/a/02.FLAC", "/m/a/03.opus"].map(str::to_owned);
        assert_eq!(
            files_text(&files),
            "3 files, FLAC, OPUS",
            "formats once each"
        );
        assert_eq!(
            files_text(&["/m/a/01.wma".to_owned()]),
            "1 file, WMA",
            "one"
        );
    }
}
