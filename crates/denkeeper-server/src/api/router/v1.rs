//! Lidarr's API v1 (`/api/v1`), one function per area (D177).

use axum::Router;
use axum::routing;

use crate::api::api_state::ApiState;
use crate::api::connection_provider::MusicConnections;
use crate::api::download_client_provider::MusicDownloadClients;
use crate::api::indexer_provider::MusicIndexers;
use crate::api::metadata_provider::MusicMetadataConsumers;
use crate::api::music_import_list_provider::MusicImportLists;
use crate::api::router::provider_router::provider_router;
use crate::api::{
    album_routes, album_studio_routes, artist_editor_routes, artist_routes, auto_tagging_routes,
    backup_routes, client_settings_routes, command_routes, custom_filter_routes,
    custom_format_routes, delay_profile_routes, filesystem_routes, health_routes, language_routes,
    lidarr_routes, log_routes, media_cover_routes, music_calendar_routes, music_exclusion_routes,
    music_history_routes, music_manual_import_routes, music_naming_routes, music_parse_routes,
    music_profile_routes, music_queue_routes, music_release_profile_routes, music_release_push,
    music_release_routes, music_rename_routes, music_retag_routes, music_settings_routes,
    music_wanted_routes, remote_path_mapping_routes, system_routes, tag_routes, track_file_routes,
};

/// Every area's routes, without the key check: `app::router` adds it once
/// the three APIs are merged.
pub(super) fn routes() -> Router<ApiState> {
    Router::new()
        .merge(providers())
        .merge(commands())
        .merge(artists())
        .merge(albums())
        .merge(track_files())
        .merge(releases())
        .merge(activity())
        .merge(wanted())
        .merge(calendar())
        .merge(system())
        .merge(settings())
        .merge(profiles())
}

/// Lidarr's providers (upstream's `ProviderControllerBase`).
fn providers() -> Router<ApiState> {
    Router::new()
        .merge(provider_router::<MusicIndexers>("/api/v1/indexer"))
        .merge(provider_router::<MusicConnections>("/api/v1/notification"))
        .merge(provider_router::<MusicDownloadClients>(
            "/api/v1/downloadclient",
        ))
        .merge(provider_router::<MusicImportLists>("/api/v1/importlist"))
        .merge(provider_router::<MusicMetadataConsumers>(
            "/api/v1/metadata",
        ))
}

/// Commands: queued, listed and cancelled.
fn commands() -> Router<ApiState> {
    Router::new()
        .route(
            "/api/v1/command",
            routing::get(command_routes::list).post(lidarr_routes::create_command),
        )
        .route(
            "/api/v1/command/{id}",
            routing::get(command_routes::get).delete(command_routes::cancel),
        )
}

/// The artists, the bulk editors and the artists' covers.
fn artists() -> Router<ApiState> {
    Router::new()
        .route(
            "/api/v1/artist",
            routing::get(artist_routes::list).post(artist_routes::create),
        )
        .route("/api/v1/artist/lookup", routing::get(artist_routes::lookup))
        .route(
            "/api/v1/artist/editor",
            routing::put(artist_editor_routes::update).delete(artist_editor_routes::delete),
        )
        .route(
            "/api/v1/albumstudio",
            routing::post(album_studio_routes::update),
        )
        .route(
            "/api/v1/mediacover/artist/{artist_id}/{filename}",
            routing::get(media_cover_routes::artist_cover),
        )
        .route(
            "/api/v1/artist/{id}",
            routing::get(artist_routes::get)
                .put(artist_routes::update)
                .delete(artist_routes::delete),
        )
}

/// Albums, tracks, album searches and the albums' covers.
fn albums() -> Router<ApiState> {
    Router::new()
        .route(
            "/api/v1/album",
            routing::get(album_routes::list).post(album_routes::create),
        )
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
            "/api/v1/mediacover/album/{album_id}/{filename}",
            routing::get(media_cover_routes::album_cover),
        )
}

