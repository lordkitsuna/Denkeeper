//! The web UI's routes (D29): sign-in and static files open, every page
//! behind [`ui_access::require_viewer`], every POST behind
//! [`ui_access::same_origin`], and the interactive search pages, whose
//! GETs run indexer searches, behind
//! [`ui_access::same_origin_navigation`] (D192).

use axum::Router;
use axum::middleware;
use axum::routing;

use crate::ui::activity_pages;
use crate::ui::add_import_page;
use crate::ui::add_series_page;
use crate::ui::assets;
use crate::ui::auto_tag_pages;
use crate::ui::backup_page;
use crate::ui::calendar_page;
use crate::ui::cleanup_page;
use crate::ui::custom_format_pages;
use crate::ui::delay_profile_pages;
use crate::ui::dry_run_page;
use crate::ui::episode_details_page;
use crate::ui::events_page;
use crate::ui::exclusion_pages;
use crate::ui::import_page;
use crate::ui::interactive_search_page;
use crate::ui::list_sync_pages;
use crate::ui::live_events;
use crate::ui::manual_import_page;
use crate::ui::movie_collection_page;
use crate::ui::movie_discover_page;
use crate::ui::movie_import_page;
use crate::ui::movie_list_pages;
use crate::ui::movie_naming_page;
use crate::ui::movie_pages;
use crate::ui::movie_select_pages;
use crate::ui::movie_version_pages;
use crate::ui::movie_wanted_pages;
use crate::ui::music_import_page;
use crate::ui::music_library_import_page;
use crate::ui::music_list_pages;
use crate::ui::music_naming_page;
use crate::ui::music_organize_page;
use crate::ui::music_pages;
use crate::ui::music_profile_pages;
use crate::ui::music_wanted_pages;
use crate::ui::naming_form;
use crate::ui::options_pages;
use crate::ui::other_pages;
use crate::ui::page_frame;
use crate::ui::profile_pages;
use crate::ui::provider_pages;
use crate::ui::recycle_bin_page;
use crate::ui::release_profile_pages;
use crate::ui::remote_path_pages;
use crate::ui::series_details_page;
use crate::ui::series_edit_page;
use crate::ui::series_filter_pages;
use crate::ui::series_index_page;
use crate::ui::series_organize_page;
use crate::ui::series_select_pages;
use crate::ui::series_version_pages;
use crate::ui::settings_pages;
use crate::ui::sign_in_pages;
use crate::ui::system_pages;
use crate::ui::tag_settings_page;
use crate::ui::ui_access;
use crate::ui::ui_state::UiState;
use crate::ui::wanted_pages;

/// Sidebar pages with their own handlers.
const BUILT: &[&str] = &[
    "/series",
    "/movies",
    "/movies/add",
    "/movies/import",
    "/movies/collections",
    "/movies/discover",
    "/settings/movies",
    "/music",
    "/music/add",
    "/music/libraryimport",
    "/music/import",
    "/settings/music",
    "/add/new",
    "/add/import",
    "/activity/queue",
    "/activity/history",
    "/activity/blocklist",
    "/activity/cleanup",
    "/wanted/missing",
    "/wanted/cutoffunmet",
    "/wanted/import",
    "/settings",
    "/settings/mediamanagement",
    "/settings/general",
    "/settings/indexers",
    "/settings/downloadclients",
    "/settings/connect",
    "/settings/importlists",
    "/settings/metadata",
    "/settings/tags",
    "/settings/profiles",
    "/settings/quality",
    "/settings/customformats",
    "/settings/import",
    "/settings/ui",
    "/system/status",
    "/system/tasks",
    "/system/backup",
    "/system/recyclebin",
    "/system/events",
    "/system/dryrun",
    "/calendar",
    "/system/logs/files",
];

