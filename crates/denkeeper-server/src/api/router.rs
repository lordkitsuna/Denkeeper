//! The `/api` routes and their API key check.

use axum::Router;
use axum::middleware;
use axum::routing;

use crate::api::api_state::ApiState;
use crate::api::connection_provider::{Connections, MovieConnections};
use crate::api::download_client_provider::{DownloadClients, MovieDownloadClients};
use crate::api::import_list_provider::ImportLists;
use crate::api::indexer_provider::{Indexers, MovieIndexers};
use crate::api::metadata_provider::{MetadataConsumers, MovieMetadataConsumers};
use crate::api::movie_import_list_provider::MovieImportLists;
use crate::api::provider_routes::ProviderKind;
use crate::api::{
    album_routes, api_info, api_key, artist_routes, auto_tagging_routes, backup_routes,
    blocklist_routes, calendar_feed, calendar_routes, client_settings_routes, command_routes,
    custom_filter_routes, custom_format_routes, delay_profile_routes, episode_file_routes,
    episode_routes, filesystem_routes, general_settings_routes, health_routes, history_routes,
    import_list_exclusion_routes, import_list_settings_routes, language_routes, lidarr_routes,
    log_routes, manual_import_routes, media_cover_routes, media_management_routes,
    movie_blocklist_routes, movie_calendar_routes, movie_collection_routes, movie_credit_routes,
    movie_discover_routes, movie_editor_routes, movie_exclusion_routes, movie_extra_file_routes,
    movie_file_routes, movie_history_routes, movie_list_config_routes, movie_manual_import_routes,
    movie_naming_routes, movie_parse_routes, movie_queue_routes, movie_release_profile_routes,
    movie_release_push, movie_release_routes, movie_rename_routes, movie_routes,
    movie_settings_routes, movie_title_routes, naming_routes, parse_routes, provider_routes,
    quality_routes, queue_routes, radarr_routes, release_profile_routes, release_push,
    release_routes, remote_path_mapping_routes, rename_routes, root_folder_routes,
    season_pass_routes, series_add, series_edit, series_editor_routes, series_routes,
    system_routes, tag_routes, ui_settings_routes, wanted_routes,
};

/// A provider kind's routes under `base` (upstream's `ProviderControllerBase`).
fn provider_router<K: ProviderKind>(base: &str) -> Router<ApiState> {
    let router = Router::new()
        .route(
            base,
            routing::get(provider_routes::list::<K>).post(provider_routes::create::<K>),
        )
        .route(
            &format!("{base}/schema"),
            routing::get(provider_routes::schema::<K>),
        )
        .route(
            &format!("{base}/test"),
            routing::post(provider_routes::test::<K>),
        )
        .route(
            &format!("{base}/testall"),
            routing::post(provider_routes::test_all::<K>),
        )
        .route(
            &format!("{base}/action/{{name}}"),
            routing::post(provider_routes::action::<K>),
        )
        .route(
            &format!("{base}/{{id}}"),
            routing::get(provider_routes::get::<K>)
                .put(provider_routes::update::<K>)
                .delete(provider_routes::delete::<K>),
        );
    if !K::BULK {
        return router;
    }
    router.route(
        &format!("{base}/bulk"),
        routing::put(provider_routes::bulk_update::<K>).delete(provider_routes::bulk_delete::<K>),
    )
}