/// Track files, renaming, retagging and manual import.
fn track_files() -> Router<ApiState> {
    Router::new()
        .route(
            "/api/v1/rename",
            routing::get(music_rename_routes::previews),
        )
        .route("/api/v1/retag", routing::get(music_retag_routes::previews))
        .route(
            "/api/v1/manualimport",
            routing::get(music_manual_import_routes::list).post(music_manual_import_routes::update),
        )
        .route("/api/v1/trackfile", routing::get(track_file_routes::list))
        .route(
            "/api/v1/trackfile/editor",
            routing::put(track_file_routes::editor),
        )
        .route(
            "/api/v1/trackfile/bulk",
            routing::delete(track_file_routes::delete_bulk),
        )
        .route(
            "/api/v1/trackfile/{id}",
            routing::get(track_file_routes::get)
                .put(track_file_routes::update)
                .delete(track_file_routes::delete),
        )
}

/// Release searches, grabs and pushes, and the parser.
fn releases() -> Router<ApiState> {
    Router::new()
        .route("/api/v1/parse", routing::get(music_parse_routes::parse))
        .route(
            "/api/v1/release",
            routing::get(music_release_routes::search).post(music_release_routes::grab),
        )
        .route(
            "/api/v1/release/push",
            routing::post(music_release_push::push),
        )
}

/// The queue, history and blocklist.
fn activity() -> Router<ApiState> {
    Router::new()
        .route("/api/v1/queue", routing::get(music_queue_routes::list))
        .route(
            "/api/v1/queue/{id}",
            routing::delete(music_queue_routes::delete),
        )
        .route(
            "/api/v1/queue/bulk",
            routing::delete(music_queue_routes::bulk_delete),
        )
        .route(
            "/api/v1/queue/grab/{id}",
            routing::post(music_queue_routes::grab),
        )
        .route(
            "/api/v1/queue/grab/bulk",
            routing::post(music_queue_routes::grab_bulk),
        )
        .route(
            "/api/v1/history/failed/{id}",
            routing::post(music_history_routes::mark_failed),
        )
        .route(
            "/api/v1/queue/status",
            routing::get(music_queue_routes::status),
        )
        .route(
            "/api/v1/queue/details",
            routing::get(music_queue_routes::details),
        )
        .route("/api/v1/history", routing::get(music_history_routes::list))
        .route(
            "/api/v1/history/since",
            routing::get(music_history_routes::since),
        )
        .route(
            "/api/v1/history/artist",
            routing::get(music_history_routes::artist),
        )
        .route(
            "/api/v1/blocklist",
            routing::get(music_history_routes::blocklist),
        )
        .route(
            "/api/v1/blocklist/bulk",
            routing::delete(music_history_routes::delete_blocklisted_bulk),
        )
        .route(
            "/api/v1/blocklist/{id}",
            routing::delete(music_history_routes::delete_blocklisted),
        )
}

/// Missing and cutoff unmet albums.
fn wanted() -> Router<ApiState> {
    Router::new()
        .route(
            "/api/v1/wanted/missing",
            routing::get(music_wanted_routes::missing),
        )
        .route(
            "/api/v1/wanted/missing/{id}",
            routing::get(music_wanted_routes::album),
        )
        .route(
            "/api/v1/wanted/cutoff",
            routing::get(music_wanted_routes::cutoff),
        )
        .route(
            "/api/v1/wanted/cutoff/{id}",
            routing::get(music_wanted_routes::album),
        )
}

/// The calendar and its iCal feed.
fn calendar() -> Router<ApiState> {
    Router::new()
        .route(
            "/api/v1/calendar",
            routing::get(music_calendar_routes::list),
        )
        .route(
            "/api/v1/calendar/{id}",
            routing::get(music_calendar_routes::get),
        )
        // Lidarr's routes ignore case; calendar apps keep `Lidarr.ics`.
        .route(
            "/feed/v1/calendar/lidarr.ics",
            routing::get(music_calendar_routes::feed),
        )
        .route(
            "/feed/v1/calendar/Lidarr.ics",
            routing::get(music_calendar_routes::feed),
        )
}

