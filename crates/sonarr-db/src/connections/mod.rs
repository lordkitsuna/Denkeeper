//! Connections (upstream's notifications; migration 27).

mod connection;

pub use connection::{
    ConnectionDefinition, ConnectionRow, connection, connections, delete_connections,
    insert_connection, update_connection,
};
