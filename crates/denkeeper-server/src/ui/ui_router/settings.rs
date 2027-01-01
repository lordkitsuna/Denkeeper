//! The Settings section's shared and series pages (`/settings`).

use axum::Router;
use axum::extract::RawQuery;
use axum::response::Redirect;
use axum::routing;

use crate::ui::auto_tag_pages;
use crate::ui::custom_format_pages;
use crate::ui::delay_profile_pages;
use crate::ui::dry_run_page;
use crate::ui::exclusion_pages;
use crate::ui::import_page;
use crate::ui::list_sync_pages;
use crate::ui::metadata_pages;
use crate::ui::naming_form;
use crate::ui::options_pages;
use crate::ui::profile_pages;
use crate::ui::provider_pages;
use crate::ui::release_profile_pages;
use crate::ui::remote_path_pages;
use crate::ui::settings_pages;
use crate::ui::tag_settings_page;
use crate::ui::ui_state::UiState;

/// This area's routes, with no layer or fallback: `app::router` adds them
/// once every area is merged.
pub(super) fn routes() -> Router<UiState> {
    Router::new()
        .merge(general())
        .merge(media_management())
        .merge(providers())
        .merge(import_lists())
        .merge(tags())
        .merge(profiles())
        .merge(imports())
}

/// The settings index, General (security, account, limited key, dry run) and UI.
fn general() -> Router<UiState> {
    Router::new()
        .route("/settings", routing::get(settings_pages::index))
        .route(
            "/settings/ui",
            routing::get(options_pages::ui_settings).post(options_pages::save_ui_settings),
        )
        .route("/settings/general", routing::get(settings_pages::general))
        .route(
            "/settings/general/security",
            routing::post(settings_pages::save_security),
        )
        .route(
            "/settings/general/account",
            routing::post(settings_pages::save_account),
        )
        .route(
            "/settings/general/limitedkey",
            routing::post(settings_pages::save_limited_key),
        )
        .route(
            "/settings/general/dryrun",
            routing::post(dry_run_page::save),
        )
}

/// Media Management: naming, root folders and options.
fn media_management() -> Router<UiState> {
    Router::new()
        // The settings every library shares are the page's All tab
        // (D269); the old address still saves, and opens it.
        .route(
            "/settings/mediamanagement/options",
            routing::get(|RawQuery(query): RawQuery| async move {
                Redirect::permanent(&match query {
                    Some(query) => format!("../mediamanagement?{query}"),
                    None => "../mediamanagement".to_owned(),
                })
            })
            .post(options_pages::save_media_management_options),
        )
        .route(
            "/settings/mediamanagement/reflinks",
            routing::post(options_pages::convert_hardlinks),
        )
        .route(
            "/settings/mediamanagement",
            routing::get(options_pages::media_management_options)
                .post(options_pages::save_media_management_options),
        )
        .route(
            "/settings/mediamanagement/series",
            routing::get(settings_pages::media_management),
        )
        .route(
            "/settings/mediamanagement/series/options",
            routing::get(options_pages::series_media_options)
                .post(options_pages::save_series_media_options),
        )
        .route(
            "/settings/mediamanagement/naming",
            routing::post(naming_form::save_naming),
        )
        .route(
            "/settings/mediamanagement/rootfolder",
            routing::post(settings_pages::add_root_folder),
        )
        .route(
            "/settings/mediamanagement/rootfolder/{id}/delete",
            routing::post(settings_pages::delete_root_folder),
        )
}

