//! The movies' settings pages (`/settings/movies`).

use axum::Router;
use axum::routing;

use crate::ui::custom_format_pages;
use crate::ui::delay_profile_pages;
use crate::ui::movie_list_pages;
use crate::ui::movie_naming_page;
use crate::ui::movie_pages;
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

/// The movies' settings page: metadata, naming and root folders.
fn library() -> Router<UiState> {
    Router::new()
        .route("/settings/movies", routing::get(movie_pages::settings))
        .route(
            "/settings/movies/options",
            routing::get(options_pages::movie_media_options)
                .post(options_pages::save_movie_media_options),
        )
        .route(
            "/settings/movies/metadata",
            routing::post(movie_pages::save_metadata),
        )
        .route(
            "/settings/movies/naming",
            routing::get(movie_naming_page::page).post(movie_naming_page::save),
        )
        .route(
            "/settings/movies/rootfolder",
            routing::post(movie_pages::add_root_folder),
        )
        .route(
            "/settings/movies/rootfolder/{id}/delete",
            routing::post(movie_pages::delete_root_folder),
        )
}

/// The movies' quality, delay and release profiles, qualities and custom formats.
fn profiles() -> Router<UiState> {
    Router::new()
        .route(
            "/settings/movies/profiles",
            routing::get(profile_pages::movie_profiles),
        )
        .route(
            "/settings/movies/profiles/new",
            routing::get(profile_pages::new_movie_profile),
        )
        .route(
            "/settings/movies/profiles/save",
            routing::post(profile_pages::save_movie_profile),
        )
        .route(
            "/settings/movies/profiles/{id}",
            routing::get(profile_pages::edit_movie_profile),
        )
        .route(
            "/settings/movies/profiles/{id}/delete",
            routing::post(profile_pages::delete_movie_profile),
        )
        .route(
            "/settings/movies/quality",
            routing::get(profile_pages::movie_quality).post(profile_pages::save_movie_quality),
        )
        .route(
            "/settings/movies/profiles/delay/new",
            routing::get(delay_profile_pages::new_movie_delay_profile),
        )
        .route(
            "/settings/movies/profiles/delay/save",
            routing::post(delay_profile_pages::save_movie_delay_profile),
        )
        .route(
            "/settings/movies/profiles/delay/{id}",
            routing::get(delay_profile_pages::edit_movie_delay_profile),
        )
        .route(
            "/settings/movies/profiles/delay/{id}/delete",
            routing::post(delay_profile_pages::delete_movie_delay_profile),
        )
        .route(
            "/settings/movies/profiles/release/new",
            routing::get(release_profile_pages::new_movie_release_profile),
        )
        .route(
            "/settings/movies/profiles/release/save",
            routing::post(release_profile_pages::save_movie_release_profile),
        )
        .route(
            "/settings/movies/profiles/release/{id}",
            routing::get(release_profile_pages::edit_movie_release_profile),
        )
        .route(
            "/settings/movies/profiles/release/{id}/delete",
            routing::post(release_profile_pages::delete_movie_release_profile),
        )
        .route(
            "/settings/movies/profiles/delay/{id}/{direction}",
            routing::post(delay_profile_pages::move_movie_delay_profile),
        )
        .route(
            "/settings/movies/customformats",
            routing::get(custom_format_pages::movie_list),
        )
        .route(
            "/settings/movies/customformats/new",
            routing::get(custom_format_pages::new_movie_format),
        )
        .route(
            "/settings/movies/customformats/save",
            routing::post(custom_format_pages::save_movie),
        )
        .route(
            "/settings/movies/customformats/{id}",
            routing::get(custom_format_pages::edit_movie_format),
        )
        .route(
            "/settings/movies/customformats/{id}/delete",
            routing::post(custom_format_pages::delete_movie),
        )
}

/// The movies' import lists, their sync and their exclusions.
fn import_lists() -> Router<UiState> {
    Router::new()
        .route(
            "/settings/movies/importlists",
            routing::get(provider_pages::movie_import_lists),
        )
        .route(
            "/settings/movies/importlists/new",
            routing::get(provider_pages::new_movie_import_list),
        )
        .route(
            "/settings/movies/importlists/save",
            routing::post(provider_pages::save_movie_import_list),
        )
        .route(
            "/settings/movies/importlists/{id}",
            routing::get(provider_pages::edit_movie_import_list),
        )
        .route(
            "/settings/movies/importlists/{id}/delete",
            routing::post(provider_pages::delete_movie_import_list),
        )
        .route(
            "/settings/movies/importlists/sync/save",
            routing::post(movie_list_pages::save_sync),
        )
        .route(
            "/settings/movies/importlists/sync/run",
            routing::post(movie_list_pages::run_sync),
        )
        .route(
            "/settings/movies/importlists/exclusion/save",
            routing::post(movie_list_pages::add_exclusion),
        )
        .route(
            "/settings/movies/importlists/exclusion/{id}/delete",
            routing::post(movie_list_pages::delete_exclusion),
        )
}
