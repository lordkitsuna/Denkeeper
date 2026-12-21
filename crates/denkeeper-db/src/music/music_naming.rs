//! Lidarr's naming settings (its `NamingConfigRepository`; D177): one
//! row, seeded with Lidarr's defaults by the migrations.

use denkeeper_organizer::ColonReplacement;
use denkeeper_organizer::track_file_name_builder::MusicNamingConfig;
use sqlx::PgExecutor;

/// The settings.
pub async fn music_naming_config(
    executor: impl PgExecutor<'_>,
) -> Result<MusicNamingConfig, sqlx::Error> {
    let row = sqlx::query!(
        r#"
        SELECT rename_tracks, replace_illegal_characters, colon_replacement_format,
               standard_track_format, multi_disc_track_format, artist_folder_format
        FROM music_naming_config WHERE id = 1
        "#
    )
    .fetch_one(executor)
    .await?;
    Ok(MusicNamingConfig {
        rename_tracks: row.rename_tracks,
        replace_illegal_characters: row.replace_illegal_characters,
        colon_replacement: ColonReplacement::from_number(row.colon_replacement_format.into())
            .unwrap_or_default(),
        standard_track_format: row.standard_track_format,
        multi_disc_track_format: row.multi_disc_track_format,
        artist_folder_format: row.artist_folder_format,
    })
}

/// Replaces the settings. Lidarr has no custom colon replacement: it is
/// stored as Smart.
pub async fn save_music_naming_config(
    executor: impl PgExecutor<'_>,
    config: &MusicNamingConfig,
) -> Result<(), sqlx::Error> {
    let colon = match config.colon_replacement {
        ColonReplacement::Custom => ColonReplacement::Smart,
        other => other,
    };
    sqlx::query!(
        r#"
        UPDATE music_naming_config
        SET rename_tracks = $1, replace_illegal_characters = $2, colon_replacement_format = $3,
            standard_track_format = $4, multi_disc_track_format = $5, artist_folder_format = $6
        WHERE id = 1
        "#,
        config.rename_tracks,
        config.replace_illegal_characters,
        colon.number(),
        config.standard_track_format,
        config.multi_disc_track_format,
        config.artist_folder_format,
    )
    .execute(executor)
    .await?;
    Ok(())
}
