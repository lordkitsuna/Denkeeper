//! The music list sync (D177): Lidarr's `FetchAndParseImportListService`
//! and `ImportListSyncService` over the music lists, run by
//! `ImportListSync` beside the shows' and the movies' lists.

use std::collections::HashSet;

use chrono::{Duration, Utc};
use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{self, CommandError};
use denkeeper_db::import_lists::ListStatus;
use denkeeper_db::music::{self, AlbumSelection, AlbumView, MusicImportListRow};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_importlists::{
    ImportListError, MusicImportList, MusicListItem, find_music_implementation,
};
use denkeeper_metadata::musicbrainz::mb_client::{MusicBrainzClient, MusicBrainzError};
use denkeeper_metadata::{search_albums_by, search_artists, series_albums};
use denkeeper_provider::SettingsFailure;
use serde_json::{Value, json};

use crate::command_queue::queued;
use crate::import_lists::list_fetch;
use crate::music_artists::{self, AlbumAddError, ArtistAddChoices, ArtistAddError, ArtistFolder};

/// What a sync found and added, for the command's message.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MusicSyncOutcome {
    pub found: usize,
    pub artists_added: usize,
    pub albums_added: usize,
}

fn database(error: sqlx::Error) -> CommandError {
    CommandError::new(format!("Database error: {error}"))
}

/// A MusicBrainz failure as a list's own, for its back-off.
fn list_error(error: MusicBrainzError) -> ImportListError {
    match error {
        MusicBrainzError::NotFound(_) => ImportListError::Status {
            status: 404,
            redirect: false,
        },
        MusicBrainzError::Status { status, .. } => ImportListError::Status {
            status,
            redirect: false,
        },
        MusicBrainzError::Request { source, .. } | MusicBrainzError::Setup(source) => {
            ImportListError::from(source)
        }
        MusicBrainzError::Decode { source, .. } => ImportListError::Parse(source.to_string()),
    }
}

/// A list's items: the list's own fetch, or a MusicBrainz series read
/// through the server's client.
async fn fetch_items(
    client: &MusicBrainzClient,
    row: &MusicImportListRow,
) -> Result<Vec<MusicListItem>, ImportListError> {
    let list = MusicImportList::new(&row.definition.implementation, &row.definition.settings)?;
    match list.musicbrainz_series() {
        Some(series) => Ok(series_albums(client, series)
            .await
            .map_err(list_error)?
            .into_iter()
            .map(|album| MusicListItem {
                artist: None,
                artist_mbid: None,
                album: Some(album.title),
                album_mbid: Some(album.foreign_album_id),
            })
            .collect()),
        None => list.fetch().await,
    }
}

/// Lidarr's `TestConnection` for a MusicBrainz Series list, the series
/// read through the server's client; `None` for the other lists.
pub(crate) async fn test_series(
    client: Option<&MusicBrainzClient>,
    list: &MusicImportList,
) -> Option<Vec<SettingsFailure>> {
    let series = list.musicbrainz_series()?;
    let failure = |message: &str| {
        vec![SettingsFailure::new(
            "",
            message.to_owned(),
            Value::Null,
            "",
        )]
    };
    let read = match client {
        Some(client) => series_albums(client, series)
            .await
            .map_err(|error| error.to_string()),
        None => Err("MusicBrainz isn't set up".to_owned()),
    };
    Some(match read {
        Ok(albums) if albums.is_empty() => {
            failure("No results were returned from your import list, please check your settings.")
        }
        Ok(_) => Vec::new(),
        Err(error) => {
            tracing::warn!(%error, "MusicBrainz series test failed");
            failure("Unable to connect to import list, check the log for more details")
        }
    })
}