/// Indexers, download clients with remote path mappings, connections and metadata.
fn providers() -> Router<UiState> {
    Router::new()
        .route(
            "/settings/indexers/options",
            routing::get(options_pages::indexer_options).post(options_pages::save_indexer_options),
        )
        .route(
            "/settings/downloadclients/options",
            routing::get(options_pages::download_client_options)
                .post(options_pages::save_download_client_options),
        )
        .route("/settings/indexers", routing::get(provider_pages::indexers))
        .route(
            "/settings/indexers/new",
            routing::get(provider_pages::new_indexer),
        )
        .route(
            "/settings/indexers/save",
            routing::post(provider_pages::save_indexer),
        )
        .route(
            "/settings/indexers/{id}",
            routing::get(provider_pages::edit_indexer),
        )
        .route(
            "/settings/indexers/{id}/delete",
            routing::post(provider_pages::delete_indexer),
        )
        .route(
            "/settings/downloadclients",
            routing::get(provider_pages::download_clients),
        )
        .route(
            "/settings/downloadclients/new",
            routing::get(provider_pages::new_download_client),
        )
        .route(
            "/settings/downloadclients/save",
            routing::post(provider_pages::save_download_client),
        )
        .route(
            "/settings/downloadclients/{id}",
            routing::get(provider_pages::edit_download_client),
        )
        .route(
            "/settings/downloadclients/remotepath/new",
            routing::get(remote_path_pages::new_mapping),
        )
        .route(
            "/settings/downloadclients/remotepath/save",
            routing::post(remote_path_pages::save_mapping),
        )
        .route(
            "/settings/downloadclients/remotepath/{id}",
            routing::get(remote_path_pages::edit_mapping),
        )
        .route(
            "/settings/downloadclients/remotepath/{id}/delete",
            routing::post(remote_path_pages::delete_mapping),
        )
        .route(
            "/settings/downloadclients/{id}/delete",
            routing::post(provider_pages::delete_download_client),
        )
        .route(
            "/settings/connect",
            routing::get(provider_pages::connections),
        )
        .route(
            "/settings/connect/new",
            routing::get(provider_pages::new_connection),
        )
        .route(
            "/settings/connect/save",
            routing::post(provider_pages::save_connection),
        )
        .route(
            "/settings/connect/{id}",
            routing::get(provider_pages::edit_connection),
        )
        .route(
            "/settings/connect/{id}/delete",
            routing::post(provider_pages::delete_connection),
        )
        .route("/settings/metadata", routing::get(metadata_pages::metadata))
        .route(
            "/settings/metadata/save",
            routing::post(metadata_pages::save_metadata),
        )
        .route(
            "/settings/metadata/{id}",
            routing::get(metadata_pages::edit_metadata),
        )
}

/// The series' import lists, their sync and their exclusions.
fn import_lists() -> Router<UiState> {
    Router::new()
        .route(
            "/settings/importlists/sync/save",
            routing::post(list_sync_pages::save_list_sync),
        )
        .route(
            "/settings/importlists/sync/run",
            routing::post(list_sync_pages::run_list_sync),
        )
        .route(
            "/settings/importlists/exclusion/new",
            routing::get(exclusion_pages::new_exclusion),
        )
        .route(
            "/settings/importlists/exclusion/save",
            routing::post(exclusion_pages::save_exclusion),
        )
        .route(
            "/settings/importlists/exclusion/{id}",
            routing::get(exclusion_pages::edit_exclusion),
        )
        .route(
            "/settings/importlists/exclusion/{id}/delete",
            routing::post(exclusion_pages::delete_exclusion),
        )
        .route(
            "/settings/importlists",
            routing::get(provider_pages::import_lists),
        )
        .route(
            "/settings/importlists/new",
            routing::get(provider_pages::new_import_list),
        )
        .route(
            "/settings/importlists/save",
            routing::post(provider_pages::save_import_list),
        )
        .route(
            "/settings/importlists/{id}",
            routing::get(provider_pages::edit_import_list),
        )
        .route(
            "/settings/importlists/{id}/delete",
            routing::post(provider_pages::delete_import_list),
        )
}

