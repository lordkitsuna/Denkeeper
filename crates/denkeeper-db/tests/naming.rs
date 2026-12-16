//! The naming settings against a real PostgreSQL 19.
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-db --features db-tests
#![cfg(feature = "db-tests")]
#![allow(clippy::unwrap_used)]

use denkeeper_db::naming_settings;
use denkeeper_organizer::{ColonReplacement, MultiEpisodeStyle, NamingConfig};
use sqlx::PgPool;

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_seed_is_upstreams_default_and_saves_round_trip(pool: PgPool) {
    let config = naming_settings::naming_config(&pool).await.unwrap();
    assert_eq!(config, NamingConfig::default());
    let changed = NamingConfig {
        rename_episodes: true,
        colon_replacement: ColonReplacement::Custom,
        custom_colon_replacement: " ".to_owned(),
        multi_episode_style: MultiEpisodeStyle::Repeat,
        ..NamingConfig::default()
    };
    naming_settings::save_naming_config(&pool, &changed)
        .await
        .unwrap();
    assert_eq!(
        naming_settings::naming_config(&pool).await.unwrap(),
        changed
    );
}
