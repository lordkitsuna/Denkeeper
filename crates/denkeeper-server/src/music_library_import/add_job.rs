//! `AddMusicFolders` (D196, 22h): adds the artists the user confirmed on
//! Music > Library Import, one after another, each from MusicBrainz with
//! its music root folder's defaults as Lidarr's `EnsureArtistAdded`
//! (`ImportApprovedTracks`) sets them, and with its folder, as it is on
//! disk, as its path. Adding queues the artist's refresh, whose folder
//! scan links the files already there. Folders are claimed one by one,
//! so a restart goes on from those still queued.

use std::sync::Arc;

use denkeeper_db::commands::{self, Command, CommandError, HandlerResult, NewCommand, Registry};
use denkeeper_db::music::{self, MusicRootFolderSettings, QueuedFolder};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use serde_json::{Value, json};

use crate::disk;
use crate::music_artists::{self, ArtistAddChoices, ArtistAddError, ArtistFolder};
use crate::music_library_import::folder_identity;

/// The command's name; its body is empty.
pub const COMMAND: &str = "AddMusicFolders";

#[must_use]
pub fn command_body() -> Value {
    json!({})
}

/// `AddMusicFolders`, to queue.
#[must_use]
pub fn queued() -> NewCommand {
    crate::movie_collections::queued(COMMAND, command_body())
}

/// Registers `AddMusicFolders`: long running, so exclusive commands wait.
pub fn register(
    registry: &mut Registry,
    pool: PgPool,
    musicbrainz: Option<Arc<MusicBrainzClient>>,
) {
    let flags = commands::CommandFlags {
        is_long_running: true,
        ..commands::CommandFlags::default()
    };
    registry.register(COMMAND, flags, move |command| {
        let pool = pool.clone();
        let musicbrainz = musicbrainz.clone();
        async move { handle(&pool, musicbrainz.as_deref(), &command).await }
    });
}

async fn handle(
    pool: &PgPool,
    client: Option<&MusicBrainzClient>,
    _command: &Command,
) -> HandlerResult {
    let Some(client) = client else {
        return Err(CommandError::new(
            "Adding artists needs MusicBrainz, whose client couldn't be set up".to_owned(),
        ));
    };
    let summary = add_queued(pool, client).await.map_err(|error| {
        CommandError::new(format!("Adding the confirmed artists stopped: {error}"))
    })?;
    Ok(Some(summary))
}

/// Queues `AddMusicFolders` when folders are still queued or were being
/// added: at start, for those a stop interrupted. Whether it did.
///
/// # Errors
/// The database's.
pub async fn resume(pool: &PgPool) -> Result<bool, sqlx::Error> {
    if !music::music_folders_queued(pool).await? {
        return Ok(false);
    }
    commands::push(pool, &queued()).await?;
    Ok(true)
}

/// Adds every queued folder's artist, one after another; each ends added
/// or failed with why. A summary for the command's message.
///
/// # Errors
/// The database's; the folder it was on is queued again by the next run.
pub async fn add_queued(pool: &PgPool, client: &MusicBrainzClient) -> Result<String, sqlx::Error> {
    music::requeue_adding_music_folders(pool).await?;
    let mut added = 0;
    let mut failed = 0;
    while let Some(folder) = music::claim_queued_music_folder(pool).await? {
        match add_folder(pool, client, &folder).await? {
            Ok((artist_id, line)) => {
                music::finish_music_folder_add(pool, folder.id, Some(artist_id), &line).await?;
                added += 1;
            }
            Err(reason) => {
                tracing::warn!(folder = %folder.path, %reason, "music library import: artist not added");
                music::finish_music_folder_add(pool, folder.id, None, &reason).await?;
                failed += 1;
            }
        }
    }
    tracing::info!(
        added,
        failed,
        "music library import: confirmed artists added"
    );
    Ok(match failed {
        0 => format!("Added {added} artists from their folders"),
        _ => format!(
            "Added {added} artists from their folders; {failed} failed (Music > Library Import says why)"
        ),
    })
}

