//! Connections (upstream's notifications, `/api/v5/connection`): each
//! implementation's settings fields and validator, the test message, and
//! sending a payload.

mod connection;
mod discord;
mod events;
mod http;
mod implementation;
mod webhook;

pub use connection::{Connection, ConnectionError};
pub use events::{Event, Supports};
pub use implementation::{Implementation, find_implementation, implementations};
