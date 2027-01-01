//! `/settings/profiles` and `/settings/quality`: quality profiles (allowed
//! qualities and their order, sizes, cutoff, format scores) and quality
//! titles, through `/api/v5/qualityprofile` and `/api/v5/qualitydefinition`
//! (step 8e3); the movies' through `/api/v3` on the Movies tab (D103,
//! D269), the music's through `/api/v1` on the Music tab (D177).
//! Upstream: `frontend/src/Settings/{Profiles/Quality,Quality}`.

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::Value;

use denkeeper_profiles::Library as Kind;

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame, SettingsTabs, Tab};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// Which library's profiles a page edits: the shows' through `/api/v5`,
/// the movies' through `/api/v3` (D103), or the music's through `/api/v1`
/// (D177); each is a tab of its page (D269).
#[derive(Debug, Clone, Copy)]
pub struct Library {
    pub(crate) api: &'static str,
    pub(crate) profiles: &'static str,
    quality: &'static str,
    kind: Kind,
}

impl Library {
    /// The shows' library (Sonarr's API and wording).
    pub(crate) fn shows(self) -> bool {
        self.kind == Kind::Series
    }

    /// The music library (Lidarr's API and wording).
    pub(crate) fn music(self) -> bool {
        self.kind == Kind::Music
    }

    /// Radarr and Lidarr keep sizes on the quality definitions; Sonarr
    /// v5 on each profile's qualities.
    fn sizes_on_definitions(self) -> bool {
        self.kind != Kind::Series
    }
}

pub const SHOWS: Library = Library {
    api: "/api/v5",
    profiles: "/settings/profiles",
    quality: "/settings/quality",
    kind: Kind::Series,
};

pub const MOVIES: Library = Library {
    api: "/api/v3",
    profiles: "/settings/movies/profiles",
    quality: "/settings/movies/quality",
    kind: Kind::Movies,
};

pub const MUSIC: Library = Library {
    api: "/api/v1",
    profiles: "/settings/music/profiles",
    quality: "/settings/music/quality",
    kind: Kind::Music,
};

fn notice(key: Option<&str>) -> Option<&'static str> {
    Some(match key? {
        "saved" => "Saved.",
        "deleted" => "Profile removed.",
        "notdeleted" => "The profile couldn't be removed.",
        _ => return None,
    })
}

