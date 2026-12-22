//! Connections (upstream's notifications; migration 27).

mod connection;
mod health_state;
mod notice_data;
mod outbox;

pub use connection::{
    ConnectionDefinition, ConnectionRow, connection, connections, delete_connections,
    insert_connection, update_connection,
};
pub use health_state::{AnnouncedIssue, announced_issues, set_announced_issues};
pub use notice_data::{
    AlbumForNotice, ArtistForNotice, EpisodeForNotice, MovieForNotice, SeriesForNotice,
    TrackForNotice, albums_for_notice, artist_for_notice, episodes_for_notice, movie_for_notice,
    series_for_notice, tracks_for_notice,
};
pub use outbox::{
    DueDelivery, NewNotification, claim_due_deliveries, delivery_failed, delivery_sent,
    enqueue_notification, trim_notifications,
};
