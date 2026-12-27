//! Radarr's API v3 (`/api/v3`), one function per area (D98, D101).

use axum::Router;
use axum::routing;

use crate::api::api_state::ApiState;
use crate::api::connection_provider::MovieConnections;
use crate::api::download_client_provider::MovieDownloadClients;
use crate::api::indexer_provider::MovieIndexers;
use crate::api::metadata_provider::MovieMetadataConsumers;
use crate::api::movie_import_list_provider::MovieImportLists;
use crate::api::router::provider_router::provider_router;
use crate::api::{
    auto_tagging_routes, backup_routes, client_settings_routes, command_routes,
    custom_filter_routes, custom_format_routes, delay_profile_routes, filesystem_routes,
    health_routes, language_routes, log_routes, media_cover_routes, movie_blocklist_routes,
    movie_calendar_routes, movie_collection_routes, movie_credit_routes, movie_discover_routes,
    movie_editor_routes, movie_exclusion_routes, movie_extra_file_routes, movie_file_routes,
    movie_history_routes, movie_list_config_routes, movie_manual_import_routes,
    movie_naming_routes, movie_parse_routes, movie_queue_routes, movie_release_profile_routes,
    movie_release_push, movie_release_routes, movie_rename_routes, movie_routes,
    movie_settings_routes, movie_title_routes, radarr_routes, remote_path_mapping_routes,
    system_routes, tag_routes,
};

/// Every area's routes, without the key check: `app::router` adds it once
/// the three APIs are merged.
pub(super) fn routes() -> Router<ApiState> {
    Router::new()
        .merge(providers())
        .merge(commands())
        .merge(movies())
        .merge(movie_files())
        .merge(releases())
        .merge(activity())
        .merge(wanted())
        .merge(calendar())
        .merge(import_lists())
        .merge(system())
        .merge(settings())
        .merge(profiles())
}

/// Radarr's providers (upstream's `ProviderControllerBase`).
fn providers() -> Router<ApiState> {
    Router::new()
        .merge(provider_router::<MovieIndexers>("/api/v3/indexer"))
        .merge(provider_router::<MovieConnections>("/api/v3/notification"))
        .merge(provider_router::<MovieImportLists>("/api/v3/importlist"))
        .merge(provider_router::<MovieMetadataConsumers>(
            "/api/v3/metadata",
        ))
        .merge(provider_router::<MovieDownloadClients>(
            "/api/v3/downloadclient",
        ))
}

/// Commands: queued, listed and cancelled.
fn commands() -> Router<ApiState> {
    Router::new()
        .route(
            "/api/v3/command",
            routing::get(command_routes::list).post(radarr_routes::create_command),
        )
        .route(
            "/api/v3/command/{id}",
            routing::get(command_routes::get).delete(command_routes::cancel),
        )
}

/// The movies, the bulk editor, alternative titles, collections, credits and posters.
fn movies() -> Router<ApiState> {
    Router::new()
        .route("/api/v3/alttitle", routing::get(movie_title_routes::list))
        .route(
            "/api/v3/collection",
            routing::get(movie_collection_routes::list).put(movie_collection_routes::update_many),
        )
        .route(
            "/api/v3/collection/{id}",
            routing::get(movie_collection_routes::get).put(movie_collection_routes::update),
        )
        .route(
            "/api/v3/alttitle/{id}",
            routing::get(movie_title_routes::get),
        )
        .route(
            "/api/v3/movie",
            routing::get(movie_routes::list).post(movie_routes::create),
        )
        .route(
            "/api/v3/movie/editor",
            routing::put(movie_editor_routes::update).delete(movie_editor_routes::delete),
        )
        .route("/api/v3/movie/import", routing::post(movie_routes::import))
        .route(
            "/api/v3/movie/{id}/folder",
            routing::get(movie_routes::folder),
        )
        .route("/api/v3/movie/lookup", routing::get(movie_routes::lookup))
        .route(
            "/api/v3/movie/lookup/tmdb",
            routing::get(movie_routes::lookup_tmdb),
        )
        .route(
            "/api/v3/movie/lookup/imdb",
            routing::get(movie_routes::lookup_imdb),
        )
        .route(
            "/api/v3/movie/{id}",
            routing::get(movie_routes::get)
                .put(movie_routes::update)
                .delete(movie_routes::delete),
        )
        .route(
            "/api/v3/mediacover/{movie_id}/{filename}",
            routing::get(media_cover_routes::movie_cover),
        )
        .route("/api/v3/credit", routing::get(movie_credit_routes::list))
        .route(
            "/api/v3/credit/{id}",
            routing::get(movie_credit_routes::get),
        )
}