/// Whether `Fetch()` asks the list now: not backing off (Lidarr's
/// enabled lists leave blocked ones out) and its minimum refresh interval
/// past since its last good fetch. A list synced alone is always asked.
fn is_due(row: &MusicImportListRow, status: Option<&ListStatus>, alone: bool) -> bool {
    let Some(status) = status else {
        return true;
    };
    if alone {
        return true;
    }
    let now = Utc::now();
    if !status.available(now) {
        return false;
    }
    let minutes = find_music_implementation(&row.definition.implementation)
        .map_or(0, |implementation| implementation.min_refresh_minutes);
    status
        .last_info_sync
        .is_none_or(|last| last + Duration::minutes(minutes) <= now)
}

/// A listed item with the list that gave it.
struct Listed {
    list: MusicImportListRow,
    item: MusicListItem,
}

/// An artist the sync adds, with Lidarr's `AddArtistOptions`.
struct NewArtist {
    list: MusicImportListRow,
    foreign_artist_id: String,
    name: String,
    /// Lidarr's `AlbumsToMonitor`: the listed ones when the list
    /// monitors specific albums.
    albums_to_monitor: Vec<String>,
}

/// An album a list names, to be added (Lidarr's `albumsToAdd`).
struct ListedAlbum {
    list: MusicImportListRow,
    foreign_album_id: String,
    foreign_artist_id: String,
    /// Lidarr's `SearchForNewAlbum`: the list searches and the artist
    /// was in the library already.
    search: bool,
}

/// Where a processed item's artist is.
enum ArtistFound {
    New(usize),
    Library,
}

fn present(text: Option<&String>) -> Option<&str> {
    text.map(String::as_str)
        .filter(|text| !text.trim().is_empty())
}

/// What one sync run has gathered.
struct Sync<'a> {
    pool: &'a PgPool,
    client: &'a MusicBrainzClient,
    excluded: HashSet<String>,
    artists: Vec<NewArtist>,
    albums: Vec<ListedAlbum>,
}

