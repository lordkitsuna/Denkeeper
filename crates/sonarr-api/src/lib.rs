//! Sonarr API v5 resources and JSON conventions (docs/DECISIONS.md D2, D12).

mod api_info_resource;
pub mod case_insensitive;
mod command_resource;
mod error_model;
mod spec;
mod validation_failure;

pub use api_info_resource::ApiInfoResource;
pub use command_resource::{
    CommandRequest, CommandRequestError, CommandResource, sort_for_listing,
};
pub use error_model::ErrorModel;
pub use spec::OPENAPI_V5;
pub use validation_failure::{Severity, ValidationFailure};
