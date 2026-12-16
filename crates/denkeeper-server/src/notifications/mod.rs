//! Notifications (D37): building a [`denkeeper_notifications::Notice`] where an
//! event happens, queuing it in the outbox, and the loop that delivers it.

pub mod delivery;
pub mod health_announce;
pub mod manual_interaction;
pub mod notice_builder;