impl Sync<'_> {
    /// Lidarr's `MapAlbumReport`: the album found by its id or title
    /// (and artist); an album not found leaves the item as it was.
    async fn map_album(&self, item: &mut MusicListItem) {
        let term = match present(item.album_mbid.as_ref()) {
            Some(id) => format!("lidarr:{id}"),
            None => item.album.clone().unwrap_or_default(),
        };
        let found = match search_albums_by(self.client, &term, present(item.artist.as_ref())).await
        {
            Ok(found) => found,
            Err(error) => {
                tracing::warn!(%error, album = %term, "import list album lookup failed");
                return;
            }
        };
        let Some(hit) = found.into_iter().next() else {
            return;
        };
        item.album_mbid = Some(hit.album.foreign_album_id);
        item.album = Some(hit.album.title);
        if let Some(artist) = hit.artist {
            item.artist.get_or_insert(artist.name);
            item.artist_mbid.get_or_insert(artist.foreign_artist_id);
        }
    }

    /// Lidarr's `MapArtistReport`: the first artist MusicBrainz finds
    /// by the name.
    async fn map_artist(&self, item: &mut MusicListItem) {
        let name = item.artist.clone().unwrap_or_default();
        match search_artists(self.client, &name).await {
            Ok(found) => {
                let first = found.into_iter().next();
                item.artist_mbid = first
                    .as_ref()
                    .map(|artist| artist.foreign_artist_id.clone());
                item.artist = first.map(|artist| artist.name);
            }
            Err(error) => {
                tracing::warn!(%error, artist = %name, "import list artist lookup failed");
            }
        }
    }

    /// Lidarr's `ProcessAlbumReport`.
    async fn album_report(&mut self, listed: &Listed) -> Result<(), sqlx::Error> {
        let (Some(album_id), Some(artist_id)) = (
            present(listed.item.album_mbid.as_ref()),
            present(listed.item.artist_mbid.as_ref()),
        ) else {
            return Ok(());
        };
        if self.excluded.contains(album_id) || self.excluded.contains(artist_id) {
            tracing::debug!(album = album_id, "import list album rejected: excluded");
            return Ok(());
        }
        let existing = music::album_views(
            self.pool,
            &AlbumSelection {
                foreign_album_id: Some(album_id.to_owned()),
                ..AlbumSelection::default()
            },
        )
        .await?;
        if let Some(album) = existing.first() {
            return self.existing_album(&listed.list, album).await;
        }
        if self
            .albums
            .iter()
            .any(|album| album.foreign_album_id == album_id)
        {
            return Ok(());
        }
        let list = &listed.list.definition;
        let search = match self.artist_report(listed).await? {
            Some(ArtistFound::New(index)) => {
                if list.should_monitor == "specificAlbum" {
                    self.artists[index]
                        .albums_to_monitor
                        .push(album_id.to_owned());
                }
                false
            }
            Some(ArtistFound::Library) => list.should_search,
            // Lidarr's add of an album without an artist fails.
            None => return Ok(()),
        };
        self.albums.push(ListedAlbum {
            list: listed.list.clone(),
            foreign_album_id: album_id.to_owned(),
            foreign_artist_id: artist_id.to_owned(),
            search,
        });
        Ok(())
    }

    /// Lidarr's `ProcessAlbumReportForExistingAlbum`.
    async fn existing_album(
        &self,
        list: &MusicImportListRow,
        album: &AlbumView,
    ) -> Result<(), sqlx::Error> {
        let list = &list.definition;
        if !list.should_monitor_existing || list.should_monitor == "none" {
            return Ok(());
        }
        let Some(artist) = music::artist_views(self.pool, Some(album.artist_id))
            .await?
            .into_iter()
            .next()
        else {
            return Ok(());
        };
        let entire = list.should_monitor == "entireArtist";
        let mut search = (!artist.monitored || !album.monitored).then(|| {
            if entire {
                queued(
                    command_names::MISSING_ALBUM_SEARCH,
                    json!({"artistId": artist.id}),
                )
            } else {
                queued(command_names::ALBUM_SEARCH, json!({"albumIds": [album.id]}))
            }
        });
        if !album.monitored {
            music::set_albums_monitored(self.pool, &[album.id], true).await?;
        }
        if !artist.monitored {
            music_artists::set_album_monitored_status(
                self.pool,
                &artist,
                None,
                true,
                &artist.monitor_new_items,
            )
            .await?;
        }
        if entire {
            let albums = music::album_views(
                self.pool,
                &AlbumSelection {
                    artist_id: Some(artist.id),
                    ..AlbumSelection::default()
                },
            )
            .await?;
            if albums.iter().any(|album| !album.monitored) {
                let ids: Vec<i32> = albums.iter().map(|album| album.id).collect();
                music::set_albums_monitored(self.pool, &ids, true).await?;
                search = Some(queued(
                    command_names::MISSING_ALBUM_SEARCH,
                    json!({"artistId": artist.id}),
                ));
            }
        }
        if let Some(search) = search.filter(|_| list.should_search) {
            commands::push(self.pool, &search).await?;
        }
        Ok(())
    }

    /// Lidarr's `ProcessArtistReport`: `None` when the item names no
    /// artist or an excluded one.
    async fn artist_report(&mut self, listed: &Listed) -> Result<Option<ArtistFound>, sqlx::Error> {
        let Some(foreign) = present(listed.item.artist_mbid.as_ref()) else {
            return Ok(None);
        };
        if self.excluded.contains(foreign) {
            tracing::debug!(artist = foreign, "import list artist rejected: excluded");
            return Ok(None);
        }
        if let Some(index) = self
            .artists
            .iter()
            .position(|artist| artist.foreign_artist_id == foreign)
        {
            return Ok(Some(ArtistFound::New(index)));
        }
        if let Some(id) = music::artist_id_by_foreign(self.pool, foreign).await? {
            self.existing_artist(&listed.list, id).await?;
            return Ok(Some(ArtistFound::Library));
        }
        self.artists.push(NewArtist {
            list: listed.list.clone(),
            foreign_artist_id: foreign.to_owned(),
            name: listed.item.artist.clone().unwrap_or_default(),
            albums_to_monitor: Vec::new(),
        });
        Ok(Some(ArtistFound::New(self.artists.len() - 1)))
    }

    /// Lidarr's `ProcessArtistReportForExistingArtist`.
    async fn existing_artist(&self, list: &MusicImportListRow, id: i32) -> Result<(), sqlx::Error> {
        let list = &list.definition;
        if !list.should_monitor_existing {
            return Ok(());
        }
        let Some(artist) = music::artist_views(self.pool, Some(id))
            .await?
            .into_iter()
            .next()
        else {
            return Ok(());
        };
        if artist.monitored {
            return Ok(());
        }
        music_artists::set_album_monitored_status(
            self.pool,
            &artist,
            None,
            true,
            &artist.monitor_new_items,
        )
        .await?;
        if list.should_search {
            commands::push(
                self.pool,
                &queued(
                    command_names::MISSING_ALBUM_SEARCH,
                    json!({"artistId": artist.id}),
                ),
            )
            .await?;
        }
        Ok(())
    }

    /// Lidarr's `AddArtists(artists, false, true)`: errors are logged and
    /// the artist left out. The number added (each has its refresh
    /// queued).
    async fn add_artists(&self) -> Result<usize, sqlx::Error> {
        let mut added = 0;
        for artist in &self.artists {
            let list = &artist.list.definition;
            let monitored = list.should_monitor != "none";
            let choices = ArtistAddChoices {
                folder: ArtistFolder::Root(list.root_folder_path.clone()),
                monitored,
                monitor_new_items: list.monitor_new_items.clone(),
                quality_profile_id: list.quality_profile_id,
                metadata_profile_id: list.metadata_profile_id,
                tags: list.tags.clone(),
                add_options: Some(json!({
                    "monitor": if monitored { "all" } else { "none" },
                    "monitored": monitored,
                    "albumsToMonitor": artist.albums_to_monitor,
                    "searchForMissingAlbums": list.should_search,
                })),
            };
            let refresh = queued(command_names::REFRESH_ARTIST, Value::Null);
            match music_artists::add_artist(
                self.pool,
                self.client,
                &artist.foreign_artist_id,
                &choices,
                refresh,
            )
            .await
            {
                Ok(_) => added += 1,
                Err(ArtistAddError::Database(error)) => return Err(error),
                Err(ArtistAddError::Exists) => {}
                Err(error) => tracing::warn!(
                    %error,
                    artist = %artist.name,
                    id = %artist.foreign_artist_id,
                    "import list artist not added"
                ),
            }
        }
        Ok(added)
    }
}