/// Status, health, logs, backups, tasks, restart and the file system.
fn system() -> Router<ApiState> {
    Router::new()
        .route("/api/v1/system/status", routing::get(lidarr_routes::status))
        // One Denkeeper: Lidarr's system routes read the shared state
        // through the shows' and movies' handlers (D169, D177).
        .route("/api/v1/log", routing::get(log_routes::events))
        .route("/api/v1/log/file", routing::get(log_routes::list_v1))
        .route(
            "/api/v1/log/file/{filename}",
            routing::get(log_routes::file),
        )
        .route("/api/v1/system/backup", routing::get(backup_routes::list))
        .route(
            "/api/v1/system/backup/{id}",
            routing::delete(backup_routes::delete_v3),
        )
        .route(
            "/api/v1/system/backup/restore/{id}",
            routing::post(backup_routes::restore),
        )
        .route(
            "/api/v1/system/backup/restore/upload",
            routing::post(backup_routes::restore_upload)
                .layer(axum::extract::DefaultBodyLimit::max(5_000_000_000)),
        )
        .route(
            "/api/v1/system/restart",
            routing::post(system_routes::restart),
        )
        .route(
            "/api/v1/system/shutdown",
            routing::post(system_routes::shutdown),
        )
        .route("/api/v1/system/task", routing::get(system_routes::tasks_v3))
        .route(
            "/api/v1/system/task/{id}",
            routing::get(system_routes::task_v3),
        )
        .route(
            "/api/v1/diskspace",
            routing::get(filesystem_routes::disk_space),
        )
        .route(
            "/api/v1/filesystem",
            routing::get(filesystem_routes::contents),
        )
        .route(
            "/api/v1/filesystem/type",
            routing::get(filesystem_routes::entity_type),
        )
        .route(
            "/api/v1/filesystem/mediafiles",
            routing::get(filesystem_routes::audio_files),
        )
        .route("/api/v1/health", routing::get(health_routes::list_music))
}