#[derive(Debug, Deserialize)]
pub struct NoticeQuery {
    pub(crate) notice: Option<String>,
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// The posted form, by hand: the item rows repeat a pattern of names.
struct Posted(Vec<(String, String)>);

impl Posted {
    fn read(body: &Bytes) -> Self {
        Self(form_urlencoded::parse(body).into_owned().collect())
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// An optional decimal from a form; empty is `null` (no limit).
fn decimal(text: Option<&str>) -> Value {
    text.map(str::trim)
        .filter(|text| !text.is_empty())
        .and_then(|text| text.parse::<f64>().ok())
        .map_or(Value::Null, Value::from)
}

fn integer(text: Option<&str>, default: i64) -> i64 {
    text.and_then(|text| text.trim().parse().ok())
        .unwrap_or(default)
}

// ---- Profile list ----

#[derive(Template)]
#[template(path = "settings_profiles.html")]
struct ProfilesPage {
    frame: PageFrame,
    here: String,
    /// The shows' page names series in its help, the movies' movies and
    /// the music's artists.
    shows: bool,
    /// Lidarr's page links its metadata profiles.
    music: bool,
    notice: Option<&'static str>,
    error: Option<String>,
    rows: Vec<ProfileRow>,
    delay_rows: Vec<crate::ui::delay_profile_pages::DelayRow>,
    release_rows: Vec<crate::ui::release_profile_pages::ReleaseRow>,
}

struct ProfileRow {
    id: i64,
    name: String,
    upgrades: bool,
    cutoff: String,
    allowed: Vec<String>,
}

/// An item's label: the group's name or the quality's.
fn item_name(item: &Value) -> String {
    match item["quality"]["name"].as_str() {
        Some(name) => name.to_owned(),
        None => text(&item["name"]),
    }
}

/// The id the cutoff names an item by: the quality's id, or the group's.
fn item_id(item: &Value) -> i64 {
    item["quality"]["id"]
        .as_i64()
        .unwrap_or_else(|| item["id"].as_i64().unwrap_or_default())
}

async fn profiles_page(
    library: Library,
    ui: &UiState,
    viewer: &Viewer,
    notice: Option<&'static str>,
    error: Option<String>,
) -> Response {
    let profiles: Vec<Value> = match ui
        .api()
        .get(&format!("{}/qualityprofile", library.api))
        .await
    {
        Ok(profiles) => profiles,
        Err(error) => return page_frame::server_error(&error),
    };
    let rows = profiles
        .iter()
        .map(|profile| {
            let items: Vec<&Value> = profile["items"].as_array().into_iter().flatten().collect();
            let cutoff = profile["cutoff"].as_i64().unwrap_or_default();
            ProfileRow {
                id: profile["id"].as_i64().unwrap_or_default(),
                name: text(&profile["name"]),
                upgrades: profile["upgradeAllowed"] == true,
                cutoff: items
                    .iter()
                    .find(|item| item_id(item) == cutoff)
                    .map(|item| item_name(item))
                    .unwrap_or_default(),
                // Highest first, as upstream shows them.
                allowed: items
                    .iter()
                    .rev()
                    .filter(|item| item["allowed"] == true)
                    .map(|item| item_name(item))
                    .collect(),
            }
        })
        .collect();
    let status = if error.is_some() {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    let delay_rows = match crate::ui::delay_profile_pages::delay_rows(ui, &library).await {
        Ok(rows) => rows,
        Err(error) => return page_frame::server_error(&error),
    };
    let release_rows = match crate::ui::release_profile_pages::release_rows(ui, &library).await {
        Ok(rows) => rows,
        Err(error) => return page_frame::server_error(&error),
    };
    let title = match library.kind {
        Kind::Series => "Profiles",
        Kind::Movies => "Movie Profiles",
        Kind::Music => "Music Profiles",
    };
    let page = ProfilesPage {
        delay_rows,
        release_rows,
        frame: PageFrame::new(ui, viewer, title, library.profiles)
            .with_tabs(SettingsTabs::Profiles, Tab::of(library.kind)),
        here: format!("{}{}", ui.url_base, library.profiles),
        shows: library.shows(),
        music: library.music(),
        notice,
        error,
        rows,
    };
    page_frame::render(&page, status)
}

pub async fn profiles(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NoticeQuery>,
) -> Response {
    profiles_page(SHOWS, &ui, &viewer, notice(query.notice.as_deref()), None).await
}

/// `GET /settings/movies/profiles`.
pub async fn movie_profiles(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NoticeQuery>,
) -> Response {
    profiles_page(MOVIES, &ui, &viewer, notice(query.notice.as_deref()), None).await
}

/// `GET /settings/music/profiles`.
pub async fn music_profiles(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NoticeQuery>,
) -> Response {
    profiles_page(MUSIC, &ui, &viewer, notice(query.notice.as_deref()), None).await
}

// ---- Profile form ----

#[derive(Template)]
#[template(path = "settings_profile_form.html")]
struct ProfileFormPage {
    frame: PageFrame,
    back: String,
    action: String,
    id: i64,
    name: String,
    upgrade_allowed: bool,
    cutoffs: Vec<(i64, String, bool)>,
    items: Vec<ItemRow>,
    min_format_score: i64,
    cutoff_format_score: i64,
    min_upgrade_format_score: i64,
    formats: Vec<(i64, String, i64)>,
    errors: Vec<String>,
    /// Shows' profiles carry sizes per quality; Radarr's keep them on the
    /// quality definitions.
    sizes: bool,
    /// Lidarr's profiles have no minimum upgrade score.
    upgrade_score: bool,
}

struct ItemRow {
    /// `q<quality id>` or `g<group id>`: the inputs' prefix.
    key: String,
    name: String,
    /// The group's qualities, for a group.
    members: String,
    allowed: bool,
    position: usize,
    min_size: String,
    preferred_size: String,
    max_size: String,
}

fn item_key(item: &Value) -> String {
    match item["quality"]["id"].as_i64() {
        Some(id) => format!("q{id}"),
        None => format!("g{}", item["id"].as_i64().unwrap_or_default()),
    }
}

fn size(value: &Value) -> String {
    value
        .as_f64()
        .map(|size| size.to_string())
        .unwrap_or_default()
}

async fn profile_form(
    library: Library,
    ui: &UiState,
    viewer: &Viewer,
    profile: &Value,
    errors: Vec<String>,
) -> Response {
    let id = profile["id"].as_i64().unwrap_or_default();
    let items: Vec<&Value> = profile["items"].as_array().into_iter().flatten().collect();
    let cutoff = profile["cutoff"].as_i64().unwrap_or_default();
    let mut rows = Vec::with_capacity(items.len());
    // Highest first: position 1 is the most wanted.
    for (position, item) in items.iter().rev().enumerate() {
        rows.push(ItemRow {
            key: item_key(item),
            name: item_name(item),
            members: item["items"]
                .as_array()
                .into_iter()
                .flatten()
                .map(item_name)
                .collect::<Vec<_>>()
                .join(", "),
            allowed: item["allowed"] == true,
            position: position + 1,
            min_size: size(&item["minSize"]),
            preferred_size: size(&item["preferredSize"]),
            max_size: size(&item["maxSize"]),
        });
    }
    // A new profile allows nothing yet: every quality is offered then,
    // so the list isn't empty until a save (V12); the save still wants
    // the cutoff to be an allowed one.
    let any_allowed = items.iter().any(|item| item["allowed"] == true);
    let cutoffs = items
        .iter()
        .rev()
        .filter(|item| !any_allowed || item["allowed"] == true)
        .map(|item| (item_id(item), item_name(item), item_id(item) == cutoff))
        .collect();
    let formats = profile["formatItems"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|format| {
            (
                format["format"].as_i64().unwrap_or_default(),
                text(&format["name"]),
                format["score"].as_i64().unwrap_or_default(),
            )
        })
        .collect();
    let path = format!(
        "{}/{}",
        library.profiles,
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
    let page = ProfileFormPage {
        frame: PageFrame::new(
            ui,
            viewer,
            if id > 0 {
                "Edit Profile"
            } else {
                "Add Profile"
            },
            &path,
        ),
        back: format!("{}{}", ui.url_base, library.profiles),
        action: format!("{}{}/save", ui.url_base, library.profiles),
        sizes: !library.sizes_on_definitions(),
        upgrade_score: library.kind != Kind::Music,
        id,
        name: text(&profile["name"]),
        upgrade_allowed: profile["upgradeAllowed"] == true,
        cutoffs,
        items: rows,
        min_format_score: profile["minFormatScore"].as_i64().unwrap_or_default(),
        cutoff_format_score: profile["cutoffFormatScore"].as_i64().unwrap_or_default(),
        min_upgrade_format_score: profile["minUpgradeFormatScore"].as_i64().unwrap_or(1),
        formats,
        errors,
    };
    page_frame::render(&page, status)
}

async fn new_profile_in(library: Library, ui: &UiState, viewer: &Viewer) -> Response {
    let schema = format!("{}/qualityprofile/schema", library.api);
    match ui.api().get::<Value>(&schema).await {
        Ok(schema) => profile_form(library, ui, viewer, &schema, Vec::new()).await,
        Err(error) => page_frame::server_error(&error),
    }
}

pub async fn new_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    new_profile_in(SHOWS, &ui, &viewer).await
}

pub async fn new_movie_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    new_profile_in(MOVIES, &ui, &viewer).await
}

/// `GET /settings/music/profiles/new`.
pub async fn new_music_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    new_profile_in(MUSIC, &ui, &viewer).await
}

async fn edit_profile_in(library: Library, ui: &UiState, viewer: &Viewer, id: i32) -> Response {
    match ui
        .api()
        .get::<Value>(&format!("{}/qualityprofile/{id}", library.api))
        .await
    {
        Ok(profile) => profile_form(library, ui, viewer, &profile, Vec::new()).await,
        Err(ApiCallError::NotFound) => other_pages::not_found_page(ui, viewer, library.profiles),
        Err(error) => page_frame::server_error(&error),
    }
}

pub async fn edit_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit_profile_in(SHOWS, &ui, &viewer, id).await
}

pub async fn edit_movie_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit_profile_in(MOVIES, &ui, &viewer, id).await
}

