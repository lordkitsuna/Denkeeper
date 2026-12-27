//! Writing the music's enabled metadata consumers' files (Lidarr's
//! `MetadataService`; D177) and keeping them in `music_extra_files` with
//! `kind = 'metadata'`, so an unchanged file isn't written again and the
//! files follow renames; with Lidarr's `ExistingMetadataImporter` for the
//! ones a scan finds. A file that can't be written is logged and left;
//! only database errors stop the work.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use denkeeper_db::metadata;
use denkeeper_db::music::{
    self, ArtistView, MusicExtraFile, NewMusicExtraFile, TrackFileRow, TrackFileSelection,
};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_profiles::Library;

use super::kodi::holds_kodi_tags;
use super::music_consumers::{
    ALBUM_IMAGE, ALBUM_METADATA, ARTIST_IMAGE, ARTIST_METADATA, MusicConsumer, NfoAlbum, NfoArtist,
    NfoTrack, TRACK_METADATA, find_music_metadata_file,
};
use super::writer::{Followed, follow_to_new_name, hash, move_unless_taken, write_file};
use crate::folders::Folders;
use crate::import::extra_files::extension_of;
use crate::music_import::music_extras::{is_lyric, recycle_music_extras};

/// The music's consumers with whether each is on.
async fn consumers(pool: &PgPool) -> Result<Vec<(MusicConsumer, bool)>, sqlx::Error> {
    Ok(metadata::metadata_consumers(pool, Library::Music)
        .await?
        .into_iter()
        .filter_map(|row| {
            MusicConsumer::from_settings(&row.definition.implementation, &row.definition.settings)
                .map(|consumer| (consumer, row.definition.enable))
        })
        .collect())
}

/// Everything the files are written from, read once.
struct Context {
    /// The enabled consumers.
    consumers: Vec<MusicConsumer>,
    artist: ArtistView,
    folder: PathBuf,
    nfo: NfoArtist,
    /// The artist's extra files of every kind: metadata rows to compare,
    /// other rows that may stand where a metadata file goes.
    extras: Vec<MusicExtraFile>,
    recycle_bin: String,
}

/// The context when a consumer is on and the artist and its folder are
/// there (Lidarr skips an artist whose folder is missing).
async fn load(pool: &PgPool, artist_id: i32) -> Result<Option<Context>, sqlx::Error> {
    let consumers: Vec<MusicConsumer> = consumers(pool)
        .await?
        .into_iter()
        .filter_map(|(consumer, enabled)| enabled.then_some(consumer))
        .collect();
    if consumers.is_empty() {
        return Ok(None);
    }
    let Some(artist) = music::artist_views(pool, Some(artist_id)).await?.pop() else {
        return Ok(None);
    };
    let folder = PathBuf::from(&artist.path);
    if !tokio::fs::try_exists(&folder).await.unwrap_or(false) {
        tracing::info!(
            artist_id,
            "artist folder does not exist, metadata not written"
        );
        return Ok(None);
    }
    let extras = music::music_extra_files(pool, Some(artist_id), &[]).await?;
    let recycle_bin = crate::media_settings::media_management(pool)
        .await?
        .recycle_bin;
    let nfo = NfoArtist {
        id: artist.id,
        name: artist.name.clone(),
        foreign_artist_id: artist.foreign_artist_id.clone(),
        rating: artist.rating,
        rating_votes: artist.rating_votes,
    };
    // Dry run (D178): planned, not written.
    if crate::dry_run::active() {
        crate::dry_run::plan_paths(
            pool,
            denkeeper_profiles::Library::Music,
            crate::dry_run::PlannedKind::WriteMetadata,
            &artist.name,
            &folder,
            std::path::Path::new(""),
        )
        .await;
        return Ok(None);
    }
    Ok(Some(Context {
        consumers,
        artist,
        folder,
        nfo,
        extras,
        recycle_bin,
    }))
}

