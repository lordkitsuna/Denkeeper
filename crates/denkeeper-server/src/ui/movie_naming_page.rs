//! Settings > Media Management > Movies > Naming (Radarr's `Settings/MediaManagement/Naming`
//! for movies; D152): renaming, colon replacement and the movie file and
//! folder formats with Radarr's examples, through `/api/v3/config/naming`
//! (D141).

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

const PATH: &str = "/settings/movies/naming";

/// Radarr's `ColonReplacementFormat` names with its labels.
const COLON_REPLACEMENTS: &[(&str, &str)] = &[
    ("delete", "Delete"),
    ("dash", "Replace with Dash"),
    ("spaceDash", "Replace with Space Dash"),
    ("spaceDashSpace", "Replace with Space Dash Space"),
    ("smart", "Smart Replace"),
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
#[template(path = "settings_movie_naming.html")]
struct NamingPage {
    frame: PageFrame,
    action: String,
    notice: Option<&'static str>,
    errors: Vec<String>,
    rename_movies: bool,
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
        "renameMovies",
        "replaceIllegalCharacters",
        "colonReplacementFormat",
        "standardMovieFormat",
        "movieFolderFormat",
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

/// The page for `settings` (a `NamingConfigResource`), with Radarr's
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
            "/api/v3/config/naming/examples?{}",
            examples_query(settings)
        ))
        .await
        .unwrap_or(Value::Null);
    let format = |name, label, example: &str| FormatField {
        name,
        label,
        value: text(&settings[name]),
        example: examples[example].as_str().map(str::to_owned),
    };
    let page = NamingPage {
        frame: PageFrame::new(ui, viewer, "Movie Naming", "/settings/movies")
            .with_tabs(SettingsTabs::MediaManagement, Tab::Movies),
        action: format!("{}{PATH}", ui.url_base),
        notice,
        errors,
        rename_movies: settings["renameMovies"] == true,
        replace_illegal_characters: settings["replaceIllegalCharacters"] == true,
        colon_replacements: choices(
            COLON_REPLACEMENTS,
            settings["colonReplacementFormat"]
                .as_str()
                .unwrap_or("smart"),
        ),
        formats: vec![
            format(
                "standardMovieFormat",
                "Standard Movie Format",
                "movieExample",
            ),
            format(
                "movieFolderFormat",
                "Movie Folder Format",
                "movieFolderExample",
            ),
        ],
    };
    page_frame::render(&page, StatusCode::OK)
}

/// `GET /settings/movies/naming`.
pub async fn page(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NamingQuery>,
) -> Response {
    let settings: Value = match ui.api().get("/api/v3/config/naming").await {
        Ok(settings) => settings,
        Err(error) => return page_frame::server_error(&error),
    };
    let notice = (query.notice.as_deref() == Some("saved")).then_some("Naming saved.");
    render(&ui, &viewer, &settings, notice, Vec::new()).await
}

/// `POST /settings/movies/naming`: saved, or shown again with the API's
/// validation messages.
pub async fn save(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    let posted = posted(&body);
    let text = |name: &str| field(&posted, name).unwrap_or_default().to_owned();
    let settings = json!({
        "id": 1,
        "renameMovies": field(&posted, "renameMovies").is_some(),
        "replaceIllegalCharacters": field(&posted, "replaceIllegalCharacters").is_some(),
        "colonReplacementFormat": text("colonReplacementFormat"),
        "standardMovieFormat": text("standardMovieFormat"),
        "movieFolderFormat": text("movieFolderFormat"),
    });
    let errors = match ui
        .api()
        .send(
            Method::PUT,
            "/api/v3/config/naming/1",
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
