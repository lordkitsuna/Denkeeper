//! The Episode Naming section of `/settings/mediamanagement` (D42), through
//! `/api/v5/settings/naming`. Upstream:
//! `frontend/src/Settings/MediaManagement/Naming`.

use axum::Extension;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::Method;
use axum::response::{IntoResponse, Redirect, Response};
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::delay_profile_pages::{field, number, posted};
use crate::ui::series_edit_page::{Choice, choices};
use crate::ui::settings_pages;
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

const COLON_REPLACEMENTS: &[(&str, &str)] = &[
    ("0", "Delete"),
    ("1", "Replace with Dash"),
    ("2", "Replace with Space Dash"),
    ("3", "Replace with Space Dash Space"),
    ("4", "Smart Replace"),
    ("5", "Custom"),
];
const MULTI_EPISODE_STYLES: &[(&str, &str)] = &[
    ("0", "Extend"),
    ("1", "Duplicate"),
    ("2", "Repeat"),
    ("3", "Scene"),
    ("4", "Range"),
    ("5", "Prefixed Range"),
];

/// One format field with its example.
pub struct FormatField {
    pub name: &'static str,
    pub label: &'static str,
    pub value: String,
    /// What it names; empty when it names nothing that parses back.
    pub examples: Vec<String>,
}

/// The section's values, as saved or as posted.
pub struct NamingForm {
    pub action: String,
    pub rename_episodes: bool,
    pub replace_illegal_characters: bool,
    pub colon_replacements: Vec<Choice>,
    pub custom_colon_replacement: String,
    pub multi_episode_styles: Vec<Choice>,
    pub formats: Vec<FormatField>,
    pub errors: Vec<String>,
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn example(examples: &Value, key: &str) -> Option<String> {
    examples[key].as_str().map(str::to_owned)
}

/// The settings as the examples route's query.
fn examples_query(settings: &Value) -> String {
    let mut query = form_urlencoded::Serializer::new(String::new());
    query.append_pair("id", "1");
    for key in [
        "renameEpisodes",
        "replaceIllegalCharacters",
        "colonReplacementFormat",
        "customColonReplacementFormat",
        "multiEpisodeStyle",
        "standardEpisodeFormat",
        "dailyEpisodeFormat",
        "animeEpisodeFormat",
        "seriesFolderFormat",
        "seasonFolderFormat",
        "specialsFolderFormat",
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

/// The form for `settings` (a `NamingSettingsResource`) with the API's
/// examples for it.
async fn form(ui: &UiState, settings: &Value, errors: Vec<String>) -> NamingForm {
    let query = examples_query(settings);
    let examples: Value = ui
        .api()
        .get(&format!("/api/v5/settings/naming/examples?{query}"))
        .await
        .unwrap_or(Value::Null);
    let field = |name, label, keys: &[&str]| FormatField {
        name,
        label,
        value: text(&settings[name]),
        examples: keys
            .iter()
            .filter_map(|key| example(&examples, key))
            .collect(),
    };
    NamingForm {
        action: format!("{}/settings/mediamanagement/naming", ui.url_base),
        rename_episodes: settings["renameEpisodes"] == true,
        replace_illegal_characters: settings["replaceIllegalCharacters"] == true,
        colon_replacements: choices(
            COLON_REPLACEMENTS,
            &settings["colonReplacementFormat"].to_string(),
        ),
        custom_colon_replacement: text(&settings["customColonReplacementFormat"]),
        multi_episode_styles: choices(
            MULTI_EPISODE_STYLES,
            &settings["multiEpisodeStyle"].to_string(),
        ),
        formats: vec![
            field(
                "standardEpisodeFormat",
                "Standard Episode Format",
                &["singleEpisodeExample", "multiEpisodeExample"],
            ),
            field(
                "dailyEpisodeFormat",
                "Daily Episode Format",
                &["dailyEpisodeExample"],
            ),
            field(
                "animeEpisodeFormat",
                "Anime Episode Format",
                &["animeEpisodeExample", "animeMultiEpisodeExample"],
            ),
            field(
                "seriesFolderFormat",
                "Series Folder Format",
                &["seriesFolderExample"],
            ),
            field(
                "seasonFolderFormat",
                "Season Folder Format",
                &["seasonFolderExample"],
            ),
            field(
                "specialsFolderFormat",
                "Specials Folder Format",
                &["specialsFolderExample"],
            ),
        ],
        errors,
    }
}

/// The saved settings' form.
///
/// # Errors
/// The API's answer.
pub async fn saved_form(ui: &UiState) -> Result<NamingForm, ApiCallError> {
    let settings: Value = ui.api().get("/api/v5/settings/naming").await?;
    Ok(form(ui, &settings, Vec::new()).await)
}

/// `POST /settings/mediamanagement/naming`.
pub async fn save_naming(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    let posted = posted(&body);
    let text = |name: &str| field(&posted, name).unwrap_or_default().to_owned();
    let settings = json!({
        "id": 1,
        "renameEpisodes": field(&posted, "renameEpisodes").is_some(),
        "replaceIllegalCharacters": field(&posted, "replaceIllegalCharacters").is_some(),
        "colonReplacementFormat": number(&posted, "colonReplacementFormat"),
        "customColonReplacementFormat": text("customColonReplacementFormat"),
        "multiEpisodeStyle": number(&posted, "multiEpisodeStyle"),
        "standardEpisodeFormat": text("standardEpisodeFormat"),
        "dailyEpisodeFormat": text("dailyEpisodeFormat"),
        "animeEpisodeFormat": text("animeEpisodeFormat"),
        "seriesFolderFormat": text("seriesFolderFormat"),
        "seasonFolderFormat": text("seasonFolderFormat"),
        "specialsFolderFormat": text("specialsFolderFormat"),
    });
    let errors = match ui
        .api()
        .send(
            Method::PUT,
            "/api/v5/settings/naming/1",
            Some(&settings),
            Some(&client),
        )
        .await
    {
        Ok(_) => {
            return Redirect::to(&format!(
                "{}/settings/mediamanagement?notice=naming",
                ui.url_base
            ))
            .into_response();
        }
        Err(ApiCallError::Validation(errors)) => errors
            .into_iter()
            .map(|error| format!("{}: {}", error.property, error.message))
            .collect(),
        Err(error) => vec![error.summary()],
    };
    let naming = form(&ui, &settings, errors).await;
    settings_pages::media_management_with_naming(&ui, &viewer, naming).await
}