impl Sync<'_> {
    /// Lidarr's `AddAlbums(albums, false, true)`: each album stored as
    /// added by hand under its artist, whatever the artist's metadata
    /// profile (an album whose artist couldn't be added is left out);
    /// errors are logged. The number added, and Lidarr's refresh after
    /// the adds queued for the artists that were in the library (those
    /// added have theirs).
    async fn add_albums(&self) -> Result<usize, sqlx::Error> {
        let mut added = 0;
        let mut refresh = Vec::new();
        for album in &self.albums {
            let Some(artist_id) =
                music::artist_id_by_foreign(self.pool, &album.foreign_artist_id).await?
            else {
                continue;
            };
            let Some(artist) = music::artist_views(self.pool, Some(artist_id)).await?.pop() else {
                continue;
            };
            if music::album_id_by_foreign(self.pool, &album.foreign_album_id)
                .await?
                .is_some()
            {
                continue;
            }
            let found = match music_artists::lookup_album(self.client, &album.foreign_album_id)
                .await
            {
                Ok(found) => found,
                Err(AlbumAddError::Database(error)) => return Err(error),
                Err(error) => {
                    tracing::warn!(%error, album = %album.foreign_album_id, "import list album not added");
                    continue;
                }
            };
            let monitored = album.list.definition.should_monitor != "none";
            music_artists::store_added_album(
                self.pool,
                &found,
                &artist,
                monitored,
                true,
                album.search,
            )
            .await?;
            added += 1;
            if !self
                .artists
                .iter()
                .any(|new| new.foreign_artist_id == album.foreign_artist_id)
            {
                refresh.push(artist.id);
            }
        }
        refresh.sort_unstable();
        refresh.dedup();
        if !refresh.is_empty() {
            commands::push(
                self.pool,
                &queued(
                    command_names::REFRESH_ARTIST,
                    json!({"artistIds": refresh, "isNewArtist": true}),
                ),
            )
            .await?;
        }
        Ok(added)
    }
}