/// Movie files and extra files, renaming and manual import.
fn movie_files() -> Router<ApiState> {
    Router::new()
        .route(
            "/api/v3/extrafile",
            routing::get(movie_extra_file_routes::list),
        )
        .route("/api/v3/moviefile", routing::get(movie_file_routes::list))
        .route(
            "/api/v3/manualimport",
            routing::get(movie_manual_import_routes::list)
                .post(movie_manual_import_routes::reprocess),
        )
        .route(
            "/api/v3/rename",
            routing::get(movie_rename_routes::previews),
        )
        .route(
            "/api/v3/moviefile/editor",
            routing::put(movie_file_routes::editor),
        )
        .route(
            "/api/v3/moviefile/bulk",
            routing::put(movie_file_routes::update_bulk).delete(movie_file_routes::delete_bulk),
        )
        .route(
            "/api/v3/moviefile/{id}",
            routing::get(movie_file_routes::get)
                .put(movie_file_routes::update)
                .delete(movie_file_routes::delete),
        )
}

/// Release searches, grabs and pushes, and the parser.
fn releases() -> Router<ApiState> {
    Router::new()
        .route("/api/v3/parse", routing::get(movie_parse_routes::parse))
        .route(
            "/api/v3/release",
            routing::get(movie_release_routes::search).post(movie_release_routes::grab),
        )
        .route(
            "/api/v3/release/push",
            routing::post(movie_release_push::push),
        )
}

/// The queue, history and blocklist.
fn activity() -> Router<ApiState> {
    Router::new()
        .route(
            "/api/v3/history/failed/{id}",
            routing::post(movie_history_routes::mark_failed),
        )
        .route("/api/v3/queue", routing::get(movie_queue_routes::list))
        .route(
            "/api/v3/queue/{id}",
            routing::delete(movie_queue_routes::delete),
        )
        .route(
            "/api/v3/queue/bulk",
            routing::delete(movie_queue_routes::bulk_delete),
        )
        .route(
            "/api/v3/queue/grab/{id}",
            routing::post(movie_queue_routes::grab),
        )
        .route(
            "/api/v3/queue/grab/bulk",
            routing::post(movie_queue_routes::grab_bulk),
        )
        .route(
            "/api/v3/queue/details",
            routing::get(movie_queue_routes::details),
        )
        .route(
            "/api/v3/queue/status",
            routing::get(movie_queue_routes::status),
        )
        .route("/api/v3/history", routing::get(movie_history_routes::list))
        .route(
            "/api/v3/history/since",
            routing::get(movie_history_routes::since),
        )
        .route(
            "/api/v3/history/movie",
            routing::get(movie_history_routes::movie),
        )
        .route(
            "/api/v3/blocklist",
            routing::get(movie_blocklist_routes::list),
        )
        .route(
            "/api/v3/blocklist/movie",
            routing::get(movie_blocklist_routes::movie),
        )
        .route(
            "/api/v3/blocklist/bulk",
            routing::delete(movie_blocklist_routes::bulk_delete),
        )
        .route(
            "/api/v3/blocklist/{id}",
            routing::delete(movie_blocklist_routes::delete),
        )
}

/// Missing and cutoff unmet movies.
fn wanted() -> Router<ApiState> {
    Router::new()
        .route(
            "/api/v3/wanted/missing",
            routing::get(movie_calendar_routes::missing),
        )
        .route(
            "/api/v3/wanted/cutoff",
            routing::get(movie_calendar_routes::cutoff),
        )
}

/// The calendar and its iCal feed.
fn calendar() -> Router<ApiState> {
    Router::new()
        .route(
            "/api/v3/calendar",
            routing::get(movie_calendar_routes::list),
        )
        // Radarr's routes ignore case; calendar apps keep `Radarr.ics`.
        .route(
            "/feed/v3/calendar/radarr.ics",
            routing::get(movie_calendar_routes::feed),
        )
        .route(
            "/feed/v3/calendar/Radarr.ics",
            routing::get(movie_calendar_routes::feed),
        )
}

/// The lists' movies, list exclusions and the lists' settings.
fn import_lists() -> Router<ApiState> {
    Router::new()
        .route(
            "/api/v3/exclusions",
            routing::get(movie_exclusion_routes::list).post(movie_exclusion_routes::create),
        )
        .route(
            "/api/v3/exclusions/paged",
            routing::get(movie_exclusion_routes::paged),
        )
        .route(
            "/api/v3/exclusions/bulk",
            routing::post(movie_exclusion_routes::bulk_create)
                .delete(movie_exclusion_routes::bulk_delete),
        )
        .route(
            "/api/v3/exclusions/{id}",
            routing::get(movie_exclusion_routes::get)
                .put(movie_exclusion_routes::update)
                .delete(movie_exclusion_routes::delete),
        )
        .route(
            "/api/v3/importlist/movie",
            routing::get(movie_discover_routes::list).post(movie_discover_routes::add),
        )
        .route(
            "/api/v3/config/importlist",
            routing::get(movie_list_config_routes::config),
        )
        .route(
            "/api/v3/config/importlist/{id}",
            routing::get(movie_list_config_routes::config_by_id)
                .put(movie_list_config_routes::update_config),
        )
}