fn is_consumers(extra: &MusicExtraFile, consumer: MusicConsumer, metadata_type: &str) -> bool {
    extra.kind == "metadata"
        && extra.consumer.as_deref() == Some(consumer.class())
        && extra.metadata_type.as_deref() == Some(metadata_type)
}

/// Lidarr's `CleanMetadataFileService.Clean`: metadata rows whose file is
/// gone are forgotten.
async fn clean(pool: &PgPool, context: &mut Context) -> Result<(), sqlx::Error> {
    let mut gone = Vec::new();
    for extra in context
        .extras
        .iter()
        .filter(|extra| extra.kind == "metadata")
    {
        if !tokio::fs::try_exists(context.folder.join(&extra.relative_path))
            .await
            .unwrap_or(true)
        {
            gone.push(extra.id);
        }
    }
    if !gone.is_empty() {
        music::delete_music_extra_files(pool, &gone).await?;
        context.extras.retain(|extra| !gone.contains(&extra.id));
    }
    Ok(())
}

fn relative_to(folder: &Path, path: &Path) -> String {
    path.strip_prefix(folder)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

/// The artist's track files by album, each album's folder (its first
/// file's, relative to the artist's) with them.
fn by_album<'a>(
    folder: &Path,
    files: &'a [TrackFileRow],
) -> BTreeMap<i32, (String, Vec<&'a TrackFileRow>)> {
    let mut albums: BTreeMap<i32, (String, Vec<&TrackFileRow>)> = BTreeMap::new();
    for file in files {
        let Some(album_id) = file.album_id else {
            continue;
        };
        albums
            .entry(album_id)
            .or_insert_with(|| {
                let parent = Path::new(&file.path).parent().unwrap_or(Path::new(""));
                (relative_to(folder, parent), Vec::new())
            })
            .1
            .push(file);
    }
    albums
}

/// Lidarr's `CreateAfterArtistScan`: the artist's metadata and images,
/// each album's in its folder, each track file's; the images from
/// `folders`' covers.
///
/// # Errors
/// The database's.
pub async fn write_artist(
    pool: &PgPool,
    folders: &Folders,
    artist_id: i32,
) -> Result<(), sqlx::Error> {
    let Some(mut context) = load(pool, artist_id).await? else {
        return Ok(());
    };
    clean(pool, &mut context).await?;
    let files = music::track_files(pool, &TrackFileSelection::Artist(artist_id)).await?;
    let albums = by_album(&context.folder, &files);
    for consumer in context.consumers.clone() {
        artist_metadata(pool, &mut context, consumer).await?;
        artist_images(pool, &mut context, folders.covers(), consumer).await?;
        for (album_id, (album_folder, album_files)) in &albums {
            album_files_of(
                pool,
                &mut context,
                folders.covers(),
                consumer,
                *album_id,
                album_folder,
            )
            .await?;
            for file in album_files {
                track_metadata(pool, &mut context, consumer, file, false).await?;
            }
        }
    }
    Ok(())
}

/// Lidarr's `CreateAfterMediaCoverUpdate`: the artist's images, after a
/// refresh kept new covers in `folders`.
///
/// # Errors
/// The database's.
pub async fn write_artist_images(
    pool: &PgPool,
    folders: &Folders,
    artist_id: i32,
) -> Result<(), sqlx::Error> {
    let Some(mut context) = load(pool, artist_id).await? else {
        return Ok(());
    };
    clean(pool, &mut context).await?;
    for consumer in context.consumers.clone() {
        artist_images(pool, &mut context, folders.covers(), consumer).await?;
    }
    Ok(())
}