/// Lidarr's `EnsureArtistAdded` settings from the root folder, with
/// `path` (the folder as it is) as the artist's: monitored unless the
/// root folder monitors no albums, nothing searched for.
#[must_use]
pub fn add_choices(settings: &MusicRootFolderSettings, path: &str) -> ArtistAddChoices {
    let monitored = settings.default_monitor_option != "none";
    ArtistAddChoices {
        folder: ArtistFolder::Path(path.to_owned()),
        monitored,
        monitor_new_items: settings.default_new_item_monitor_option.clone(),
        quality_profile_id: settings.default_quality_profile_id,
        metadata_profile_id: settings.default_metadata_profile_id,
        tags: settings.default_tags.clone(),
        add_options: Some(json!({
            "monitor": settings.default_monitor_option,
            "monitored": monitored,
            "searchForMissingAlbums": false,
        })),
    }
}

/// Adds one folder's artist: its id and what the page says, or why it
/// wasn't added (the folder taken or gone meanwhile, the artist in the
/// library already, MusicBrainz failing).
///
/// # Errors
/// The database's.
async fn add_folder(
    pool: &PgPool,
    client: &MusicBrainzClient,
    folder: &QueuedFolder,
) -> Result<Result<(i32, String), String>, sqlx::Error> {
    let name = folder_identity::candidates_of(&folder.candidates)
        .into_iter()
        .find(|candidate| candidate.foreign_artist_id == folder.chosen)
        .map_or_else(|| folder.chosen.clone(), |candidate| candidate.name);
    let Some(root) = music::music_root_folder(pool, folder.root_folder_id).await? else {
        return Ok(Err("Its music root folder is gone".to_owned()));
    };
    let roots = music_artists::all_root_paths(pool).await?;
    let taken = music_artists::artist_paths(pool).await?;
    if let Some((_, message)) =
        music_artists::artist_path_failure(&folder.path, &roots, &taken, None)
    {
        return Ok(Err(message));
    }
    let path = folder.path.clone();
    let on_disk = tokio::task::spawn_blocking(move || disk::folder_exists(&path))
        .await
        .unwrap_or(false);
    if !on_disk {
        return Ok(Err(format!("{} is no longer on disk", folder.path)));
    }
    let choices = add_choices(&root.settings, &folder.path);
    let refresh = crate::movie_collections::queued("RefreshArtist", Value::Null);
    match music_artists::add_artist(pool, client, &folder.chosen, &choices, refresh).await {
        Ok(id) => Ok(Ok((
            id,
            format!("Added as {name}; its albums and files come with its refresh"),
        ))),
        Err(ArtistAddError::Database(error)) => Err(error),
        Err(ArtistAddError::Exists) => Ok(Err(format!(
            "{name} is already in the library under another folder"
        ))),
        Err(error) => Ok(Err(error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artists_come_with_the_root_folders_defaults_and_their_folder() {
        let settings = MusicRootFolderSettings {
            name: "Music".to_owned(),
            default_metadata_profile_id: 2,
            default_quality_profile_id: 3,
            default_monitor_option: "first".to_owned(),
            default_new_item_monitor_option: "new".to_owned(),
            default_tags: vec![7],
        };
        let choices = add_choices(&settings, "/music/Made Up Band");
        assert_eq!(
            choices.folder,
            ArtistFolder::Path("/music/Made Up Band".to_owned()),
            "the folder as it is"
        );
        assert!(choices.monitored, "monitored unless none");
        assert_eq!(
            (
                choices.quality_profile_id,
                choices.metadata_profile_id,
                choices.monitor_new_items.as_str(),
                choices.tags.as_slice()
            ),
            (3, 2, "new", [7].as_slice()),
            "the root folder's profiles, new-album monitoring and tags"
        );
        assert_eq!(
            choices.add_options,
            Some(json!({"monitor": "first", "monitored": true, "searchForMissingAlbums": false})),
            "Lidarr's add options: nothing searched"
        );
        let none = MusicRootFolderSettings {
            default_monitor_option: "none".to_owned(),
            ..settings
        };
        assert!(!add_choices(&none, "/music/x").monitored, "monitoring none");
    }
}
