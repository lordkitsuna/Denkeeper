//! `ResetMusicLibrary` (D217), Denkeeper's own command, queued by System >
//! Library Reset: a manual backup first, then the music library's records
//! cleared in one transaction (`music::reset_music_library`), so Music >
//! Library Import can list every album on disk again. No file is moved,
//! deleted or recycled, and no `ArtistDelete` notice goes out; the
//! downloads stay in their clients. The music import lists with
//! automatic add on are paused in the same transaction, until the user
//! turns them back on from Library Import. Exclusive, so it waits for running
//! commands (a refresh, Library Import's jobs, the download poll) and
//! nothing starts beside it.

use chrono::Local;
use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{
    Command, CommandError, CommandFlags, HandlerResult, NewCommand, Priority, Trigger,
};
use denkeeper_db::music::{self, MusicResetError};
use denkeeper_db::sqlx::{self, PgPool};
use serde_json::{Value, json};

use crate::backup::{self, BackupKind, Retention, Sources};

/// What the user types to confirm, and what the command's body carries:
/// a client queuing the command by its name alone resets nothing.
pub const CONFIRMATION: &str = "RESET MUSIC";

/// Runs alone, holding the disk lock, so no import, move or Library
/// Import add runs beside it.
pub(crate) const FLAGS: CommandFlags = CommandFlags {
    requires_disk_access: true,
    is_exclusive: true,
    is_long_running: false,
};

/// Why dry run mode refuses a reset: its backup can't be written.
pub const DRY_RUN_REFUSED: &str =
    "Dry run mode can't write the backup a library reset takes first, so nothing was reset";

#[must_use]
pub fn command_body() -> Value {
    json!({ "confirmation": CONFIRMATION })
}

/// `ResetMusicLibrary`, to queue, as the user asked for it.
#[must_use]
pub fn queued() -> NewCommand {
    NewCommand {
        name: command_names::RESET_MUSIC_LIBRARY.to_owned(),
        body: command_body(),
        priority: Priority::Normal,
        trigger: Trigger::Manual,
        flags: FLAGS,
        send_updates_to_client: true,
        update_scheduled_task: false,
        client_user_agent: None,
        max_attempts: 2,
        suppress_messages: false,
    }
}

fn database(error: sqlx::Error) -> CommandError {
    CommandError::new(format!("Database error: {error}"))
}

/// The command: refused unless its body carries [`CONFIRMATION`]; then
/// [`reset_music_library`] with the running server's backup sources.
///
/// # Errors
/// As [`reset_music_library`].
pub async fn run(pool: &PgPool, command: &Command) -> HandlerResult {
    if command.body["confirmation"].as_str() != Some(CONFIRMATION) {
        return Err(CommandError::new(format!(
            "A music library reset needs \"confirmation\": \"{CONFIRMATION}\"; nothing was reset"
        )));
    }
    reset_music_library(pool, Sources::running()).await
}

/// Takes a manual backup of `sources`, then clears the music library's
/// records. Nothing is reset in dry run mode, while Music > Library
/// Import is adding albums, or when the backup fails (a database dump
/// asked for and not made counts as failed); the message says why. The
/// message names the backup and what went; one info event records it.
///
/// # Errors
/// The refusals above; the database's.
pub async fn reset_music_library(pool: &PgPool, sources: Sources) -> HandlerResult {
    if crate::dry_run::active() {
        return Err(CommandError::new(DRY_RUN_REFUSED.to_owned()));
    }
    // Asked before the backup too, so a refusal leaves none behind; the
    // reset's transaction asks again.
    if music::any_folder_albums_to_add(pool)
        .await
        .map_err(database)?
    {
        return Err(CommandError::new(
            MusicResetError::LibraryImportAdding.to_string(),
        ));
    }
    let backup = take_backup(pool, sources).await?;
    let mut transaction = pool.begin().await.map_err(database)?;
    let removed =
        music::reset_music_library(&mut transaction)
            .await
            .map_err(|error| match error {
                MusicResetError::Database(error) => database(error),
                refused => CommandError::new(refused.to_string()),
            })?;
    // The lists would add the artists back and search for their albums
    // before Library Import lists them: off until the user turns them on.
    let paused_lists = music::pause_music_import_lists_for_reset(&mut transaction)
        .await
        .map_err(database)?;
    transaction.commit().await.map_err(database)?;
    tracing::info!(
        artists = removed.artists,
        albums = removed.albums,
        track_files = removed.track_files,
        extra_files = removed.extra_files,
        metadata_files = removed.metadata_files,
        history = removed.history,
        folder_albums = removed.folder_albums,
        linked_downloads = removed.linked_downloads,
        paused_lists,
        %backup,
        "music library reset: records removed, files on disk kept"
    );
    let mut message = format!(
        "Music library reset: {} artists, {} albums and {} track files removed, files on disk kept; backup {backup} written first",
        removed.artists, removed.albums, removed.track_files
    );
    if paused_lists > 0 {
        message = format!(
            "{message}. {paused_lists} music import lists paused; Music > Library Import turns them back on"
        );
    }
    Ok(Some(message))
}

/// A manual backup in the backup folder the settings name; its file
/// name. Fails when it isn't written, or when it was to hold the
/// database and doesn't.
async fn take_backup(pool: &PgPool, sources: Sources) -> Result<String, CommandError> {
    let refused =
        |why: String| CommandError::new(format!("Backup failed, nothing was reset: {why}"));
    let settings = backup::settings(pool).await.map_err(database)?;
    let root = backup::root_folder(settings.backup_folder.as_deref());
    let dumping = sources.dump.is_some();
    // Manual backups never age out, so the retention isn't read.
    let created = tokio::task::spawn_blocking(move || {
        backup::create_with(
            &root,
            BackupKind::Manual,
            Retention::Unknown,
            Local::now(),
            &sources,
        )
    })
    .await
    .map_err(|error| refused(error.to_string()))?
    .map_err(|error| refused(error.to_string()))?;
    if dumping && let Some(failure) = created.dump_failure {
        return Err(refused(format!(
            "the backup has no database dump ({failure})"
        )));
    }
    Ok(created
        .path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default())
}
