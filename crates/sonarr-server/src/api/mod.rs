//! `/api`: Sonarr API v5 routes (docs/DECISIONS.md D2, D11, D12).

mod api_error;
mod api_info;
mod api_key;
mod api_state;
mod command_routes;
mod download_client_routes;
mod episode_routes;
mod parse_routes;
mod query;
mod queue_routes;
mod root_folder_routes;
mod router;
mod series_add;
mod series_edit;
mod series_routes;

pub use api_state::ApiState;
pub use router::router;
