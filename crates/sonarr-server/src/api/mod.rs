//! `/api`: Sonarr API v5 routes (docs/DECISIONS.md D2, D11, D12).

mod api_error;
mod api_info;
mod api_key;
mod api_state;
mod command_routes;
mod router;

pub use api_state::ApiState;
pub use router::router;
