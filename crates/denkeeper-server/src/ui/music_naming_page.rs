//! Settings > Media Management > Music > Naming (Lidarr's `Settings/MediaManagement/Naming`;
//! D177): renaming, colon replacement and the track and artist folder
//! formats with Lidarr's examples, through `/api/v1/config/naming`.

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
use crate::ui::form::{field, posted};
use crate::ui::page_frame::{self, PageFrame, SettingsTabs, Tab};
use crate::ui::series_edit_page::{Choice, choices};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

const PATH: &str = "/settings/music/naming";

/// Lidarr's `ColonReplacementFormat` numbers with its labels.
const COLON_REPLACEMENTS: &[(&str, &str)] = &[
    ("0", "Delete"),
    ("1", "Replace with Dash"),
    ("2", "Replace with Space Dash"),
    ("3", "Replace with Space Dash Space"),
    ("4", "Smart Replace"),
];

/// One format field with its example.
struct FormatField {
    name: &'static str,
    label: &'static str,
    value: String,
    /// `None` when the format names nothing valid.
    example: Option<String>,
}

#[derive(Template)]
#[template(path = "settings_music_naming.html")]
struct NamingPage {
    frame: PageFrame,
    action: String,
    notice: Option<&'static str>,
    errors: Vec<String>,
    rename_tracks: bool,
    replace_illegal_characters: bool,
    colon_replacements: Vec<Choice>,
    formats: Vec<FormatField>,
}

#[derive(Debug, Deserialize)]
pub struct NamingQuery {
    notice: Option<String>,
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// The settings as the examples route's query.
fn examples_query(settings: &Value) -> String {
    let mut query = form_urlencoded::Serializer::new(String::new());
    query.append_pair("id", "1");
    for key in [
        "renameTracks",
        "replaceIllegalCharacters",
        "colonReplacementFormat",
        "standardTrackFormat",
        "multiDiscTrackFormat",
        "artistFolderFormat",
    ] {
        let value = match &settings[key] {
            Value::String(text) => text.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        };
        query.append_pair(key, &value);
    }
    query.finish()
}

/// The page for `settings` (a `NamingConfigResource`), with Lidarr's
/// examples for them.
async fn render(
    ui: &UiState,
    viewer: &Viewer,
    settings: &Value,
    notice: Option<&'static str>,
    errors: Vec<String>,
) -> Response {
    let examples: Value = ui
        .api()
        .get(&format!(
            "/api/v1/config/naming/examples?{}",
            examples_query(settings)
        ))
        .await
        .unwrap_or(Value::Null);
    let format = |name, label, example: &str| FormatField {
        name,
        label,
        value: text(&settings[name]),
        example: examples[example]
            .as_str()
            .filter(|example| !example.trim().is_empty())
            .map(str::to_owned),
    };
    let page = NamingPage {
        frame: PageFrame::new(ui, viewer, "Music Naming", "/settings/music")
            .with_tabs(SettingsTabs::MediaManagement, Tab::Music),
        action: format!("{}{PATH}", ui.url_base),
        notice,
        errors,
        rename_tracks: settings["renameTracks"] == true,
        replace_illegal_characters: settings["replaceIllegalCharacters"] == true,
        colon_replacements: choices(
            COLON_REPLACEMENTS,
            &match &settings["colonReplacementFormat"] {
                Value::String(text) => text.clone(),
                Value::Number(number) => number.to_string(),
                _ => "4".to_owned(),
            },
        ),
        formats: vec![
            format(
                "standardTrackFormat",
                "Standard Track Format",
                "singleTrackExample",
            ),
            format(
                "multiDiscTrackFormat",
                "Multi Disc Track Format",
                "multiDiscTrackExample",
            ),
            format(
                "artistFolderFormat",
                "Artist Folder Format",
                "artistFolderExample",
            ),
        ],
    };
    page_frame::render(&page, StatusCode::OK)
}

/// `GET /settings/music/naming`.
pub async fn page(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NamingQuery>,
) -> Response {
    let settings: Value = match ui.api().get("/api/v1/config/naming").await {
        Ok(settings) => settings,
        Err(error) => return page_frame::server_error(&error),
    };
    let notice = (query.notice.as_deref() == Some("saved")).then_some("Naming saved.");
    render(&ui, &viewer, &settings, notice, Vec::new()).await
}

/// `POST /settings/music/naming`: saved, or shown again with the API's
/// validation messages.
pub async fn save(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    let posted = posted(&body);
    let text = |name: &str| field(&posted, name).unwrap_or_default().to_owned();
    let colon = text("colonReplacementFormat");
    let settings = json!({
        "id": 1,
        "renameTracks": field(&posted, "renameTracks").is_some(),
        "replaceIllegalCharacters": field(&posted, "replaceIllegalCharacters").is_some(),
        "colonReplacementFormat": colon.parse::<i64>().map_or_else(|_| json!(colon), |number| json!(number)),
        "standardTrackFormat": text("standardTrackFormat"),
        "multiDiscTrackFormat": text("multiDiscTrackFormat"),
        "artistFolderFormat": text("artistFolderFormat"),
    });
    let errors = match ui
        .api()
        .send(
            Method::PUT,
            "/api/v1/config/naming/1",
            Some(&settings),
            Some(&client),
        )
        .await
    {
        Ok(_) => {
            return Redirect::to(&format!("{}{PATH}?notice=saved", ui.url_base)).into_response();
        }
        Err(ApiCallError::Validation(errors)) => errors
            .into_iter()
            .map(|error| format!("{}: {}", error.property, error.message))
            .collect(),
        Err(error) => vec![error.summary()],
    };
    render(&ui, &viewer, &settings, None, errors).await
}
