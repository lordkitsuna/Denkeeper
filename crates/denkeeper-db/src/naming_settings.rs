//! The naming settings (upstream's `NamingConfigRepository`; D42): one
//! row, seeded with upstream's defaults by the migration.

use denkeeper_organizer::{ColonReplacement, MultiEpisodeStyle, NamingConfig};
use sqlx::PgExecutor;

struct Row {
    rename_episodes: bool,
    replace_illegal_characters: bool,
    colon_replacement_format: i32,
    custom_colon_replacement_format: String,
    multi_episode_style: i32,
    standard_episode_format: String,
    daily_episode_format: String,
    anime_episode_format: String,
    series_folder_format: String,
    season_folder_format: String,
    specials_folder_format: String,
}

/// The settings.
pub async fn naming_config(executor: impl PgExecutor<'_>) -> Result<NamingConfig, sqlx::Error> {
    let row = sqlx::query_as!(
        Row,
        r#"
        SELECT rename_episodes, replace_illegal_characters, colon_replacement_format,
               custom_colon_replacement_format, multi_episode_style, standard_episode_format,
               daily_episode_format, anime_episode_format, series_folder_format,
               season_folder_format, specials_folder_format
        FROM naming_config WHERE id = 1
        "#
    )
    .fetch_one(executor)
    .await?;
    Ok(NamingConfig {
        rename_episodes: row.rename_episodes,
        replace_illegal_characters: row.replace_illegal_characters,
        colon_replacement: ColonReplacement::from_number(row.colon_replacement_format.into())
            .unwrap_or_default(),
        custom_colon_replacement: row.custom_colon_replacement_format,
        multi_episode_style: MultiEpisodeStyle::from_number(row.multi_episode_style.into())
            .unwrap_or_default(),
        standard_episode_format: row.standard_episode_format,
        daily_episode_format: row.daily_episode_format,
        anime_episode_format: row.anime_episode_format,
        series_folder_format: row.series_folder_format,
        season_folder_format: row.season_folder_format,
        specials_folder_format: row.specials_folder_format,
    })
}

/// Replaces the settings.
pub async fn save_naming_config(
    executor: impl PgExecutor<'_>,
    config: &NamingConfig,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        UPDATE naming_config
        SET rename_episodes = $1, replace_illegal_characters = $2, colon_replacement_format = $3,
            custom_colon_replacement_format = $4, multi_episode_style = $5,
            standard_episode_format = $6, daily_episode_format = $7, anime_episode_format = $8,
            series_folder_format = $9, season_folder_format = $10, specials_folder_format = $11
        WHERE id = 1
        "#,
        config.rename_episodes,
        config.replace_illegal_characters,
        config.colon_replacement.number(),
        config.custom_colon_replacement,
        config.multi_episode_style.number(),
        config.standard_episode_format,
        config.daily_episode_format,
        config.anime_episode_format,
        config.series_folder_format,
        config.season_folder_format,
        config.specials_folder_format,
    )
    .execute(executor)
    .await?;
    Ok(())
}
