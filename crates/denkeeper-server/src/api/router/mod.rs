//! The `/api` routes and their API key check: one file per API, one
//! function per area in each.

mod app;
mod provider_router;
mod v1;
mod v3;
mod v5;

pub use app::router;