/// `GET /settings/music/profiles/{id}`.
pub async fn edit_music_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit_profile_in(MUSIC, &ui, &viewer, id).await
}

/// Writes the posted values into `profile`: switches, cutoff, scores, each
/// item's allowed flag and sizes, and the items' order from their
/// positions (1 is the most wanted; ties keep the old order).
fn apply_profile(profile: &mut Value, posted: &Posted) {
    if let Some(name) = posted.get("name") {
        profile["name"] = Value::String(name.trim().to_owned());
    }
    profile["upgradeAllowed"] = Value::Bool(posted.get("upgradeAllowed").is_some());
    profile["cutoff"] = Value::from(integer(
        posted.get("cutoff"),
        profile["cutoff"].as_i64().unwrap_or_default(),
    ));
    for key in [
        "minFormatScore",
        "cutoffFormatScore",
        "minUpgradeFormatScore",
    ] {
        profile[key] = Value::from(integer(
            posted.get(key),
            profile[key].as_i64().unwrap_or_default(),
        ));
    }
    if let Some(formats) = profile["formatItems"].as_array_mut() {
        for format in formats {
            let input = format!("format.{}", format["format"].as_i64().unwrap_or_default());
            format["score"] = Value::from(integer(
                posted.get(&input),
                format["score"].as_i64().unwrap_or_default(),
            ));
        }
    }
    let Some(items) = profile["items"].as_array_mut() else {
        return;
    };
    let count = items.len();
    let mut ordered: Vec<(i64, usize, Value)> = Vec::with_capacity(count);
    for (index, mut item) in std::mem::take(items).into_iter().enumerate() {
        let key = item_key(&item);
        item["allowed"] = Value::Bool(posted.get(&format!("{key}.allowed")).is_some());
        for (field, input) in [
            ("minSize", "min"),
            ("preferredSize", "preferred"),
            ("maxSize", "max"),
        ] {
            if item.get(field).is_some() {
                item[field] = decimal(posted.get(&format!("{key}.{input}")));
            }
        }
        // Shown highest first: the old display position is count - index.
        let shown = i64::try_from(count - index).unwrap_or(i64::MAX);
        let position = integer(posted.get(&format!("{key}.position")), shown);
        ordered.push((position, count - index, item));
    }
    // Most wanted first, then back to the API's lowest-first order.
    ordered.sort_by_key(|(position, shown, _)| (*position, *shown));
    *items = ordered.into_iter().rev().map(|(_, _, item)| item).collect();
}