/// Status, health, logs, backups, tasks, restart and the file system.
fn system() -> Router<ApiState> {
    Router::new()
        .route("/api/v3/system/status", routing::get(radarr_routes::status))
        .route("/api/v3/health", routing::get(health_routes::list_movies))
        // One Denkeeper: Radarr's system routes read the shared state
        // through the shows' handlers (D169).
        .route("/api/v3/log", routing::get(log_routes::events))
        .route("/api/v3/log/file", routing::get(log_routes::list_v3))
        .route(
            "/api/v3/log/file/{filename}",
            routing::get(log_routes::file),
        )
        .route("/api/v3/system/backup", routing::get(backup_routes::list))
        .route(
            "/api/v3/system/backup/{id}",
            routing::delete(backup_routes::delete_v3),
        )
        .route(
            "/api/v3/system/backup/restore/{id}",
            routing::post(backup_routes::restore),
        )
        .route(
            "/api/v3/system/backup/restore/upload",
            routing::post(backup_routes::restore_upload)
                .layer(axum::extract::DefaultBodyLimit::max(5_000_000_000)),
        )
        .route(
            "/api/v3/system/restart",
            routing::post(system_routes::restart),
        )
        .route(
            "/api/v3/system/shutdown",
            routing::post(system_routes::shutdown),
        )
        .route(
            "/api/v3/diskspace",
            routing::get(filesystem_routes::disk_space),
        )
        .route(
            "/api/v3/filesystem",
            routing::get(filesystem_routes::contents),
        )
        .route(
            "/api/v3/filesystem/type",
            routing::get(filesystem_routes::entity_type),
        )
        .route(
            "/api/v3/filesystem/mediafiles",
            routing::get(filesystem_routes::media_files),
        )
        .route("/api/v3/system/task", routing::get(system_routes::tasks_v3))
        .route(
            "/api/v3/system/task/{id}",
            routing::get(system_routes::task_v3),
        )
}

/// Settings, root folders, remote path mappings, tags, custom filters, languages and indexer
/// flags.
fn settings() -> Router<ApiState> {
    Router::new()
        .route(
            "/api/v3/config/mediamanagement",
            routing::get(movie_settings_routes::get_media),
        )
        .route(
            "/api/v3/config/mediamanagement/{id}",
            routing::get(movie_settings_routes::get_media_by_id)
                .put(movie_settings_routes::update_media),
        )
        .route(
            "/api/v3/config/ui",
            routing::get(movie_settings_routes::get_ui),
        )
        .route(
            "/api/v3/config/ui/{id}",
            routing::get(movie_settings_routes::get_ui_by_id).put(movie_settings_routes::update_ui),
        )
        .route(
            "/api/v3/config/host",
            routing::get(movie_settings_routes::get_host),
        )
        .route(
            "/api/v3/config/host/{id}",
            routing::get(movie_settings_routes::get_host_by_id)
                .put(movie_settings_routes::update_host),
        )
        .route(
            "/api/v3/language",
            routing::get(language_routes::list_movies),
        )
        .route(
            "/api/v3/language/{id}",
            routing::get(language_routes::get_movie),
        )
        .route(
            "/api/v3/indexerflag",
            routing::get(language_routes::indexer_flags),
        )
        .route(
            "/api/v3/config/downloadclient",
            routing::get(client_settings_routes::get_movie_download_client),
        )
        .route(
            "/api/v3/config/downloadclient/{id}",
            routing::get(client_settings_routes::get_movie_download_client_by_id)
                .put(client_settings_routes::update_movie_download_client),
        )
        .route(
            "/api/v3/remotepathmapping",
            routing::get(remote_path_mapping_routes::list)
                .post(remote_path_mapping_routes::create_v3),
        )
        .route(
            "/api/v3/remotepathmapping/{id}",
            routing::get(remote_path_mapping_routes::get)
                .put(remote_path_mapping_routes::update)
                .delete(remote_path_mapping_routes::delete_v3),
        )
        .route(
            "/api/v3/config/metadata",
            routing::get(movie_title_routes::config),
        )
        .route(
            "/api/v3/config/metadata/{id}",
            routing::get(movie_title_routes::config_by_id).put(movie_title_routes::update_config),
        )
        .route(
            "/api/v3/customfilter",
            routing::get(custom_filter_routes::list).post(custom_filter_routes::create_v3),
        )
        .route(
            "/api/v3/customfilter/{id}",
            routing::get(custom_filter_routes::get)
                .put(custom_filter_routes::update)
                .delete(custom_filter_routes::delete_v3),
        )
        .route(
            "/api/v3/rootfolder",
            routing::get(radarr_routes::list_root_folders).post(radarr_routes::create_root_folder),
        )
        .route(
            "/api/v3/rootfolder/{id}",
            routing::get(radarr_routes::get_root_folder).delete(radarr_routes::delete_root_folder),
        )
        .route(
            "/api/v3/tag",
            routing::get(tag_routes::list).post(radarr_routes::create_tag),
        )
        .route(
            "/api/v3/tag/detail",
            routing::get(radarr_routes::list_tag_details),
        )
        .route(
            "/api/v3/tag/detail/{id}",
            routing::get(radarr_routes::get_tag_details),
        )
        .route(
            "/api/v3/tag/{id}",
            routing::get(tag_routes::get)
                .put(tag_routes::update)
                .delete(radarr_routes::delete_tag),
        )
        .route(
            "/api/v3/config/indexer",
            routing::get(client_settings_routes::get_movie_indexer),
        )
        .route(
            "/api/v3/config/indexer/{id}",
            routing::get(client_settings_routes::get_movie_indexer_by_id)
                .put(client_settings_routes::update_movie_indexer),
        )
        .route(
            "/api/v3/config/naming",
            routing::get(movie_naming_routes::get),
        )
        .route(
            "/api/v3/config/naming/examples",
            routing::get(movie_naming_routes::examples),
        )
        .route(
            "/api/v3/config/naming/{id}",
            routing::get(movie_naming_routes::get_by_id).put(movie_naming_routes::update),
        )
}

