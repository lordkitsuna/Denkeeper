//! Sonarr API v5 resources and JSON conventions (docs/DECISIONS.md D2, D12).

mod api_info_resource;
mod auto_tagging_resource;
mod backup_resource;
mod blocklist_resource;
pub mod case_insensitive;
mod client_settings_resource;
mod command_resource;
mod custom_filter_resource;
mod custom_format_resource;
mod delay_profile_resource;
mod episode_file_resource;
mod episode_request;
mod episode_resource;
mod error_model;
mod filesystem_resource;
mod general_settings_resource;
mod health_resource;
mod history_resource;
mod import_list_exclusion_resource;
mod import_list_settings_resource;
mod language_resource;
mod log_file_resource;
mod manual_import_resource;
mod media_management_settings_resource;
mod movie_file_resource;
mod movie_history_resource;
mod movie_manual_import_resource;
mod movie_queue_resource;
mod movie_release_resource;
mod movie_resource;
mod naming_settings_resource;
mod paging_resource;
mod parse_resource;
mod provider_resource;
mod quality_profile_resource;
mod queue_resource;
mod release_profile_resource;
mod release_resource;
mod remote_path_mapping_resource;
mod rename_episode_resource;
mod root_folder_resource;
mod series_request;
mod series_resource;
mod spec;
mod system_resource;
mod tag_resource;
mod ui_settings_resource;
mod validation_failure;

pub use api_info_resource::ApiInfoResource;
pub use auto_tagging_resource::{
    AutoTaggingRequest, AutoTaggingResource, AutoTaggingSpecificationSchema,
};
pub use backup_resource::{BackupResource, BackupRestoreErrorResource, BackupRestoreResource};
pub use blocklist_resource::{BlocklistBulkResource, BlocklistResource};
pub use client_settings_resource::{
    DownloadClientSettingsResource, IndexerConfigResource, IndexerSettingsResource,
};
pub use command_resource::{
    CommandRequest, CommandRequestError, CommandResource, sort_for_listing, split_camel_case,
};
pub use custom_filter_resource::{CustomFilterRequest, CustomFilterResource, MAX_FILTER_ROWS};
pub use custom_format_resource::{
    CustomFormatBulkResource, CustomFormatRequest, CustomFormatResource,
    CustomFormatSpecificationSchema, FieldInput, SpecificationInput,
};
pub use delay_profile_resource::{DelayProfileRequest, DelayProfileResource};
pub use episode_file_resource::{EpisodeFileListResource, EpisodeFileRequest, EpisodeFileResource};
pub use episode_request::{EpisodesMonitoredRequest, MonitoredRequest};
pub use episode_resource::EpisodeResource;
pub use error_model::ErrorModel;
pub use filesystem_resource::{
    DiskSpaceResource, FileSystemEntityType, FileSystemMediaFileResource, FileSystemModel,
    FileSystemResult, FileSystemTypeResource,
};
pub use general_settings_resource::GeneralSettingsResource;
pub use health_resource::HealthResource;
pub use history_resource::{HistoryResource, history_event_type};
pub use import_list_exclusion_resource::{
    ImportListExclusionBulkResource, ImportListExclusionResource, MovieExclusionResource,
};
pub use import_list_settings_resource::ImportListSettingsResource;
pub use language_resource::LanguageResource;
pub use log_file_resource::{LogFileResource, LogResource};
pub use manual_import_resource::{
    ImportRejectionResource, ManualImportReprocessRequest, ManualImportResource,
};
pub use media_management_settings_resource::MediaManagementSettingsResource;
pub use movie_file_resource::{
    MovieExtraFileResource, MovieFileListResource, MovieFileRequest, MovieFileResource,
    MovieNamingConfigResource, MovieNamingExampleResource, RenameMovieResource,
};
pub use movie_history_resource::{
    MovieBlocklistResource, MovieHistoryResource, movie_history_event_type,
};
pub use movie_manual_import_resource::{
    MovieImportRejectionResource, MovieManualImportReprocessResource, MovieManualImportResource,
};
pub use movie_queue_resource::MovieQueueResource;
pub use movie_release_resource::MovieReleaseResource;
pub use movie_resource::{
    AddMovieOptions, AlternativeTitleResource, CollectionMovieResource, CollectionResource,
    CreditResource, ImportListMoviesResource, MovieCollectionResource,
    MovieImportListConfigResource, MovieMetadataConfigResource, MovieRequest, MovieResource,
    MovieStatisticsResource, parse_minimum_availability,
};
pub use naming_settings_resource::{NamingExampleResource, NamingSettingsResource};
pub use paging_resource::PagingResource;
pub use parse_resource::{ParseResource, ParsedEpisodeInfoResource, SeriesTitleInfoResource};
pub use provider_resource::{
    FieldRequest, FieldResource, ProviderBulkRequest, ProviderRequest, ProviderResource,
    ProviderTestAllResult, SelectOptionResource,
};
pub use quality_profile_resource::{
    ProfileFormatItemResource, QualityDefinitionResource, QualityProfileQualityItemResource,
    QualityProfileResource, QualityResource,
};
pub use queue_resource::{
    QueueResource, QueueSeasonResource, QueueStatusResource, StatusMessageResource, time_span,
};
pub use release_profile_resource::{
    MovieReleaseProfileRequest, MovieReleaseProfileResource, ReleaseProfileRequest,
    ReleaseProfileResource, parse_terms,
};
pub use release_resource::{
    DownloadRejectionResource, OverrideReleaseResource, ReleaseDecisionResource,
    ReleaseEpisodeResource, ReleaseGrabResource, ReleaseHistoryResource, ReleaseInfoResource,
    ReleaseParsedInfoResource, ReleasePushResource, ReleaseResource, SearchInfoResource,
};
pub use remote_path_mapping_resource::RemotePathMappingResource;
pub use rename_episode_resource::RenameEpisodeResource;
pub use root_folder_resource::{RootFolderRequest, RootFolderResource, UnmappedFolder};
pub use series_request::{
    AddOptionsRequest, MonitoringOptionsRequest, SeasonPassRequest, SeasonPassSeriesRequest,
    SeasonRequest, SeriesRequest, parse_monitor, parse_new_item_monitor, parse_series_type,
};
pub use series_resource::{
    SeasonResource, SeasonStatisticsResource, SeasonTypeResource, SeriesResource,
    SeriesStatisticsResource, at_midnight, poster_url, series_status, series_type,
};
pub use spec::{OPENAPI_LIDARR_V1, OPENAPI_RADARR_V3, OPENAPI_SONARR_V3, OPENAPI_V5};
pub use system_resource::{
    SystemResource, SystemRestartResource, SystemShutdownResource, TaskResource,
};
pub use tag_resource::{TagDetailsResource, TagRequest, TagResource};
pub use ui_settings_resource::UiSettingsResource;
pub use validation_failure::{Severity, ValidationFailure};