async fn save_profile_in(
    library: Library,
    ui: &UiState,
    viewer: &Viewer,
    client: &ClientInfo,
    body: &Bytes,
) -> Response {
    let posted = Posted::read(body);
    let id = integer(posted.get("id"), 0);
    let base = if id > 0 {
        ui.api()
            .get::<Value>(&format!("{}/qualityprofile/{id}", library.api))
            .await
    } else {
        ui.api()
            .get::<Value>(&format!("{}/qualityprofile/schema", library.api))
            .await
    };
    let mut profile = match base {
        Ok(profile) => profile,
        Err(ApiCallError::NotFound) => {
            return other_pages::not_found_page(ui, viewer, library.profiles);
        }
        Err(error) => return page_frame::server_error(&error),
    };
    apply_profile(&mut profile, &posted);
    let (method, path) = if id > 0 {
        (Method::PUT, format!("{}/qualityprofile/{id}", library.api))
    } else {
        (Method::POST, format!("{}/qualityprofile", library.api))
    };
    match ui
        .api()
        .send(method, &path, Some(&profile), Some(client))
        .await
    {
        Ok(_) => Redirect::to(&format!("{}{}?notice=saved", ui.url_base, library.profiles))
            .into_response(),
        Err(ApiCallError::Validation(errors)) => {
            let messages = errors.into_iter().map(|error| error.message).collect();
            profile_form(library, ui, viewer, &profile, messages).await
        }
        Err(error) => profile_form(library, ui, viewer, &profile, vec![error.summary()]).await,
    }
}

/// `POST /settings/profiles/save`.
pub async fn save_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save_profile_in(SHOWS, &ui, &viewer, &client, &body).await
}

/// `POST /settings/movies/profiles/save`.
pub async fn save_movie_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save_profile_in(MOVIES, &ui, &viewer, &client, &body).await
}

/// `POST /settings/music/profiles/save`.
pub async fn save_music_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save_profile_in(MUSIC, &ui, &viewer, &client, &body).await
}

async fn delete_profile_in(
    library: Library,
    ui: &UiState,
    viewer: &Viewer,
    client: &ClientInfo,
    id: i32,
) -> Response {
    let path = format!("{}/qualityprofile/{id}", library.api);
    match ui
        .api()
        .send(Method::DELETE, &path, None, Some(client))
        .await
    {
        Ok(_) => Redirect::to(&format!(
            "{}{}?notice=deleted",
            ui.url_base, library.profiles
        ))
        .into_response(),
        Err(error) => profiles_page(library, ui, viewer, None, Some(error.summary())).await,
    }
}