/// Tags and the three programs' auto tagging rules.
fn tags() -> Router<UiState> {
    Router::new()
        .route("/settings/tags", routing::get(tag_settings_page::page))
        .route(
            "/settings/tags/{id}/delete",
            routing::post(tag_settings_page::delete),
        )
        .route(
            "/settings/tags/autotagging/new",
            routing::get(auto_tag_pages::new_rule),
        )
        .route(
            "/settings/tags/autotagging/save",
            routing::post(auto_tag_pages::save),
        )
        .route(
            "/settings/tags/autotagging/{id}",
            routing::get(auto_tag_pages::edit_rule),
        )
        .route(
            "/settings/tags/autotagging/{id}/delete",
            routing::post(auto_tag_pages::delete),
        )
        .route(
            "/settings/tags/musicautotagging/new",
            routing::get(auto_tag_pages::new_music_rule),
        )
        .route(
            "/settings/tags/musicautotagging/save",
            routing::post(auto_tag_pages::save_music_rule),
        )
        .route(
            "/settings/tags/musicautotagging/{id}",
            routing::get(auto_tag_pages::edit_music_rule),
        )
        .route(
            "/settings/tags/musicautotagging/{id}/delete",
            routing::post(auto_tag_pages::delete_music_rule),
        )
        .route(
            "/settings/tags/movieautotagging/new",
            routing::get(auto_tag_pages::new_movie_rule),
        )
        .route(
            "/settings/tags/movieautotagging/save",
            routing::post(auto_tag_pages::save_movie_rule),
        )
        .route(
            "/settings/tags/movieautotagging/{id}",
            routing::get(auto_tag_pages::edit_movie_rule),
        )
        .route(
            "/settings/tags/movieautotagging/{id}/delete",
            routing::post(auto_tag_pages::delete_movie_rule),
        )
}

/// Quality, delay and release profiles, qualities and custom formats.
fn profiles() -> Router<UiState> {
    Router::new()
        .route("/settings/profiles", routing::get(profile_pages::profiles))
        .route(
            "/settings/profiles/delay/new",
            routing::get(delay_profile_pages::new_delay_profile),
        )
        .route(
            "/settings/profiles/delay/save",
            routing::post(delay_profile_pages::save_delay_profile),
        )
        .route(
            "/settings/profiles/delay/{id}",
            routing::get(delay_profile_pages::edit_delay_profile),
        )
        .route(
            "/settings/profiles/delay/{id}/delete",
            routing::post(delay_profile_pages::delete_delay_profile),
        )
        .route(
            "/settings/profiles/release/new",
            routing::get(release_profile_pages::new_release_profile),
        )
        .route(
            "/settings/profiles/release/save",
            routing::post(release_profile_pages::save_release_profile),
        )
        .route(
            "/settings/profiles/release/{id}",
            routing::get(release_profile_pages::edit_release_profile),
        )
        .route(
            "/settings/profiles/release/{id}/delete",
            routing::post(release_profile_pages::delete_release_profile),
        )
        .route(
            "/settings/profiles/delay/{id}/{direction}",
            routing::post(delay_profile_pages::move_delay_profile),
        )
        .route(
            "/settings/profiles/new",
            routing::get(profile_pages::new_profile),
        )
        .route(
            "/settings/profiles/save",
            routing::post(profile_pages::save_profile),
        )
        .route(
            "/settings/profiles/{id}",
            routing::get(profile_pages::edit_profile),
        )
        .route(
            "/settings/profiles/{id}/delete",
            routing::post(profile_pages::delete_profile),
        )
        .route(
            "/settings/quality",
            routing::get(profile_pages::quality).post(profile_pages::save_quality),
        )
        .route(
            "/settings/customformats",
            routing::get(custom_format_pages::list),
        )
        .route(
            "/settings/customformats/new",
            routing::get(custom_format_pages::new_format),
        )
        .route(
            "/settings/customformats/save",
            routing::post(custom_format_pages::save),
        )
        .route(
            "/settings/customformats/{id}",
            routing::get(custom_format_pages::edit_format),
        )
        .route(
            "/settings/customformats/{id}/delete",
            routing::post(custom_format_pages::delete),
        )
}

/// Importing from Sonarr, Radarr and Lidarr.
fn imports() -> Router<UiState> {
    Router::new()
        .route(
            "/settings/import",
            routing::get(import_page::page).post(import_page::start),
        )
        // The Radarr and Lidarr imports' old pages (D194).
        .route(
            "/settings/movies/import",
            routing::get(import_page::radarr_page),
        )
        .route(
            "/settings/music/import",
            routing::get(import_page::lidarr_page),
        )
}