/// Settings, root folders, remote path mappings, list exclusions, tags, custom filters,
/// languages and indexer flags.
fn settings() -> Router<ApiState> {
    Router::new()
        // Lidarr's resource is the shows' v5 one (D177).
        .route(
            "/api/v1/config/downloadclient",
            routing::get(client_settings_routes::get_download_client),
        )
        .route(
            "/api/v1/config/downloadclient/{id}",
            routing::get(client_settings_routes::get_download_client_by_id)
                .put(client_settings_routes::update_download_client),
        )
        .route(
            "/api/v1/remotepathmapping",
            routing::get(remote_path_mapping_routes::list)
                .post(remote_path_mapping_routes::create_v1),
        )
        .route(
            "/api/v1/remotepathmapping/{id}",
            routing::get(remote_path_mapping_routes::get)
                .put(remote_path_mapping_routes::update_v1)
                .delete(remote_path_mapping_routes::delete_v3),
        )
        .route(
            "/api/v1/indexerflag",
            routing::get(language_routes::music_indexer_flags),
        )
        // Lidarr's resource is the shows' v5 one (D177).
        .route(
            "/api/v1/config/indexer",
            routing::get(client_settings_routes::get_indexer),
        )
        .route(
            "/api/v1/config/indexer/{id}",
            routing::get(client_settings_routes::get_indexer_by_id)
                .put(client_settings_routes::update_indexer),
        )
        .route(
            "/api/v1/customfilter",
            routing::get(custom_filter_routes::list).post(custom_filter_routes::create_v1),
        )
        .route(
            "/api/v1/customfilter/{id}",
            routing::get(custom_filter_routes::get)
                .put(custom_filter_routes::update)
                .delete(custom_filter_routes::delete_v3),
        )
        .route(
            "/api/v1/language",
            routing::get(language_routes::list_music),
        )
        .route(
            "/api/v1/language/{id}",
            routing::get(language_routes::get_music),
        )
        .route(
            "/api/v1/importlistexclusion",
            routing::get(music_exclusion_routes::list).post(music_exclusion_routes::create),
        )
        .route(
            "/api/v1/importlistexclusion/{id}",
            routing::get(music_exclusion_routes::get)
                .put(music_exclusion_routes::update)
                .delete(music_exclusion_routes::delete),
        )
        .route(
            "/api/v1/config/mediamanagement",
            routing::get(music_settings_routes::get_media),
        )
        .route(
            "/api/v1/config/mediamanagement/{id}",
            routing::get(music_settings_routes::get_media_by_id)
                .put(music_settings_routes::update_media),
        )
        .route(
            "/api/v1/config/ui",
            routing::get(music_settings_routes::get_ui),
        )
        .route(
            "/api/v1/config/ui/{id}",
            routing::get(music_settings_routes::get_ui_by_id).put(music_settings_routes::update_ui),
        )
        .route(
            "/api/v1/config/host",
            routing::get(music_settings_routes::get_host),
        )
        .route(
            "/api/v1/config/host/{id}",
            routing::get(music_settings_routes::get_host_by_id)
                .put(music_settings_routes::update_host),
        )
        .route(
            "/api/v1/config/metadataprovider",
            routing::get(music_settings_routes::get_metadata_provider),
        )
        .route(
            "/api/v1/config/metadataprovider/{id}",
            routing::get(music_settings_routes::get_metadata_provider_by_id)
                .put(music_settings_routes::update_metadata_provider),
        )
        .route(
            "/api/v1/config/naming",
            routing::get(music_naming_routes::get),
        )
        .route(
            "/api/v1/config/naming/examples",
            routing::get(music_naming_routes::examples),
        )
        .route(
            "/api/v1/config/naming/{id}",
            routing::get(music_naming_routes::get_by_id).put(music_naming_routes::update),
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
}

/// Quality definitions, quality, metadata, delay and release profiles, custom formats and auto
/// tagging.
fn profiles() -> Router<ApiState> {
    Router::new()
        .route(
            "/api/v1/qualitydefinition",
            routing::get(lidarr_routes::list_definitions),
        )
        .route(
            "/api/v1/qualitydefinition/update",
            routing::put(music_profile_routes::update_definitions),
        )
        .route(
            "/api/v1/qualitydefinition/{id}",
            routing::get(lidarr_routes::get_definition)
                .put(music_profile_routes::update_definition),
        )
        .route(
            "/api/v1/qualityprofile",
            routing::get(lidarr_routes::list_profiles).post(music_profile_routes::create_profile),
        )
        .route(
            "/api/v1/qualityprofile/schema",
            routing::get(music_profile_routes::profile_schema),
        )
        .route(
            "/api/v1/qualityprofile/{id}",
            routing::get(lidarr_routes::get_profile)
                .put(music_profile_routes::update_profile)
                .delete(music_profile_routes::delete_profile),
        )
        .route(
            "/api/v1/metadataprofile",
            routing::get(lidarr_routes::list_metadata_profiles)
                .post(music_profile_routes::create_metadata_profile),
        )
        .route(
            "/api/v1/metadataprofile/schema",
            routing::get(music_profile_routes::metadata_profile_schema),
        )
        .route(
            "/api/v1/metadataprofile/{id}",
            routing::get(lidarr_routes::get_metadata_profile)
                .put(music_profile_routes::update_metadata_profile)
                .delete(music_profile_routes::delete_metadata_profile),
        )
        .route(
            "/api/v1/autotagging",
            routing::get(auto_tagging_routes::list_v1).post(auto_tagging_routes::create_v1),
        )
        .route(
            "/api/v1/autotagging/schema",
            routing::get(auto_tagging_routes::schema_v1),
        )
        .route(
            "/api/v1/autotagging/{id}",
            routing::get(auto_tagging_routes::get_v1)
                .put(auto_tagging_routes::update_v1)
                .delete(auto_tagging_routes::delete_v1),
        )
        .route(
            "/api/v1/delayprofile",
            routing::get(delay_profile_routes::list_music).post(delay_profile_routes::create_music),
        )
        .route(
            "/api/v1/delayprofile/reorder/{id}",
            routing::put(delay_profile_routes::reorder_music),
        )
        .route(
            "/api/v1/delayprofile/{id}",
            routing::get(delay_profile_routes::get_music)
                .put(delay_profile_routes::update_music)
                .delete(delay_profile_routes::delete_music),
        )
        .route(
            "/api/v1/releaseprofile",
            routing::get(music_release_profile_routes::list)
                .post(music_release_profile_routes::create),
        )
        .route(
            "/api/v1/releaseprofile/{id}",
            routing::get(music_release_profile_routes::get)
                .put(music_release_profile_routes::update)
                .delete(music_release_profile_routes::delete),
        )
        .route(
            "/api/v1/customformat",
            routing::get(custom_format_routes::list_music).post(custom_format_routes::create_music),
        )
        .route(
            "/api/v1/customformat/schema",
            routing::get(custom_format_routes::schema_music),
        )
        .route(
            "/api/v1/customformat/bulk",
            routing::put(custom_format_routes::bulk_update_music)
                .delete(custom_format_routes::bulk_delete_music),
        )
        .route(
            "/api/v1/customformat/{id}",
            routing::get(custom_format_routes::get_music)
                .put(custom_format_routes::update_music)
                .delete(custom_format_routes::delete_music),
        )
}