/// `ImportListSync` for the music lists: the one `definition_id` names
/// (fetched now, if automatic add is on), or every list with automatic
/// add that is due. `None` when there is none.
///
/// # Errors
/// The database's.
pub async fn sync_music_lists(
    pool: &PgPool,
    client: &MusicBrainzClient,
    definition_id: Option<i32>,
) -> Result<Option<MusicSyncOutcome>, CommandError> {
    let lists = music::music_import_lists(pool).await.map_err(database)?;
    let chosen: Vec<&MusicImportListRow> = lists
        .iter()
        .filter(|row| row.definition.enable_automatic_add)
        .filter(|row| definition_id.is_none_or(|id| row.id == id))
        .collect();
    if chosen.is_empty() {
        return Ok(None);
    }
    let statuses = music::music_list_statuses(pool).await.map_err(database)?;
    let mut listed: Vec<Listed> = Vec::new();
    for row in chosen {
        let status = statuses
            .iter()
            .find(|status| status.import_list_id == row.id);
        if !is_due(row, status, definition_id.is_some()) {
            continue;
        }
        match fetch_items(client, row).await {
            Ok(items) => {
                tracing::debug!(list = %row.definition.name, count = items.len(), "music import list fetched");
                music::record_music_list_synced(pool, row.id)
                    .await
                    .map_err(database)?;
                listed.extend(items.into_iter().map(|item| Listed {
                    list: row.clone(),
                    item,
                }));
            }
            Err(error) => {
                tracing::warn!(list = %row.definition.name, %error, "Error during Import List Sync");
                music::record_music_list_failure(pool, row.id, list_fetch::failure(&error))
                    .await
                    .map_err(database)?;
            }
        }
    }
    // Lidarr's `DistinctBy` over every list's items.
    let mut seen = HashSet::new();
    listed.retain(|listed| {
        let item = &listed.item;
        seen.insert((
            item.artist.clone(),
            item.album.clone(),
            item.artist_mbid.clone(),
            item.album_mbid.clone(),
        ))
    });
    let found = listed.len();
    let mut sync = Sync {
        pool,
        client,
        excluded: music::music_exclusions(pool)
            .await
            .map_err(database)?
            .into_iter()
            .map(|exclusion| exclusion.foreign_id)
            .collect(),
        artists: Vec::new(),
        albums: Vec::new(),
    };
    for mut listed in listed {
        let item = &mut listed.item;
        if present(item.album.as_ref()).is_some() || present(item.album_mbid.as_ref()).is_some() {
            if present(item.album_mbid.as_ref()).is_none()
                || present(item.artist_mbid.as_ref()).is_none()
            {
                sync.map_album(item).await;
            }
            sync.album_report(&listed).await.map_err(database)?;
        } else if present(item.artist.as_ref()).is_some()
            || present(item.artist_mbid.as_ref()).is_some()
        {
            if present(item.artist_mbid.as_ref()).is_none() {
                sync.map_artist(item).await;
            }
            sync.artist_report(&listed).await.map_err(database)?;
        }
    }
    let artists_added = sync.add_artists().await.map_err(database)?;
    let albums_added = sync.add_albums().await.map_err(database)?;
    Ok(Some(MusicSyncOutcome {
        found,
        artists_added,
        albums_added,
    }))
}