/// After a track file's import: Lidarr's `CreateAfterTrackFolder` when
/// the import made the artist's folder (its metadata and images) or the
/// file's own (the album's), and `CreateAfterTrackImport`: the file's
/// track metadata, written whatever was there. The images come from
/// `folders`' covers.
///
/// # Errors
/// The database's.
pub async fn write_imported_track(
    pool: &PgPool,
    folders: &Folders,
    artist_id: i32,
    track_file_id: i32,
    made_artist_folder: bool,
    made_album_folder: bool,
) -> Result<(), sqlx::Error> {
    let Some(mut context) = load(pool, artist_id).await? else {
        return Ok(());
    };
    let Some(file) = music::track_files(pool, &TrackFileSelection::Ids(vec![track_file_id]))
        .await?
        .pop()
    else {
        return Ok(());
    };
    let album_folder = Path::new(&file.path)
        .parent()
        .map(|parent| relative_to(&context.folder, parent))
        .unwrap_or_default();
    for consumer in context.consumers.clone() {
        if made_artist_folder {
            artist_metadata(pool, &mut context, consumer).await?;
            artist_images(pool, &mut context, folders.covers(), consumer).await?;
        }
        if made_album_folder && let Some(album_id) = file.album_id {
            album_files_of(
                pool,
                &mut context,
                folders.covers(),
                consumer,
                album_id,
                &album_folder,
            )
            .await?;
        }
        track_metadata(pool, &mut context, consumer, &file, true).await?;
    }
    Ok(())
}

/// Lidarr's `MoveFilesAfterRename`, for every consumer on or off: an
/// album's metadata and images move into the folder of its files (each
/// distinct one, as Lidarr), a track file's metadata takes its new name.
/// A file whose new name is taken stays, logged. The number moved.
///
/// # Errors
/// The database's.
pub async fn move_music_metadata_after_rename(
    pool: &PgPool,
    artist_id: i32,
    artist_path: &Path,
) -> Result<usize, sqlx::Error> {
    if crate::dry_run::active() {
        return Ok(0);
    }
    let extras: Vec<MusicExtraFile> = music::music_extra_files(pool, Some(artist_id), &[])
        .await?
        .into_iter()
        .filter(|extra| extra.kind == "metadata")
        .collect();
    if extras.is_empty() {
        return Ok(0);
    }
    let files = music::track_files(pool, &TrackFileSelection::Artist(artist_id)).await?;
    let mut moves: Vec<(i32, String)> = Vec::new();
    let mut folders = HashSet::new();
    for (consumer, _) in consumers(pool).await? {
        let of = |extra: &&MusicExtraFile| extra.consumer.as_deref() == Some(consumer.class());
        for file in &files {
            let path = Path::new(&file.path);
            let folder = path.parent().unwrap_or(Path::new(""));
            if folders.insert((consumer.class(), folder.to_path_buf())) {
                for extra in extras.iter().filter(of).filter(|extra| {
                    extra.album_id.is_some()
                        && extra.album_id == file.album_id
                        && matches!(
                            extra.metadata_type.as_deref(),
                            Some(ALBUM_IMAGE | ALBUM_METADATA)
                        )
                }) {
                    let name = Path::new(&extra.relative_path)
                        .file_name()
                        .unwrap_or_default();
                    moves.push((extra.id, relative_to(artist_path, &folder.join(name))));
                }
            }
            for extra in extras.iter().filter(of).filter(|extra| {
                extra.track_file_id == Some(file.id)
                    && extra.metadata_type.as_deref() == Some(TRACK_METADATA)
            }) {
                let extension = extra.extension.trim_start_matches('.');
                moves.push((
                    extra.id,
                    relative_to(artist_path, &path.with_extension(extension)),
                ));
            }
        }
    }
    let mut moved = 0;
    for (id, target) in moves {
        let Some(extra) = extras.iter().find(|extra| extra.id == id) else {
            continue;
        };
        if extra.relative_path == target {
            continue;
        }
        let (from, to) = (
            artist_path.join(&extra.relative_path),
            artist_path.join(&target),
        );
        if let Err(error) = move_unless_taken(&from, &to).await {
            tracing::warn!(path = %from.display(), %error, "unable to move metadata file after rename");
            continue;
        }
        music::move_music_extra_file(pool, id, &target).await?;
        moved += 1;
    }
    Ok(moved)
}

