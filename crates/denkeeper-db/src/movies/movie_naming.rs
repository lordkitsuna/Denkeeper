//! Radarr's naming settings (its `NamingConfigRepository`; D141): one row,
//! seeded with Radarr's defaults by the migration.

use denkeeper_organizer::ColonReplacement;
use denkeeper_organizer::movie_file_name_builder::MovieNamingConfig;
use sqlx::PgExecutor;

/// The settings.
pub async fn movie_naming_config(
    executor: impl PgExecutor<'_>,
) -> Result<MovieNamingConfig, sqlx::Error> {
    let row = sqlx::query!(
        r#"
        SELECT rename_movies, replace_illegal_characters, colon_replacement_format,
               standard_movie_format, movie_folder_format
        FROM movie_naming_config WHERE id = 1
        "#
    )
    .fetch_one(executor)
    .await?;
    Ok(MovieNamingConfig {
        rename_movies: row.rename_movies,
        replace_illegal_characters: row.replace_illegal_characters,
        colon_replacement: ColonReplacement::from_number(row.colon_replacement_format.into())
            .unwrap_or_default(),
        standard_movie_format: row.standard_movie_format,
        movie_folder_format: row.movie_folder_format,
    })
}

/// Replaces the settings. Radarr has no custom colon replacement: it is
/// stored as Smart.
pub async fn save_movie_naming_config(
    executor: impl PgExecutor<'_>,
    config: &MovieNamingConfig,
) -> Result<(), sqlx::Error> {
    let colon = match config.colon_replacement {
        ColonReplacement::Custom => ColonReplacement::Smart,
        other => other,
    };
    sqlx::query!(
        r#"
        UPDATE movie_naming_config
        SET rename_movies = $1, replace_illegal_characters = $2, colon_replacement_format = $3,
            standard_movie_format = $4, movie_folder_format = $5
        WHERE id = 1
        "#,
        config.rename_movies,
        config.replace_illegal_characters,
        colon.number(),
        config.standard_movie_format,
        config.movie_folder_format,
    )
    .execute(executor)
    .await?;
    Ok(())
}