/// The UI router. Its fallback is the UI's 404 page; the caller keeps
/// `/api` and `/ping` ahead of it.
pub fn router(ui: UiState) -> Router {
    let mut pages = Router::new()
        .route("/series", routing::get(series_index_page::show))
        .route(
            "/series/command",
            routing::post(series_index_page::run_command),
        )
        .route(
            "/series/columns",
            routing::post(series_index_page::set_columns),
        )
        .route(
            "/series/select",
            routing::get(series_select_pages::reopen).post(series_select_pages::choose),
        )
        .route(
            "/series/{slug}/versions",
            routing::post(series_version_pages::add),
        )
        .route(
            "/series/{slug}/versions/{id}",
            routing::post(series_version_pages::update),
        )
        .route(
            "/series/{slug}/versions/{id}/delete",
            routing::post(series_version_pages::delete),
        )
        .route(
            "/series/{slug}/versions/{id}/search",
            routing::get(interactive_search_page::show_series_version)
                .post(series_version_pages::search)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route(
            "/series/{slug}/versions/{id}/search/grab",
            routing::post(interactive_search_page::grab_series_version),
        )
        .route(
            "/movies/{slug}/versions",
            routing::post(movie_version_pages::add),
        )
        .route(
            "/movies/{slug}/versions/{id}",
            routing::post(movie_version_pages::update),
        )
        .route(
            "/movies/{slug}/versions/{id}/delete",
            routing::post(movie_version_pages::delete),
        )
        .route(
            "/movies/{slug}/versions/{id}/file/delete",
            routing::post(movie_version_pages::delete_file),
        )
        .route(
            "/movies/{slug}/versions/{id}/search",
            routing::get(interactive_search_page::show_movie_version)
                .post(movie_version_pages::search)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route(
            "/movies/{slug}/versions/{id}/search/grab",
            routing::post(interactive_search_page::grab_movie_version),
        )
        .route(
            "/movies/select",
            routing::get(movie_select_pages::reopen).post(movie_select_pages::choose),
        )
        .route(
            "/movies/select/apply",
            routing::get(movie_select_pages::reopen).post(movie_select_pages::apply),
        )
        .route(
            "/series/select/apply",
            routing::get(series_select_pages::reopen).post(series_select_pages::apply),
        )
        .route(
            "/series/filters",
            routing::get(series_filter_pages::series_list),
        )
        .route(
            "/series/filters/new",
            routing::get(series_filter_pages::series_new),
        )
        .route(
            "/series/filters/save",
            routing::post(series_filter_pages::series_save),
        )
        .route(
            "/series/filters/{id}",
            routing::get(series_filter_pages::series_edit),
        )
        .route(
            "/series/filters/{id}/delete",
            routing::post(series_filter_pages::series_delete),
        )
        .route(
            "/movies/filters",
            routing::get(series_filter_pages::movie_list),
        )
        .route(
            "/movies/filters/new",
            routing::get(series_filter_pages::movie_new),
        )
        .route(
            "/movies/filters/save",
            routing::post(series_filter_pages::movie_save),
        )
        .route(
            "/movies/filters/{id}",
            routing::get(series_filter_pages::movie_edit),
        )
        .route(
            "/movies/filters/{id}/delete",
            routing::post(series_filter_pages::movie_delete),
        )
        .route("/movies", routing::get(movie_pages::index))
        .route("/music", routing::get(music_pages::index))
        .route(
            "/music/add",
            routing::get(music_pages::show_add).post(music_pages::add),
        )
        .route("/music/add/album", routing::post(music_pages::add_album))
        .route(
            "/music/{mbid}/rename",
            routing::get(music_organize_page::show_rename).post(music_organize_page::rename),
        )
        .route(
            "/music/{mbid}/retag",
            routing::get(music_organize_page::show_retag).post(music_organize_page::retag),
        )
        .route("/music/album/{mbid}", routing::get(music_pages::album))
        .route(
            "/music/album/{mbid}/monitor",
            routing::post(music_pages::monitor_album_page),
        )
        .route(
            "/music/album/{mbid}/release",
            routing::post(music_pages::choose_release),
        )
        .route(
            "/music/album/{mbid}/search",
            routing::get(interactive_search_page::show_album)
                .post(music_pages::search_album)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route(
            "/music/album/{mbid}/search/grab",
            routing::post(interactive_search_page::grab_album),
        )
        .route(
            "/music/album/{mbid}/file/{file_id}/delete",
            routing::post(music_pages::delete_track_file),
        )
        .route("/music/{mbid}", routing::get(music_pages::details))
        .route("/music/{mbid}/monitor", routing::post(music_pages::monitor))
        .route("/music/{mbid}/refresh", routing::post(music_pages::refresh))
        .route("/music/{mbid}/search", routing::post(music_pages::search))
        .route(
            "/music/{mbid}/album/{id}/monitor",
            routing::post(music_pages::monitor_album),
        )
        .route(
            "/music/{mbid}/albums/monitor",
            routing::post(music_pages::monitor_album_type),
        )
        .route(
            "/music/{mbid}/edit",
            routing::get(music_pages::show_edit).post(music_pages::save_edit),
        )
        .route(
            "/music/{mbid}/delete",
            routing::get(music_pages::show_delete).post(music_pages::delete),
        )
        .route("/settings/music", routing::get(music_pages::settings))
        .route(
            "/settings/music/naming",
            routing::get(music_naming_page::page).post(music_naming_page::save),
        )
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
        .route(
            "/movies/collections",
            routing::get(movie_collection_page::page),
        )
        .route(
            "/movies/collections/refresh",
            routing::post(movie_collection_page::refresh),
        )
        .route(
            "/movies/collections/{id}/edit",
            routing::get(movie_collection_page::show_edit).post(movie_collection_page::save_edit),
        )
        .route(
            "/movies/discover",
            routing::get(movie_discover_page::page).post(movie_discover_page::submit),
        )
        .route(
            "/movies/import",
            routing::get(movie_import_page::page).post(movie_import_page::submit),
        )
        .route(
            "/music/import",
            routing::get(music_import_page::page).post(music_import_page::submit),
        )
        .route(
            "/music/libraryimport",
            routing::get(music_library_import_page::page).post(music_library_import_page::submit),
        )
        .route(
            "/movies/add",
            routing::get(movie_pages::show_add).post(movie_pages::add),
        )
        .route("/movies/{slug}", routing::get(movie_pages::details))
        .route(
            "/movies/{slug}/search",
            routing::get(interactive_search_page::show_movie)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route(
            "/movies/{slug}/search/grab",
            routing::post(interactive_search_page::grab_movie),
        )
        .route(
            "/movies/{slug}/search/blocklist",
            routing::post(interactive_search_page::blocklist_movie),
        )
        .route(
            "/movies/{slug}/monitor",
            routing::post(movie_pages::monitor),
        )
        .route(
            "/movies/{slug}/command",
            routing::post(movie_pages::command),
        )
        .route(
            "/movies/{slug}/file/{file_id}/delete",
            routing::post(movie_pages::delete_file),
        )
        .route(
            "/movies/{slug}/edit",
            routing::get(movie_pages::show_edit).post(movie_pages::save_edit),
        )
        .route(
            "/movies/{slug}/delete",
            routing::get(movie_pages::show_delete).post(movie_pages::delete),
        )
        .route("/settings/movies", routing::get(movie_pages::settings))
        .route(
            "/settings/movies/metadata",
            routing::post(movie_pages::save_metadata),
        )
        .route(
            "/settings/movies/naming",
            routing::get(movie_naming_page::page).post(movie_naming_page::save),
        )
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
            "/settings/movies/rootfolder",
            routing::post(movie_pages::add_root_folder),
        )
        .route(
            "/settings/movies/rootfolder/{id}/delete",
            routing::post(movie_pages::delete_root_folder),
        )
        .route("/series/{slug}", routing::get(series_details_page::show))
        .route(
            "/series/{slug}/search",
            routing::get(interactive_search_page::show)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route(
            "/series/{slug}/search/grab",
            routing::post(interactive_search_page::grab),
        )
        .route(
            "/series/{slug}/search/blocklist",
            routing::post(interactive_search_page::blocklist),
        )
        .route(
            "/series/{slug}/history",
            routing::get(episode_details_page::series_history),
        )
        .route(
            "/series/{slug}/episode/{id}",
            routing::get(episode_details_page::show),
        )
        .route(
            "/series/{slug}/episode/{id}/delete-file",
            routing::post(episode_details_page::delete_file),
        )
        .route(
            "/series/{slug}/monitor",
            routing::post(series_details_page::monitor_series),
        )
        .route(
            "/series/{slug}/season/{number}/monitor",
            routing::post(series_details_page::monitor_season),
        )
        .route(
            "/series/{slug}/episode/{id}/monitor",
            routing::post(series_details_page::monitor_episode),
        )
        .route(
            "/series/{slug}/command",
            routing::post(series_details_page::run_command),
        )
        .route(
            "/series/{slug}/organize",
            routing::get(series_organize_page::show).post(series_organize_page::rename),
        )
        .route(
            "/series/{slug}/edit",
            routing::get(series_edit_page::show_edit).post(series_edit_page::save_edit),
        )
        .route(
            "/series/{slug}/delete",
            routing::get(series_edit_page::show_delete).post(series_edit_page::delete),
        )
        .route("/activity/queue", routing::get(activity_pages::queue))
        .route(
            "/activity/queue/refresh",
            routing::post(activity_pages::refresh_queue),
        )
        .route(
            "/activity/queue/bulk",
            routing::post(activity_pages::bulk_queue),
        )
        .route(
            "/activity/queue/{id}/remove",
            routing::post(activity_pages::remove_from_queue),
        )
        .route(
            "/activity/queue/{id}/grab",
            routing::post(activity_pages::grab_from_queue),
        )
        .route("/activity/history", routing::get(activity_pages::history))
        .route(
            "/activity/history/{id}/failed",
            routing::post(activity_pages::mark_failed),
        )
        .route(
            "/activity/blocklist",
            routing::get(activity_pages::blocklist),
        )
        .route(
            "/activity/blocklist/bulk",
            routing::post(activity_pages::bulk_blocklist),
        )
        .route(
            "/activity/blocklist/clear",
            routing::post(activity_pages::clear_blocklist),
        )
        .route(
            "/activity/blocklist/{id}/remove",
            routing::post(activity_pages::remove_from_blocklist),
        )
        .route("/activity/cleanup", routing::get(cleanup_page::show))
        .route(
            "/activity/cleanup/confirm",
            routing::post(cleanup_page::confirm),
        )
        .route(
            "/activity/cleanup/remove",
            routing::post(cleanup_page::remove),
        )
        .route("/events", routing::get(live_events::stream))
        .route("/wanted/missing", routing::get(wanted_pages::missing))
        .route(
            "/wanted/cutoffunmet",
            routing::get(wanted_pages::cutoff_unmet),
        )
        .route("/wanted/search", routing::post(wanted_pages::search))
        .route("/wanted/selected", routing::post(wanted_pages::selected))
        .route(
            "/wanted/movies/missing",
            routing::get(movie_wanted_pages::missing),
        )
        .route(
            "/wanted/movies/cutoffunmet",
            routing::get(movie_wanted_pages::cutoff_unmet),
        )
        .route(
            "/wanted/movies/search",
            routing::post(movie_wanted_pages::search),
        )
        .route(
            "/wanted/movies/selected",
            routing::post(movie_wanted_pages::selected),
        )
        .route(
            "/wanted/music/missing",
            routing::get(music_wanted_pages::missing),
        )
        .route(
            "/wanted/music/cutoffunmet",
            routing::get(music_wanted_pages::cutoff_unmet),
        )
        .route(
            "/wanted/music/search",
            routing::post(music_wanted_pages::search),
        )
        .route(
            "/wanted/music/selected",
            routing::post(music_wanted_pages::selected),
        )
        .route(
            "/wanted/import",
            routing::get(manual_import_page::page).post(manual_import_page::submit),
        )
        .route("/settings", routing::get(settings_pages::index))
        .route(
            "/settings/indexers/options",
            routing::get(options_pages::indexer_options).post(options_pages::save_indexer_options),
        )
        .route(
            "/settings/downloadclients/options",
            routing::get(options_pages::download_client_options)
                .post(options_pages::save_download_client_options),
        )
        .route(
            "/settings/mediamanagement/options",
            routing::get(options_pages::media_management_options)
                .post(options_pages::save_media_management_options),
        )
        .route(
            "/settings/ui",
            routing::get(options_pages::ui_settings).post(options_pages::save_ui_settings),
        )
        .route(
            "/settings/mediamanagement",
            routing::get(settings_pages::media_management),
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
        .route("/system/events", routing::get(events_page::page))
        .route("/system/events/clear", routing::post(events_page::clear))
        .route("/system/dryrun", routing::get(dry_run_page::page))
        .route("/system/dryrun/clear", routing::post(dry_run_page::clear))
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
        .route("/settings/metadata", routing::get(provider_pages::metadata))
        .route(
            "/settings/metadata/save",
            routing::post(provider_pages::save_metadata),
        )
        .route(
            "/settings/metadata/{id}",
            routing::get(provider_pages::edit_metadata),
        )
        .route(
            "/settings/importlists",
            routing::get(provider_pages::import_lists),
        )
        .route(
            "/settings/movies/importlists",
            routing::get(provider_pages::movie_import_lists),
        )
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
        .route("/system/status", routing::get(system_pages::status))
        .route(
            "/system/health/dismiss",
            routing::post(system_pages::dismiss_health),
        )
        .route(
            "/system/health/{id}/restore",
            routing::post(system_pages::restore_health),
        )
        .route("/system/tasks", routing::get(system_pages::tasks))
        .route("/system/tasks/run", routing::post(system_pages::run))
        .route(
            "/system/tasks/pause",
            routing::post(system_pages::pause_tasks),
        )
        .route(
            "/system/tasks/resume",
            routing::post(system_pages::resume_tasks),
        )
        .route(
            "/system/tasks/cancel",
            routing::post(system_pages::cancel_queued),
        )
        .route("/system/backup", routing::get(backup_page::page))
        .route("/system/recyclebin", routing::get(recycle_bin_page::page))
        .route(
            "/system/recyclebin/restore",
            routing::post(recycle_bin_page::restore),
        )
        .route(
            "/system/recyclebin/delete",
            routing::post(recycle_bin_page::delete),
        )
        .route(
            "/system/recyclebin/empty",
            routing::post(recycle_bin_page::empty),
        )
        .route("/system/backup/run", routing::post(backup_page::run))
        .route(
            "/system/backup/{id}/delete",
            routing::post(backup_page::delete),
        )
        .route(
            "/system/backup/{id}/restore",
            routing::get(backup_page::confirm_restore).post(backup_page::restore),
        )
        .route(
            "/system/backup/upload",
            routing::post(backup_page::upload)
                .layer(axum::extract::DefaultBodyLimit::max(5_000_000_000)),
        )
        .route("/backup/{kind}/{name}", routing::get(backup_page::download))
        .route("/calendar", routing::get(calendar_page::calendar))
        .route(
            "/calendar/search",
            routing::post(calendar_page::search_missing),
        )
        .route("/system/logs/files", routing::get(system_pages::log_files))
        .route(
            "/system/logs/files/{name}",
            routing::get(system_pages::log_file),
        )
        .route(
            "/logfile/{name}",
            routing::get(system_pages::download_log_file),
        )
        .route("/settings/general", routing::get(settings_pages::general))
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
        .route(
            "/MediaCover/{series_id}/{filename}",
            routing::get(crate::api::media_cover_routes::cover),
        )
        .route(
            "/MediaCover/Movies/{movie_id}/{filename}",
            routing::get(crate::api::media_cover_routes::movie_cover),
        )
        .route(
            "/MediaCover/Artists/{artist_id}/{filename}",
            routing::get(crate::api::media_cover_routes::artist_cover),
        )
        .route(
            "/MediaCover/Albums/{album_id}/{filename}",
            routing::get(crate::api::media_cover_routes::album_cover),
        )
        .route(
            "/add/import",
            routing::get(add_import_page::page).post(add_import_page::submit),
        )
        .route(
            "/add/new",
            routing::get(add_series_page::show).post(add_series_page::add),
        )
        .route("/logout", routing::post(sign_in_pages::logout));
    // Sections share their path with their first child.
    let mut placeholders = std::collections::BTreeSet::new();
    for (_, path) in page_frame::nav_pages() {
        if !BUILT.contains(&path) && placeholders.insert(path) {
            pages = pages.route(path, routing::get(other_pages::not_built));
        }
    }
    let pages = pages
        .fallback(other_pages::not_found)
        .layer(middleware::from_fn_with_state(
            ui.clone(),
            ui_access::require_viewer,
        ));

    Router::new()
        .route(
            "/login",
            routing::get(sign_in_pages::show).post(sign_in_pages::submit),
        )
        .route("/static/{name}", routing::get(assets::serve))
        // A redirect only; the page it leads to checks the viewer.
        .route("/", routing::get(other_pages::home))
        .merge(pages)
        .layer(middleware::from_fn(ui_access::same_origin))
        .with_state(ui)
}