/// Lidarr's `ExistingMetadataImporter`, after a scan: the files under
/// the artist's folder no row knows that a consumer claims. An album's
/// file needs the folder to hold one album's track files (Lidarr's
/// `GetLocalAlbum`); a track's `.xml` is never taken, as in Lidarr (its
/// tracks stay empty). Lyric files are left to the lyrics. The number
/// recorded.
///
/// # Errors
/// The database's.
pub async fn import_existing_music_metadata(
    pool: &PgPool,
    artist_id: i32,
    artist_path: &Path,
) -> Result<usize, sqlx::Error> {
    let known: HashSet<String> = music::music_extra_files(pool, Some(artist_id), &[])
        .await?
        .into_iter()
        .map(|extra| extra.relative_path)
        .collect();
    let files = music::track_files(pool, &TrackFileSelection::Artist(artist_id)).await?;
    let folder = artist_path.to_path_buf();
    let found = tokio::task::spawn_blocking(move || {
        if !folder.is_dir() {
            return Vec::new();
        }
        let on_disk = crate::import::media_files::list_non_audio_files(&folder).unwrap_or_default();
        on_disk
            .into_iter()
            .filter(|relative| !known.contains(relative))
            .filter(|relative| !is_lyric(&extension_of(Path::new(relative))))
            .filter_map(|relative| {
                let full = folder.join(&relative);
                let kodi_nfo = || {
                    std::fs::metadata(&full).is_ok_and(|meta| meta.len() <= 10 * 1024 * 1024)
                        && std::fs::read_to_string(&full).is_ok_and(|text| holds_kodi_tags(&text))
                };
                find_music_metadata_file(&full, kodi_nfo)
                    .map(|(consumer, kind)| (relative, consumer, kind))
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    let mut recorded = 0;
    for (relative, consumer, kind) in found {
        let full = artist_path.join(&relative);
        let album_id = match kind {
            ALBUM_IMAGE | ALBUM_METADATA => {
                let folder = full.parent().unwrap_or(Path::new(""));
                let mut albums: Vec<i32> = files
                    .iter()
                    .filter(|file| Path::new(&file.path).parent() == Some(folder))
                    .filter_map(|file| file.album_id)
                    .collect();
                albums.sort_unstable();
                albums.dedup();
                match albums.as_slice() {
                    [album] => Some(*album),
                    _ => continue,
                }
            }
            TRACK_METADATA => continue,
            _ => None,
        };
        NewMusicExtraFile {
            artist_id,
            album_id,
            track_file_id: None,
            kind: "metadata".to_owned(),
            extension: extension_of(Path::new(&relative)),
            relative_path: relative,
            consumer: Some(consumer.to_owned()),
            metadata_type: Some(kind.to_owned()),
            hash: None,
        }
        .upsert(pool)
        .await?;
        recorded += 1;
    }
    if recorded > 0 {
        tracing::info!(artist_id, recorded, "found existing metadata files");
    }
    Ok(recorded)
}

/// Lidarr's `GetMetadataFile`: the first row the test picks; the others
/// are duplicates, recycled and forgotten.
async fn existing(
    pool: &PgPool,
    context: &mut Context,
    test: impl Fn(&MusicExtraFile) -> bool,
) -> Result<Option<MusicExtraFile>, sqlx::Error> {
    let mut matching: Vec<MusicExtraFile> = context
        .extras
        .iter()
        .filter(|extra| test(extra))
        .cloned()
        .collect();
    if matching.is_empty() {
        return Ok(None);
    }
    let first = matching.remove(0);
    if !matching.is_empty() {
        let ids: Vec<i32> = matching.iter().map(|extra| extra.id).collect();
        let bin = context.recycle_bin.clone();
        crate::blocking::run("recycle music extras", move || {
            recycle_music_extras(&bin, &matching)
        })
        .await;
        music::delete_music_extra_files(pool, &ids).await?;
        context.extras.retain(|extra| !ids.contains(&extra.id));
    }
    Ok(Some(first))
}

/// Lidarr's `OtherExtraFileRenamer`: an other extra file imported with a
/// track standing where a metadata file goes is kept as `…-orig`,
/// recycling an older `-orig` first, never over a file no row knows there
/// (Lidarr's `MoveFile` refuses one). Whether the place is clear of it:
/// when it stays, nothing may be written there.
async fn move_other_aside(
    pool: &PgPool,
    context: &mut Context,
    relative_path: &str,
) -> Result<bool, sqlx::Error> {
    let Some(index) = context
        .extras
        .iter()
        .position(|extra| extra.kind == "other" && extra.relative_path == relative_path)
    else {
        return Ok(true);
    };
    let other = context.extras.swap_remove(index);
    let from = context.folder.join(relative_path);
    if !tokio::fs::try_exists(&from).await.unwrap_or(false) {
        return Ok(true);
    }
    let aside = format!("{relative_path}-orig");
    if let Some(older) = context
        .extras
        .iter()
        .position(|extra| extra.kind == "other" && extra.relative_path == aside)
    {
        let older = context.extras.swap_remove(older);
        let bin = context.recycle_bin.clone();
        let recycled = vec![older.clone()];
        crate::blocking::run("recycle music extras", move || {
            recycle_music_extras(&bin, &recycled)
        })
        .await;
        music::delete_music_extra_files(pool, &[older.id]).await?;
    }
    let to = context.folder.join(&aside);
    if let Err(error) = move_unless_taken(&from, &to).await {
        tracing::warn!(path = %from.display(), %error, "extra file not moved aside; metadata not written there");
        context.extras.push(other);
        return Ok(false);
    }
    music::move_music_extra_file(pool, other.id, &aside).await?;
    music::set_music_extra_file_extension(pool, other.id, &format!("{}-orig", other.extension))
        .await?;
    context.extras.push(MusicExtraFile {
        relative_path: aside,
        extension: format!("{}-orig", other.extension),
        ..other
    });
    Ok(true)
}

/// A metadata row to record.
fn row(
    context: &Context,
    consumer: MusicConsumer,
    metadata_type: &str,
    relative_path: &str,
    album_id: Option<i32>,
    track_file_id: Option<i32>,
    hash: Option<String>,
) -> NewMusicExtraFile {
    NewMusicExtraFile {
        artist_id: context.artist.id,
        album_id,
        track_file_id,
        kind: "metadata".to_owned(),
        relative_path: relative_path.to_owned(),
        extension: extension_of(Path::new(relative_path)),
        consumer: Some(consumer.class().to_owned()),
        metadata_type: Some(metadata_type.to_owned()),
        hash,
    }
}

/// Lidarr's `ProcessArtistMetadata` and `ProcessAlbumMetadata`: the
/// consumer's file written unless it is where it goes and says what it
/// would say. Lidarr only records the new place of an unchanged file
/// that should move, leaving the row on a file that isn't there, and
/// writes a changed one there over whatever is there; here the file is
/// moved there first and written, and while another file holds that name
/// it stays under its old one, with its row (D206).
async fn write_metadata(
    pool: &PgPool,
    context: &mut Context,
    consumer: MusicConsumer,
    metadata_type: &str,
    album_id: Option<i32>,
    (relative, contents): (String, String),
) -> Result<(), sqlx::Error> {
    let hash = hash(&contents);
    let found = existing(pool, context, |extra| {
        is_consumers(extra, consumer, metadata_type) && extra.album_id == album_id
    })
    .await?;
    if found.as_ref().is_some_and(|found| {
        found.relative_path == relative && found.hash.as_deref() == Some(hash.as_str())
    }) {
        return Ok(());
    }
    if !move_other_aside(pool, context, &relative).await? {
        return Ok(());
    }
    let full = context.folder.join(&relative);
    if let Some(found) = &found
        && found.relative_path != relative
        && follow_to_new_name(&context.folder.join(&found.relative_path), &full).await
            == Followed::Stayed
    {
        return Ok(());
    }
    if !write_file(&full, contents.as_bytes()).await {
        return Ok(());
    }
    if let Some(found) = found.filter(|found| found.relative_path != relative) {
        music::delete_music_extra_files(pool, &[found.id]).await?;
        context.extras.retain(|extra| extra.id != found.id);
    }
    row(
        context,
        consumer,
        metadata_type,
        &relative,
        album_id,
        None,
        Some(hash),
    )
    .upsert(pool)
    .await?;
    tracing::info!(file = %relative, consumer = consumer.class(), "music metadata written");
    Ok(())
}

async fn artist_metadata(
    pool: &PgPool,
    context: &mut Context,
    consumer: MusicConsumer,
) -> Result<(), sqlx::Error> {
    match consumer.artist_metadata(&context.nfo) {
        Some(file) => write_metadata(pool, context, consumer, ARTIST_METADATA, None, file).await,
        None => Ok(()),
    }
}

/// The album's metadata and images in `album_folder` (relative to the
/// artist's), the images from the covers kept under `covers`.
async fn album_files_of(
    pool: &PgPool,
    context: &mut Context,
    covers: &Path,
    consumer: MusicConsumer,
    album_id: i32,
    album_folder: &str,
) -> Result<(), sqlx::Error> {
    let Some(facts) = music::album_nfo_facts(pool, album_id).await? else {
        return Ok(());
    };
    let album = NfoAlbum {
        title: facts.title,
        foreign_album_id: facts.foreign_album_id,
        foreign_release_id: facts.foreign_release_id,
        release_date: facts.release_date,
        labels: facts.labels,
    };
    if let Some(file) = consumer.album_metadata(&album, album_folder) {
        write_metadata(
            pool,
            context,
            consumer,
            ALBUM_METADATA,
            Some(album_id),
            file,
        )
        .await?;
    }
    let kept = kept(
        crate::music_covers::album_root(covers),
        album_id,
        facts.images,
    )
    .await;
    let wanted = consumer.album_images(&kept_types(&kept), album_folder);
    write_images(
        pool,
        context,
        consumer,
        ALBUM_IMAGE,
        Some(album_id),
        &kept,
        wanted,
    )
    .await
}

/// Lidarr's `ProcessTrackMetadata`: the file's `.xml` moved to its current
/// name and written unless what it would say is what it says; while
/// another file holds that name it stays under its old one, with its row,
/// and nothing is written (D206). `fresh` (an import) compares with
/// nothing: Lidarr passes no existing files.
async fn track_metadata(
    pool: &PgPool,
    context: &mut Context,
    consumer: MusicConsumer,
    file: &TrackFileRow,
    fresh: bool,
) -> Result<(), sqlx::Error> {
    let tracks: Vec<NfoTrack> = music::track_nfo_rows(pool, &[file.id])
        .await?
        .into_iter()
        .map(|track| NfoTrack {
            title: track.title,
            track_number: track.track_number,
            absolute_track_number: track.absolute_track_number,
        })
        .collect();
    let track_relative = relative_to(&context.folder, Path::new(&file.path));
    let Some((relative, contents)) =
        consumer.track_metadata(&context.nfo, &tracks, &track_relative)
    else {
        return Ok(());
    };
    let full = context.folder.join(&relative);
    if !move_other_aside(pool, context, &relative).await? {
        return Ok(());
    }
    let found = if fresh {
        None
    } else {
        existing(pool, context, |extra| {
            is_consumers(extra, consumer, TRACK_METADATA) && extra.track_file_id == Some(file.id)
        })
        .await?
    };
    if let Some(found) = &found
        && found.relative_path != relative
        && follow_to_new_name(&context.folder.join(&found.relative_path), &full).await
            == Followed::Stayed
    {
        return Ok(());
    }
    let hash = hash(&contents);
    if found.as_ref().is_some_and(|found| {
        found.relative_path == relative && found.hash.as_deref() == Some(hash.as_str())
    }) {
        return Ok(());
    }
    if !write_file(&full, contents.as_bytes()).await {
        return Ok(());
    }
    if let Some(found) = found.filter(|found| found.relative_path != relative) {
        music::delete_music_extra_files(pool, &[found.id]).await?;
        context.extras.retain(|extra| extra.id != found.id);
    }
    row(
        context,
        consumer,
        TRACK_METADATA,
        &relative,
        file.album_id,
        Some(file.id),
        Some(hash),
    )
    .upsert(pool)
    .await?;
    tracing::info!(file = %relative, consumer = consumer.class(), "music metadata written");
    Ok(())
}

/// The kept covers under `covers/{id}`, by cover type.
async fn kept(covers: PathBuf, id: i32, images: serde_json::Value) -> Vec<(String, PathBuf)> {
    tokio::task::spawn_blocking(move || crate::music_covers::kept_images(&covers, id, &images))
        .await
        .unwrap_or_default()
}

/// Each kept cover's type and extension, as the consumers take them.
fn kept_types(kept: &[(String, PathBuf)]) -> Vec<(String, String)> {
    kept.iter()
        .map(|(cover_type, path)| (cover_type.clone(), extension_of(path)))
        .collect()
}

/// The artist's images, from the covers kept under `covers`.
async fn artist_images(
    pool: &PgPool,
    context: &mut Context,
    covers: &Path,
    consumer: MusicConsumer,
) -> Result<(), sqlx::Error> {
    let kept = kept(
        crate::music_covers::artist_root(covers),
        context.artist.id,
        context.artist.images.clone(),
    )
    .await;
    let folder_name = context
        .folder
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let wanted = consumer.artist_images(&kept_types(&kept), &folder_name);
    write_images(pool, context, consumer, ARTIST_IMAGE, None, &kept, wanted).await
}

/// Lidarr's `ProcessArtistImages` and `ProcessAlbumImages`: each image
/// copied from a kept cover when not there yet. Lidarr records an image
/// it couldn't copy too; here only one that is there gets a row.
async fn write_images(
    pool: &PgPool,
    context: &mut Context,
    consumer: MusicConsumer,
    metadata_type: &str,
    album_id: Option<i32>,
    kept: &[(String, PathBuf)],
    wanted: Vec<(String, String)>,
) -> Result<(), sqlx::Error> {
    for (relative, cover_type) in wanted {
        let full = context.folder.join(&relative);
        if tokio::fs::try_exists(&full).await.unwrap_or(true) {
            continue;
        }
        let Some((_, source)) = kept.iter().find(|(kind, _)| *kind == cover_type) else {
            continue;
        };
        if !move_other_aside(pool, context, &relative).await? {
            continue;
        }
        let found = existing(pool, context, |extra| {
            is_consumers(extra, consumer, metadata_type)
                && extra.album_id == album_id
                && extra.relative_path == relative
        })
        .await?;
        if let Some(parent) = full.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        if let Err(error) = tokio::fs::copy(source, &full).await {
            tracing::warn!(path = %full.display(), %error, "music image not copied");
            continue;
        }
        if found.is_none() {
            row(
                context,
                consumer,
                metadata_type,
                &relative,
                album_id,
                None,
                None,
            )
            .upsert(pool)
            .await?;
        }
        tracing::info!(file = %relative, consumer = consumer.class(), "music image written");
    }
    Ok(())
}