/// `POST /settings/profiles/{id}/delete`; a profile in use is refused by
/// the API, and its message is shown.
pub async fn delete_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete_profile_in(SHOWS, &ui, &viewer, &client, id).await
}

/// `POST /settings/movies/profiles/{id}/delete`.
pub async fn delete_movie_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete_profile_in(MOVIES, &ui, &viewer, &client, id).await
}

/// `POST /settings/music/profiles/{id}/delete`.
pub async fn delete_music_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete_profile_in(MUSIC, &ui, &viewer, &client, id).await
}

// ---- Quality titles ----

#[derive(Template)]
#[template(path = "settings_quality.html")]
struct QualityPage {
    frame: PageFrame,
    action: String,
    notice: Option<&'static str>,
    errors: Vec<String>,
    rows: Vec<QualityRow>,
    /// Radarr and Lidarr keep sizes on their definitions: their pages
    /// edit them.
    sizes: bool,
    /// What the sizes are in, and their upper bound if the API has one.
    size_help: &'static str,
    size_max: Option<u32>,
}

struct QualityRow {
    id: i64,
    quality: String,
    title: String,
    min_size: String,
    preferred_size: String,
    max_size: String,
}

async fn quality_page(
    library: Library,
    ui: &UiState,
    viewer: &Viewer,
    notice: Option<&'static str>,
    errors: Vec<String>,
) -> Response {
    let definitions: Vec<Value> = match ui
        .api()
        .get(&format!("{}/qualitydefinition", library.api))
        .await
    {
        Ok(definitions) => definitions,
        Err(error) => return page_frame::server_error(&error),
    };
    let rows = definitions
        .iter()
        .map(|definition| QualityRow {
            id: definition["id"].as_i64().unwrap_or_default(),
            quality: text(&definition["quality"]["name"]),
            title: text(&definition["title"]),
            min_size: size(&definition["minSize"]),
            preferred_size: size(&definition["preferredSize"]),
            max_size: size(&definition["maxSize"]),
        })
        .collect();
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    let page = QualityPage {
        frame: PageFrame::new(
            ui,
            viewer,
            match library.kind {
                Kind::Series => "Quality",
                Kind::Movies => "Movie Quality",
                Kind::Music => "Music Quality",
            },
            library.quality,
        )
        .with_tabs(SettingsTabs::Quality, Tab::of(library.kind)),
        action: format!("{}{}", ui.url_base, library.quality),
        sizes: library.sizes_on_definitions(),
        size_help: if library.kind == Kind::Music {
            "The names shown for each music quality, and their sizes in kilobits a second (empty means no limit), as Lidarr keeps them."
        } else {
            "The names shown for each movie quality, and their sizes in MB per minute (0 to 2000; empty means no limit), as Radarr keeps them."
        },
        size_max: (library.kind == Kind::Movies).then_some(2000),
        notice,
        errors,
        rows,
    };
    page_frame::render(&page, status)
}

/// `GET /settings/quality`: quality titles (in v5, sizes belong to each
/// profile's items).
pub async fn quality(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NoticeQuery>,
) -> Response {
    quality_page(
        SHOWS,
        &ui,
        &viewer,
        notice(query.notice.as_deref()),
        Vec::new(),
    )
    .await
}

/// `GET /settings/movies/quality`: movie quality titles and sizes.
pub async fn movie_quality(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NoticeQuery>,
) -> Response {
    quality_page(
        MOVIES,
        &ui,
        &viewer,
        notice(query.notice.as_deref()),
        Vec::new(),
    )
    .await
}

/// `GET /settings/music/quality`: music quality titles and sizes.
pub async fn music_quality(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NoticeQuery>,
) -> Response {
    quality_page(
        MUSIC,
        &ui,
        &viewer,
        notice(query.notice.as_deref()),
        Vec::new(),
    )
    .await
}

