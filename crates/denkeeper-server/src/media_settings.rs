//! The media management options as the server reads them (D54): the
//! stored JSON over upstream's defaults.

use denkeeper_api::MediaManagementSettingsResource;
use denkeeper_db::client_settings;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_profiles::ProperDownloadTypes;

/// The options; a stored value that doesn't read (it can't, as the API
/// checks what it saves) falls back to upstream's defaults, logged.
///
/// # Errors
/// The database's.
pub async fn media_management(
    pool: &PgPool,
) -> Result<MediaManagementSettingsResource, sqlx::Error> {
    let stored = client_settings::media_management_settings(pool).await?;
    Ok(
        denkeeper_api::case_insensitive::from_value(stored).unwrap_or_else(|error| {
            tracing::warn!(%error, "media management settings unreadable; upstream's defaults used");
            MediaManagementSettingsResource::default()
        }),
    )
}

/// `downloadPropersAndRepacks` as the decisions read it.
#[must_use]
pub fn propers(settings: &MediaManagementSettingsResource) -> ProperDownloadTypes {
    match settings.download_propers_and_repacks.as_str() {
        "doNotUpgrade" => ProperDownloadTypes::DoNotUpgrade,
        "doNotPrefer" => ProperDownloadTypes::DoNotPrefer,
        _ => ProperDownloadTypes::PreferAndUpgrade,
    }
}
