//! `/api`: Sonarr API v5 routes (docs/DECISIONS.md D2, D11, D12).

mod api_error;
mod api_info;
mod api_key;
mod api_state;
mod blocklist_routes;
mod calendar_routes;
mod command_routes;
mod connection_provider;
mod custom_format_routes;
mod delay_profile_routes;
mod download_client_provider;
mod episode_routes;
mod format_scores;
pub mod health_routes;
mod history_routes;
mod indexer_provider;
mod log_routes;
mod parse_routes;
mod provider_routes;
mod quality_routes;
mod query;
mod queue_routes;
mod release_profile_routes;
mod release_routes;
mod remote_path_mapping_routes;
mod root_folder_routes;
mod router;
mod series_add;
mod series_edit;
mod series_routes;
pub mod system_routes;
mod tag_routes;
pub(crate) mod wanted_routes;

pub use api_state::ApiState;
pub use router::router;
pub use series_routes::series_resources;