/// Every title (and, for movies, size) at once: `PUT
/// /api/v5/qualitydefinition`, or Radarr's `PUT
/// /api/v3/qualitydefinition/update`.
async fn save_quality_in(
    library: Library,
    ui: &UiState,
    viewer: &Viewer,
    client: &ClientInfo,
    body: &Bytes,
) -> Response {
    let posted = Posted::read(body);
    let list = format!("{}/qualitydefinition", library.api);
    let mut definitions: Vec<Value> = match ui.api().get(&list).await {
        Ok(definitions) => definitions,
        Err(error) => return page_frame::server_error(&error),
    };
    for definition in &mut definitions {
        let id = definition["id"].as_i64().unwrap_or_default();
        if let Some(title) = posted.get(&format!("title.{id}")) {
            definition["title"] = Value::String(title.trim().to_owned());
        }
        if library.sizes_on_definitions() {
            for (field, input) in [
                ("minSize", "min"),
                ("preferredSize", "preferred"),
                ("maxSize", "max"),
            ] {
                definition[field] = decimal(posted.get(&format!("{input}.{id}")));
            }
        }
    }
    let body = Value::Array(definitions);
    let path = if library.sizes_on_definitions() {
        format!("{list}/update")
    } else {
        list
    };
    match ui
        .api()
        .send(Method::PUT, &path, Some(&body), Some(client))
        .await
    {
        Ok(_) => Redirect::to(&format!("{}{}?notice=saved", ui.url_base, library.quality))
            .into_response(),
        Err(ApiCallError::Validation(errors)) => {
            let messages = errors.into_iter().map(|error| error.message).collect();
            quality_page(library, ui, viewer, None, messages).await
        }
        Err(error) => quality_page(library, ui, viewer, None, vec![error.summary()]).await,
    }
}

/// `POST /settings/quality`.
pub async fn save_quality(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save_quality_in(SHOWS, &ui, &viewer, &client, &body).await
}

/// `POST /settings/movies/quality`.
pub async fn save_movie_quality(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save_quality_in(MOVIES, &ui, &viewer, &client, &body).await
}

/// `POST /settings/music/quality`.
pub async fn save_music_quality(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save_quality_in(MUSIC, &ui, &viewer, &client, &body).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn posted(pairs: &[(&str, &str)]) -> Posted {
        Posted(
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
        )
    }

    #[test]
    fn the_form_reorders_and_resizes_items() {
        // API order: lowest first (SDTV, HDTV-720p, then a WEB 1080p group).
        let mut profile = json!({
            "name": "HD", "upgradeAllowed": false, "cutoff": 4,
            "minFormatScore": 0, "cutoffFormatScore": 0, "minUpgradeFormatScore": 1,
            "formatItems": [{"format": 3, "name": "Good group", "score": 0}],
            "items": [
                {"quality": {"id": 1, "name": "SDTV"}, "allowed": true, "minSize": 2.0, "maxSize": 100.0, "preferredSize": 95.0},
                {"quality": {"id": 4, "name": "HDTV-720p"}, "allowed": true, "minSize": 3.0, "maxSize": null, "preferredSize": 95.0},
                {"id": 1002, "name": "WEB 1080p", "items": [{"quality": {"id": 3, "name": "WEBDL-1080p"}}], "allowed": false}
            ]
        });
        apply_profile(
            &mut profile,
            &posted(&[
                ("name", "HD+"),
                ("upgradeAllowed", "on"),
                ("cutoff", "1002"),
                ("format.3", "50"),
                // SDTV moves to the top; it's unticked now.
                ("q1.position", "1"),
                ("q4.allowed", "on"),
                ("q4.position", "2"),
                ("q4.min", "5"),
                ("q4.max", ""),
                ("g1002.allowed", "on"),
                ("g1002.position", "3"),
            ]),
        );
        assert_eq!(profile["name"], "HD+");
        assert_eq!(
            (profile["upgradeAllowed"].clone(), profile["cutoff"].clone()),
            (json!(true), json!(1002))
        );
        assert_eq!(profile["formatItems"][0]["score"], 50);
        let order: Vec<String> = profile["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(item_name)
            .collect();
        assert_eq!(
            order,
            ["WEB 1080p", "HDTV-720p", "SDTV"],
            "lowest first again, SDTV now most wanted"
        );
        assert_eq!(profile["items"][2]["allowed"], false);
        assert_eq!(profile["items"][1]["minSize"], 5.0);
        assert_eq!(
            profile["items"][1]["maxSize"],
            Value::Null,
            "empty is no limit"
        );
        assert!(
            profile["items"][0].get("minSize").is_none(),
            "a group without sizes gets none"
        );
    }
}