/// The music routes under `/api/v1`, Lidarr's API (D177).
fn lidarr_router() -> Router<ApiState> {
    Router::new()
        .route("/api/v1/system/status", routing::get(lidarr_routes::status))
        .route(
            "/api/v1/artist",
            routing::get(artist_routes::list).post(artist_routes::create),
        )
        .route("/api/v1/artist/lookup", routing::get(artist_routes::lookup))
        .route("/api/v1/album", routing::get(album_routes::list))
        .route("/api/v1/album/lookup", routing::get(album_routes::lookup))
        .route("/api/v1/album/monitor", routing::put(album_routes::monitor))
        .route(
            "/api/v1/album/{id}",
            routing::get(album_routes::get)
                .put(album_routes::update)
                .delete(album_routes::delete),
        )
        .route("/api/v1/search", routing::get(album_routes::search))
        .route("/api/v1/track", routing::get(album_routes::tracks))
        .route("/api/v1/track/{id}", routing::get(album_routes::track))
        .route(
            "/api/v1/mediacover/artist/{artist_id}/{filename}",
            routing::get(media_cover_routes::artist_cover),
        )
        .route(
            "/api/v1/mediacover/album/{album_id}/{filename}",
            routing::get(media_cover_routes::album_cover),
        )
        .route(
            "/api/v1/artist/{id}",
            routing::get(artist_routes::get)
                .put(artist_routes::update)
                .delete(artist_routes::delete),
        )
        .route(
            "/api/v1/command",
            routing::get(command_routes::list).post(lidarr_routes::create_command),
        )
        .route(
            "/api/v1/command/{id}",
            routing::get(command_routes::get).delete(command_routes::cancel),
        )
        .route(
            "/api/v1/tag",
            routing::get(tag_routes::list).post(lidarr_routes::create_tag),
        )
        .route(
            "/api/v1/tag/detail",
            routing::get(lidarr_routes::list_tag_details),
        )
        .route(
            "/api/v1/tag/detail/{id}",
            routing::get(lidarr_routes::get_tag_details),
        )
        .route(
            "/api/v1/tag/{id}",
            routing::get(tag_routes::get)
                .put(tag_routes::update)
                .delete(lidarr_routes::delete_tag),
        )
        .route(
            "/api/v1/rootfolder",
            routing::get(lidarr_routes::list_root_folders).post(lidarr_routes::create_root_folder),
        )
        .route(
            "/api/v1/rootfolder/{id}",
            routing::get(lidarr_routes::get_root_folder)
                .put(lidarr_routes::update_root_folder)
                .delete(lidarr_routes::delete_root_folder),
        )
        .route(
            "/api/v1/qualitydefinition",
            routing::get(lidarr_routes::list_definitions),
        )
        .route(
            "/api/v1/qualitydefinition/{id}",
            routing::get(lidarr_routes::get_definition),
        )
        .route(
            "/api/v1/qualityprofile",
            routing::get(lidarr_routes::list_profiles),
        )
        .route(
            "/api/v1/qualityprofile/{id}",
            routing::get(lidarr_routes::get_profile),
        )
        .route(
            "/api/v1/metadataprofile",
            routing::get(lidarr_routes::list_metadata_profiles),
        )
        .route(
            "/api/v1/metadataprofile/{id}",
            routing::get(lidarr_routes::get_metadata_profile),
        )
}

