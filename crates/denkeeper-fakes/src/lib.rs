//! Fake outside services for tests (dev-only, never published): each
//! answers on a local port and records what it was asked, so no test
//! reaches a real TMDB, MusicBrainz, download client, indexer or webhook.

pub mod indexer;
pub mod music_brainz;
pub mod tmdb;
pub mod transmission;
pub mod webhook;