/// Quality definitions, quality, delay and release profiles, custom formats and auto tagging.
fn profiles() -> Router<ApiState> {
    Router::new()
        .route(
            "/api/v3/autotagging",
            routing::get(auto_tagging_routes::list_v3).post(auto_tagging_routes::create_v3),
        )
        .route(
            "/api/v3/autotagging/schema",
            routing::get(auto_tagging_routes::schema_v3),
        )
        .route(
            "/api/v3/autotagging/{id}",
            routing::get(auto_tagging_routes::get_v3)
                .put(auto_tagging_routes::update_v3)
                .delete(auto_tagging_routes::delete_v3),
        )
        .route(
            "/api/v3/qualitydefinition",
            routing::get(radarr_routes::list_definitions),
        )
        .route(
            "/api/v3/delayprofile",
            routing::get(delay_profile_routes::list_movie).post(delay_profile_routes::create_movie),
        )
        .route(
            "/api/v3/delayprofile/reorder/{id}",
            routing::put(delay_profile_routes::reorder_movie),
        )
        .route(
            "/api/v3/delayprofile/{id}",
            routing::get(delay_profile_routes::get_movie)
                .put(delay_profile_routes::update_movie)
                .delete(delay_profile_routes::delete_movie),
        )
        .route(
            "/api/v3/releaseprofile",
            routing::get(movie_release_profile_routes::list)
                .post(movie_release_profile_routes::create),
        )
        .route(
            "/api/v3/releaseprofile/{id}",
            routing::get(movie_release_profile_routes::get)
                .put(movie_release_profile_routes::update)
                .delete(movie_release_profile_routes::delete),
        )
        .route(
            "/api/v3/customformat",
            routing::get(custom_format_routes::list_movie).post(custom_format_routes::create_movie),
        )
        .route(
            "/api/v3/customformat/schema",
            routing::get(custom_format_routes::schema_movie),
        )
        .route(
            "/api/v3/customformat/bulk",
            routing::put(custom_format_routes::bulk_update_movie)
                .delete(custom_format_routes::bulk_delete_movie),
        )
        .route(
            "/api/v3/customformat/{id}",
            routing::get(custom_format_routes::get_movie)
                .put(custom_format_routes::update_movie)
                .delete(custom_format_routes::delete_movie),
        )
        .route(
            "/api/v3/qualitydefinition/update",
            routing::put(radarr_routes::update_definitions),
        )
        .route(
            "/api/v3/qualitydefinition/limits",
            routing::get(radarr_routes::definition_limits),
        )
        .route(
            "/api/v3/qualitydefinition/{id}",
            routing::get(radarr_routes::get_definition).put(radarr_routes::update_definition),
        )
        .route(
            "/api/v3/qualityprofile",
            routing::get(radarr_routes::list_profiles).post(radarr_routes::create_profile),
        )
        .route(
            "/api/v3/qualityprofile/schema",
            routing::get(radarr_routes::profile_schema),
        )
        .route(
            "/api/v3/qualityprofile/{id}",
            routing::get(radarr_routes::get_profile)
                .put(radarr_routes::update_profile)
                .delete(radarr_routes::delete_profile),
        )
}