/// The movie routes under `/api/v3`, Radarr's API (D98, D101).
fn radarr_router() -> Router<ApiState> {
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
        .route("/api/v3/system/task", routing::get(system_routes::tasks_v3))
        .route(
            "/api/v3/system/task/{id}",
            routing::get(system_routes::task_v3),
        )
        .route(
            "/api/v3/calendar",
            routing::get(movie_calendar_routes::list),
        )
        .route("/api/v3/alttitle", routing::get(movie_title_routes::list))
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
        .route(
            "/api/v3/config/metadata",
            routing::get(movie_title_routes::config),
        )
        .route(
            "/api/v3/config/metadata/{id}",
            routing::get(movie_title_routes::config_by_id).put(movie_title_routes::update_config),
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
        .route(
            "/api/v3/wanted/missing",
            routing::get(movie_calendar_routes::missing),
        )
        .route(
            "/api/v3/wanted/cutoff",
            routing::get(movie_calendar_routes::cutoff),
        )
        .route(
            "/api/v3/command",
            routing::get(command_routes::list).post(radarr_routes::create_command),
        )
        .route(
            "/api/v3/command/{id}",
            routing::get(command_routes::get).delete(command_routes::cancel),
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
        .route("/api/v3/parse", routing::get(movie_parse_routes::parse))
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
            "/api/v3/customfilter",
            routing::get(custom_filter_routes::list).post(custom_filter_routes::create_v3),
        )
        .route(
            "/api/v3/customfilter/{id}",
            routing::get(custom_filter_routes::get)
                .put(custom_filter_routes::update)
                .delete(custom_filter_routes::delete_v3),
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
        .route(
            "/api/v3/release",
            routing::get(movie_release_routes::search).post(movie_release_routes::grab),
        )
        .route(
            "/api/v3/release/push",
            routing::post(movie_release_push::push),
        )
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
        .route(
            "/api/v3/extrafile",
            routing::get(movie_extra_file_routes::list),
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

/// Every `/api` route, behind the API key. Unknown `/api` paths fall through to
/// the app's 404 without asking for a key, as upstream (routing runs before
/// authorization there).
pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/api", routing::get(api_info::get))
        .route(
            "/api/v5/command",
            routing::get(command_routes::list).post(command_routes::create),
        )
        .route(
            "/api/v5/command/{id}",
            routing::get(command_routes::get).delete(command_routes::cancel),
        )
        .merge(provider_router::<Connections>("/api/v5/connection"))
        .merge(provider_router::<DownloadClients>("/api/v5/downloadclient"))
        .merge(provider_router::<Indexers>("/api/v5/indexer"))
        .merge(provider_router::<ImportLists>("/api/v5/importlist"))
        .merge(provider_router::<MetadataConsumers>("/api/v5/metadata"))
        .route(
            "/api/v5/release",
            routing::get(release_routes::search).post(release_routes::grab_release),
        )
        .route("/api/v5/release/push", routing::post(release_push::push))
        .route("/api/v5/blocklist", routing::get(blocklist_routes::list))
        .route(
            "/api/v5/wanted/missing",
            routing::get(wanted_routes::missing),
        )
        .route(
            "/api/v5/wanted/missing/{id}",
            routing::get(wanted_routes::episode),
        )
        .route("/api/v5/wanted/cutoff", routing::get(wanted_routes::cutoff))
        .route("/api/v5/log", routing::get(log_routes::events))
        .route("/api/v5/log/file", routing::get(log_routes::list))
        .route(
            "/api/v5/log/file/{filename}",
            routing::get(log_routes::file),
        )
        .route("/api/v5/calendar", routing::get(calendar_routes::list))
        // Upstream's routes ignore case; calendar apps keep `Sonarr.ics`.
        .route(
            "/feed/v5/calendar/sonarr.ics",
            routing::get(calendar_feed::get),
        )
        .route(
            "/feed/v5/calendar/Sonarr.ics",
            routing::get(calendar_feed::get),
        )
        .route("/api/v5/calendar/{id}", routing::get(calendar_routes::get))
        .route("/api/v5/health", routing::get(health_routes::list))
        .route("/api/v5/system/status", routing::get(system_routes::status))
        .route("/api/v5/system/backup", routing::get(backup_routes::list))
        .route(
            "/api/v5/system/backup/{id}",
            routing::delete(backup_routes::delete),
        )
        .route(
            "/api/v5/system/backup/restore/{id}",
            routing::post(backup_routes::restore),
        )
        // Upstream allows uploads up to 5 GB.
        .route(
            "/api/v5/system/backup/restore/upload",
            routing::post(backup_routes::restore_upload)
                .layer(axum::extract::DefaultBodyLimit::max(5_000_000_000)),
        )
        .route(
            "/api/v5/system/restart",
            routing::post(system_routes::restart),
        )
        .route(
            "/api/v5/system/shutdown",
            routing::post(system_routes::shutdown),
        )
        .route("/api/v5/system/task", routing::get(system_routes::tasks))
        .route(
            "/api/v5/system/task/{id}",
            routing::get(system_routes::task),
        )
        .route(
            "/api/v5/wanted/cutoff/{id}",
            routing::get(wanted_routes::episode),
        )
        .route(
            "/api/v5/blocklist/bulk",
            routing::delete(blocklist_routes::bulk_delete),
        )
        .route(
            "/api/v5/blocklist/{id}",
            routing::delete(blocklist_routes::delete),
        )
        .route(
            "/api/v5/history/failed/{id}",
            routing::post(history_routes::mark_failed),
        )
        .route(
            "/api/v5/autotagging",
            routing::get(auto_tagging_routes::list).post(auto_tagging_routes::create),
        )
        .route(
            "/api/v5/autotagging/schema",
            routing::get(auto_tagging_routes::schema),
        )
        .route(
            "/api/v5/autotagging/{id}",
            routing::get(auto_tagging_routes::get)
                .put(auto_tagging_routes::update)
                .delete(auto_tagging_routes::delete),
        )
        .route(
            "/api/v5/customformat",
            routing::get(custom_format_routes::list).post(custom_format_routes::create),
        )
        .route(
            "/api/v5/customformat/bulk",
            routing::put(custom_format_routes::bulk_update)
                .delete(custom_format_routes::bulk_delete),
        )
        .route(
            "/api/v5/customformat/schema",
            routing::get(custom_format_routes::schema),
        )
        .route(
            "/api/v5/customformat/{id}",
            routing::get(custom_format_routes::get)
                .put(custom_format_routes::update)
                .delete(custom_format_routes::delete),
        )
        .route("/api/v5/history", routing::get(history_routes::list))
        .route("/api/v5/history/since", routing::get(history_routes::since))
        .route(
            "/api/v5/history/series",
            routing::get(history_routes::series),
        )
        .route(
            "/api/v5/history/episode",
            routing::get(history_routes::episode),
        )
        .route(
            "/api/v5/qualitydefinition",
            routing::get(quality_routes::list_definitions).put(quality_routes::update_definitions),
        )
        .route(
            "/api/v5/qualitydefinition/{id}",
            routing::get(quality_routes::get_definition).put(quality_routes::update_definition),
        )
        .route(
            "/api/v5/customfilter",
            routing::get(custom_filter_routes::list).post(custom_filter_routes::create),
        )
        .route(
            "/api/v5/customfilter/{id}",
            routing::get(custom_filter_routes::get)
                .put(custom_filter_routes::update)
                .delete(custom_filter_routes::delete),
        )
        .route(
            "/api/v5/tag",
            routing::get(tag_routes::list).post(tag_routes::create),
        )
        .route("/api/v5/tag/detail", routing::get(tag_routes::list_details))
        .route(
            "/api/v5/tag/detail/{id}",
            routing::get(tag_routes::get_details),
        )
        .route(
            "/api/v5/tag/{id}",
            routing::get(tag_routes::get)
                .put(tag_routes::update)
                .delete(tag_routes::delete),
        )
        .route(
            "/api/v5/delayprofile",
            routing::get(delay_profile_routes::list).post(delay_profile_routes::create),
        )
        .route(
            "/api/v5/delayprofile/reorder/{id}",
            routing::put(delay_profile_routes::reorder),
        )
        .route(
            "/api/v5/delayprofile/{id}",
            routing::get(delay_profile_routes::get)
                .put(delay_profile_routes::update)
                .delete(delay_profile_routes::delete),
        )
        .route(
            "/api/v5/episodefile",
            routing::get(episode_file_routes::list),
        )
        .route(
            "/api/v5/episodefile/bulk",
            routing::put(episode_file_routes::update_bulk).delete(episode_file_routes::delete_bulk),
        )
        .route(
            "/api/v5/episodefile/{id}",
            routing::get(episode_file_routes::get)
                .put(episode_file_routes::update)
                .delete(episode_file_routes::delete),
        )
        .route("/api/v5/rename", routing::get(rename_routes::previews))
        .route("/api/v5/rename/bulk", routing::get(rename_routes::bulk))
        .route("/api/v5/settings/naming", routing::get(naming_routes::get))
        .route(
            "/api/v5/settings/naming/examples",
            routing::get(naming_routes::examples),
        )
        .route(
            "/api/v5/settings/naming/{id}",
            routing::get(naming_routes::get_by_id).put(naming_routes::update),
        )
        .route(
            "/api/v5/settings/mediamanagement",
            routing::get(media_management_routes::get),
        )
        .route(
            "/api/v5/settings/mediamanagement/{id}",
            routing::get(media_management_routes::get_by_id).put(media_management_routes::update),
        )
        .route(
            "/api/v5/settings/general",
            routing::get(general_settings_routes::get),
        )
        .route(
            "/api/v5/settings/general/{id}",
            routing::get(general_settings_routes::get_by_id).put(general_settings_routes::update),
        )
        .route(
            "/api/v5/manualimport",
            routing::get(manual_import_routes::list).post(manual_import_routes::reprocess),
        )
        .route(
            "/api/v5/mediacover/{series_id}/{filename}",
            routing::get(media_cover_routes::cover),
        )
        .route("/api/v5/language", routing::get(language_routes::list))
        .route("/api/v5/language/{id}", routing::get(language_routes::get))
        .route(
            "/api/v5/diskspace",
            routing::get(filesystem_routes::disk_space),
        )
        .route(
            "/api/v5/filesystem",
            routing::get(filesystem_routes::contents),
        )
        .route(
            "/api/v5/filesystem/type",
            routing::get(filesystem_routes::entity_type),
        )
        .route(
            "/api/v5/filesystem/mediafiles",
            routing::get(filesystem_routes::media_files),
        )
        .route("/api/v5/settings/ui", routing::get(ui_settings_routes::get))
        .route(
            "/api/v5/settings/ui/{id}",
            routing::get(ui_settings_routes::get_by_id).put(ui_settings_routes::update),
        )
        .route(
            "/api/v5/settings/indexer",
            routing::get(client_settings_routes::get_indexer),
        )
        .route(
            "/api/v5/settings/indexer/{id}",
            routing::get(client_settings_routes::get_indexer_by_id)
                .put(client_settings_routes::update_indexer),
        )
        .route(
            "/api/v5/settings/downloadclient",
            routing::get(client_settings_routes::get_download_client),
        )
        .route(
            "/api/v5/settings/downloadclient/{id}",
            routing::get(client_settings_routes::get_download_client_by_id)
                .put(client_settings_routes::update_download_client),
        )
        .route(
            "/api/v5/settings/importlist",
            routing::get(import_list_settings_routes::get),
        )
        .route(
            "/api/v5/settings/importlist/{id}",
            routing::get(import_list_settings_routes::get_by_id)
                .put(import_list_settings_routes::update),
        )
        .route(
            "/api/v5/importlistexclusion",
            routing::get(import_list_exclusion_routes::list)
                .post(import_list_exclusion_routes::create),
        )
        .route(
            "/api/v5/importlistexclusion/bulk",
            routing::delete(import_list_exclusion_routes::bulk_delete),
        )
        .route(
            "/api/v5/importlistexclusion/{id}",
            routing::get(import_list_exclusion_routes::get)
                .put(import_list_exclusion_routes::update)
                .delete(import_list_exclusion_routes::delete),
        )
        .route(
            "/api/v5/remotepathmapping",
            routing::get(remote_path_mapping_routes::list).post(remote_path_mapping_routes::create),
        )
        .route(
            "/api/v5/remotepathmapping/{id}",
            routing::get(remote_path_mapping_routes::get)
                .put(remote_path_mapping_routes::update)
                .delete(remote_path_mapping_routes::delete),
        )
        .route(
            "/api/v5/releaseprofile",
            routing::get(release_profile_routes::list).post(release_profile_routes::create),
        )
        .route(
            "/api/v5/releaseprofile/{id}",
            routing::get(release_profile_routes::get)
                .put(release_profile_routes::update)
                .delete(release_profile_routes::delete),
        )
        .route(
            "/api/v5/qualityprofile",
            routing::get(quality_routes::list_profiles).post(quality_routes::create_profile),
        )
        .route(
            "/api/v5/qualityprofile/schema",
            routing::get(quality_routes::profile_schema),
        )
        .route(
            "/api/v5/qualityprofile/{id}",
            routing::get(quality_routes::get_profile)
                .put(quality_routes::update_profile)
                .delete(quality_routes::delete_profile),
        )
        .route("/api/v5/queue", routing::get(queue_routes::list))
        .route(
            "/api/v5/queue/bulk",
            routing::delete(queue_routes::bulk_delete),
        )
        .route(
            "/api/v5/queue/grab/bulk",
            routing::post(queue_routes::grab_bulk),
        )
        .route("/api/v5/queue/grab/{id}", routing::post(queue_routes::grab))
        .route("/api/v5/queue/details", routing::get(queue_routes::details))
        .route("/api/v5/queue/status", routing::get(queue_routes::status))
        .route("/api/v5/queue/{id}", routing::delete(queue_routes::delete))
        .route(
            "/api/v5/rootfolder",
            routing::get(root_folder_routes::list).post(root_folder_routes::create),
        )
        .route(
            "/api/v5/rootfolder/{id}",
            routing::get(root_folder_routes::get).delete(root_folder_routes::delete),
        )
        .route(
            "/api/v5/series",
            routing::get(series_routes::list).post(series_add::create),
        )
        .route("/api/v5/series/import", routing::post(series_add::import))
        .route("/api/v5/parse", routing::get(parse_routes::parse))
        .route("/api/v5/series/lookup", routing::get(series_routes::lookup))
        .route(
            "/api/v5/seasonpass",
            routing::post(season_pass_routes::update),
        )
        .route(
            "/api/v5/series/editor",
            routing::put(series_editor_routes::update).delete(series_editor_routes::delete),
        )
        .route(
            "/api/v5/series/{id}",
            routing::get(series_routes::get)
                .put(series_edit::update)
                .delete(series_add::delete),
        )
        .route(
            "/api/v5/series/{id}/season",
            routing::put(series_edit::update_season),
        )
        .route("/api/v5/episode", routing::get(episode_routes::list))
        .route(
            "/api/v5/episode/monitor",
            routing::put(series_edit::update_episodes),
        )
        .route(
            "/api/v5/episode/{id}",
            routing::get(episode_routes::get).put(series_edit::update_episode),
        )
        .merge(radarr_router())
        .merge(lidarr_router())
        .route_layer(middleware::from_fn_with_state(
            state.api_key.clone(),
            api_key::require,
        ))
        .with_state(state)
}
