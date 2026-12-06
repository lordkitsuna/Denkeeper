//! [`AppState`]: what the router's handlers need.

use std::sync::Arc;

use crate::api::ApiState;
use crate::ping::HealthCheck;

#[derive(Clone)]
pub struct AppState {
    /// What `/ping` checks (the database, in production).
    pub health: Arc<dyn HealthCheck>,
    pub api: ApiState,
}
