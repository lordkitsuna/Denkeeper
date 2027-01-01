//! The music settings pages (`/settings/music`).

use axum::Router;
use axum::routing;

use crate::ui::custom_format_pages;
use crate::ui::delay_profile_pages;
use crate::ui::music_list_pages;
use crate::ui::music_naming_page;
use crate::ui::music_pages;
use crate::ui::music_profile_pages;
use crate::ui::options_pages;
use crate::ui::profile_pages;
use crate::ui::provider_pages;
use crate::ui::release_profile_pages;
use crate::ui::ui_state::UiState;

/// This area's routes, with no layer or fallback: `app::router` adds them
/// once every area is merged.
pub(super) fn routes() -> Router<UiState> {
    Router::new()
        .merge(library())
        .merge(profiles())
        .merge(import_lists())
}

/// The music settings page: naming, root folders and tags.
fn library() -> Router<UiState> {
    Router::new()
        .route("/settings/music", routing::get(music_pages::settings))
        .route(
            "/settings/music/options",
            routing::get(options_pages::music_media_options)
                .post(options_pages::save_music_media_options),
        )
        .route(
            "/settings/music/naming",
            routing::get(music_naming_page::page).post(music_naming_page::save),
        )
        .route(
            "/settings/music/rootfolder",
            routing::post(music_pages::add_root_folder),
        )
        .route(
            "/settings/music/tags",
            routing::post(music_pages::save_tags),
        )
        .route(
            "/settings/music/rootfolder/{id}/delete",
            routing::post(music_pages::delete_root_folder),
        )
}

/// Music quality, metadata, delay and release profiles, qualities and custom formats.
fn profiles() -> Router<UiState> {
    Router::new()
        .route(
            "/settings/music/profiles",
            routing::get(profile_pages::music_profiles),
        )
        .route(
            "/settings/music/profiles/new",
            routing::get(profile_pages::new_music_profile),
        )
        .route(
            "/settings/music/profiles/save",
            routing::post(profile_pages::save_music_profile),
        )
        .route(
            "/settings/music/profiles/{id}",
            routing::get(profile_pages::edit_music_profile),
        )
        .route(
            "/settings/music/profiles/{id}/delete",
            routing::post(profile_pages::delete_music_profile),
        )
        .route(
            "/settings/music/quality",
            routing::get(profile_pages::music_quality).post(profile_pages::save_music_quality),
        )
        .route(
            "/settings/music/profiles/metadata",
            routing::get(music_profile_pages::metadata_profiles),
        )
        .route(
            "/settings/music/profiles/metadata/new",
            routing::get(music_profile_pages::new_metadata_profile),
        )
        .route(
            "/settings/music/profiles/metadata/save",
            routing::post(music_profile_pages::save_metadata_profile),
        )
        .route(
            "/settings/music/profiles/metadata/{id}",
            routing::get(music_profile_pages::edit_metadata_profile),
        )
        .route(
            "/settings/music/profiles/metadata/{id}/delete",
            routing::post(music_profile_pages::delete_metadata_profile),
        )
        .route(
            "/settings/music/customformats",
            routing::get(custom_format_pages::music_list),
        )
        .route(
            "/settings/music/customformats/new",
            routing::get(custom_format_pages::new_music_format),
        )
        .route(
            "/settings/music/customformats/save",
            routing::post(custom_format_pages::save_music),
        )
        .route(
            "/settings/music/customformats/{id}",
            routing::get(custom_format_pages::edit_music_format),
        )
        .route(
            "/settings/music/customformats/{id}/delete",
            routing::post(custom_format_pages::delete_music),
        )
        .route(
            "/settings/music/profiles/delay/new",
            routing::get(delay_profile_pages::new_music_delay_profile),
        )
        .route(
            "/settings/music/profiles/delay/save",
            routing::post(delay_profile_pages::save_music_delay_profile),
        )
        .route(
            "/settings/music/profiles/delay/{id}",
            routing::get(delay_profile_pages::edit_music_delay_profile),
        )
        .route(
            "/settings/music/profiles/delay/{id}/delete",
            routing::post(delay_profile_pages::delete_music_delay_profile),
        )
        .route(
            "/settings/music/profiles/delay/{id}/{direction}",
            routing::post(delay_profile_pages::move_music_delay_profile),
        )
        .route(
            "/settings/music/profiles/release/new",
            routing::get(release_profile_pages::new_music_release_profile),
        )
        .route(
            "/settings/music/profiles/release/save",
            routing::post(release_profile_pages::save_music_release_profile),
        )
        .route(
            "/settings/music/profiles/release/{id}",
            routing::get(release_profile_pages::edit_music_release_profile),
        )
        .route(
            "/settings/music/profiles/release/{id}/delete",
            routing::post(release_profile_pages::delete_music_release_profile),
        )
}

/// Music import lists and their exclusions.
fn import_lists() -> Router<UiState> {
    Router::new()
        .route(
            "/settings/music/importlists",
            routing::get(provider_pages::music_import_lists),
        )
        .route(
            "/settings/music/importlists/new",
            routing::get(provider_pages::new_music_import_list),
        )
        .route(
            "/settings/music/importlists/save",
            routing::post(provider_pages::save_music_import_list),
        )
        .route(
            "/settings/music/importlists/{id}",
            routing::get(provider_pages::edit_music_import_list),
        )
        .route(
            "/settings/music/importlists/{id}/delete",
            routing::post(provider_pages::delete_music_import_list),
        )
        .route(
            "/settings/music/importlists/exclusion/save",
            routing::post(music_list_pages::add_exclusion),
        )
        .route(
            "/settings/music/importlists/exclusion/{id}/delete",
            routing::post(music_list_pages::delete_exclusion),
        )
}
