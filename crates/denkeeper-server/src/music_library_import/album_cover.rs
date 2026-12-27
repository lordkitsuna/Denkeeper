//! An added album's cover (D198, steps 23b and 23c): kept where album
//! covers are kept (`MediaCover/Albums/{id}/`, as `music_covers`), so the
//! pages show it and tag writing embeds it, from the Cover Art Archive or
//! the album folder's own front image; and a copy beside the album's
//! files, for media servers. Covers under `MediaCover` aren't kept in dry
//! run mode (D178); the copy beside the files is planned.

use std::fs;
use std::path::{Path, PathBuf};

use denkeeper_db::music;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_metadata::cover_art::{self, CoverArtClient};
use denkeeper_profiles::Library;
use serde_json::{Value, json};

use crate::dry_run::{self, PlannedKind};
use crate::folders::Folders;
use crate::music_covers;

/// The file `music_covers` notes each kept image's address in.
const SOURCES: &str = "sources.json";

/// The album's kept cover file under the covers' `root` and its name
/// (`cover.jpg`, `cover.png`).
fn kept_cover(root: &Path, album_id: i32) -> Option<PathBuf> {
    let folder = music_covers::album_root(root).join(album_id.to_string());
    ["cover.jpg", "cover.png"]
        .into_iter()
        .map(|name| folder.join(name))
        .find(|path| {
            fs::metadata(path).is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
        })
}

/// Blocking: writes `bytes` as the album's kept cover `name` under the
/// covers' `root`, with its address noted as `music_covers` notes it, so
/// a refresh doesn't fetch it again.
fn write_kept(
    root: &Path,
    album_id: i32,
    name: &str,
    remote: &str,
    bytes: &[u8],
) -> std::io::Result<()> {
    let folder = music_covers::album_root(root).join(album_id.to_string());
    fs::create_dir_all(&folder)?;
    crate::media_cover::write_atomically(&folder.join(name), bytes)?;
    let sources_path = folder.join(SOURCES);
    let mut sources: serde_json::Map<String, Value> = fs::read(&sources_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    sources.insert(name.to_owned(), Value::String(remote.to_owned()));
    fs::write(sources_path, Value::Object(sources).to_string())
}

/// The album's images with `remote` as its cover, other images kept.
fn with_cover(images: &Value, remote: &str) -> Value {
    let mut kept: Vec<Value> = images
        .as_array()
        .into_iter()
        .flatten()
        .filter(|image| image["coverType"] != "cover")
        .cloned()
        .collect();
    kept.push(json!({"coverType": "cover", "remoteUrl": remote}));
    Value::Array(kept)
}

/// The album's stored images.
async fn album_images(pool: &PgPool, album_id: i32) -> Result<Value, sqlx::Error> {
    let albums = music::album_views(
        pool,
        &music::AlbumSelection {
            album_ids: Some(vec![album_id]),
            ..music::AlbumSelection::default()
        },
    )
    .await?;
    Ok(albums
        .into_iter()
        .next()
        .map_or_else(|| json!([]), |album| album.images))
}

/// Keeps a cover for the album when it has none: the Cover Art
/// Archive's front for a MusicBrainz album (`foreign_album_id`, with
/// `covers`), else `front` (the folder's own image). The album's images
/// are set to name it, so the pages and tag writing find it. Whether a
/// cover is kept afterwards. Failures are logged; the album stands
/// without a cover.
///
/// # Errors
/// The database's.
pub async fn keep_album_cover(
    pool: &PgPool,
    folders: &Folders,
    album_id: i32,
    foreign_album_id: Option<&str>,
    covers: Option<&CoverArtClient>,
    front: Option<&Path>,
) -> Result<bool, sqlx::Error> {
    if dry_run::active() {
        return Ok(false);
    }
    let root = folders.covers().to_path_buf();
    let present = tokio::task::spawn_blocking(move || kept_cover(&root, album_id).is_some())
        .await
        .unwrap_or(false);
    if present {
        return Ok(true);
    }
    if let (Some(foreign), Some(covers)) = (foreign_album_id, covers) {
        match covers.album_cover(foreign).await {
            Ok(Some(bytes)) => {
                let remote = cover_art::album_cover_url(foreign);
                if keep(folders, album_id, "cover.jpg", remote.clone(), bytes).await {
                    let images = with_cover(&album_images(pool, album_id).await?, &remote);
                    music::set_album_images(pool, album_id, &images).await?;
                    return Ok(true);
                }
            }
            Ok(None) => tracing::debug!(album = foreign, "the Cover Art Archive has no front"),
            Err(error) => tracing::warn!(album = foreign, %error, "album cover not fetched"),
        }
    }
    let Some(front) = front else {
        return Ok(false);
    };
    let source = front.to_path_buf();
    let Ok(Ok(bytes)) = tokio::task::spawn_blocking(move || fs::read(source)).await else {
        tracing::warn!(image = %front.display(), "the folder's front image can't be read");
        return Ok(false);
    };
    let png = front
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("png"));
    let name = if png { "cover.png" } else { "cover.jpg" };
    // The address keeps the image's extension, which names the kept file
    // as `music_covers` reads it.
    let remote = format!("file://{}", front.display());
    if !keep(folders, album_id, name, remote.clone(), bytes).await {
        return Ok(false);
    }
    let images = with_cover(&album_images(pool, album_id).await?, &remote);
    music::set_album_images(pool, album_id, &images).await?;
    Ok(true)
}

async fn keep(
    folders: &Folders,
    album_id: i32,
    name: &'static str,
    remote: String,
    bytes: Vec<u8>,
) -> bool {
    let root = folders.covers().to_path_buf();
    let written =
        tokio::task::spawn_blocking(move || write_kept(&root, album_id, name, &remote, &bytes))
            .await
            .unwrap_or_else(|error| Err(std::io::Error::other(error)));
    if let Err(error) = written {
        tracing::warn!(album_id, %error, "album cover not kept");
        return false;
    }
    true
}

/// Whether the folder has a cover a media server reads: `cover.*` or
/// `folder.*`.
fn has_folder_cover(folder: &Path) -> bool {
    fs::read_dir(folder).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let stem = Path::new(&name)
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            (stem == "cover" || stem == "folder") && super::folder_files::is_image(&name)
        })
    })
}

/// Leaves the album's kept cover in `folder` as `cover.jpg` (`cover.png`
/// for a PNG) unless it has a `cover.*` or `folder.*` already; in dry
/// run mode it is planned. Whether one was written.
pub async fn leave_folder_cover(
    pool: &PgPool,
    folders: &Folders,
    subject: &str,
    folder: &Path,
    album_id: i32,
) -> bool {
    let target = folder.to_path_buf();
    let root = folders.covers().to_path_buf();
    let found = tokio::task::spawn_blocking(move || {
        if has_folder_cover(&target) {
            None
        } else {
            kept_cover(&root, album_id)
        }
    })
    .await
    .ok()
    .flatten();
    let Some(cover) = found else {
        return false;
    };
    let name = cover
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "cover.jpg".to_owned());
    let destination = folder.join(name);
    if dry_run::active() {
        dry_run::plan_paths(
            pool,
            Library::Music,
            PlannedKind::WriteMetadata,
            subject,
            &cover,
            &destination,
        )
        .await;
        return false;
    }
    let target = destination.clone();
    let copied = tokio::task::spawn_blocking(move || {
        dry_run::writes_allowed().and_then(|()| fs::copy(&cover, &target).map(|_| ()))
    })
    .await
    .unwrap_or_else(|error| Err(std::io::Error::other(error)));
    match copied {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(path = %destination.display(), %error, "album folder cover not written");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_cover_replaces_only_the_old_cover() {
        let images = json!([
            {"coverType": "cover", "remoteUrl": "https://x.invalid/old"},
            {"coverType": "disc", "remoteUrl": "https://x.invalid/disc"},
        ]);
        assert_eq!(
            with_cover(&images, "file:///music/Album/front.jpg"),
            json!([
                {"coverType": "disc", "remoteUrl": "https://x.invalid/disc"},
                {"coverType": "cover", "remoteUrl": "file:///music/Album/front.jpg"},
            ])
        );
        assert_eq!(
            with_cover(&Value::Null, "x"),
            json!([{"coverType": "cover", "remoteUrl": "x"}]),
            "none before"
        );
    }

    #[test]
    fn a_folder_cover_is_cover_or_folder() {
        let folder = tempfile::tempdir().unwrap();
        assert!(!has_folder_cover(folder.path()), "empty");
        fs::write(folder.path().join("front.jpg"), b"x").unwrap();
        assert!(!has_folder_cover(folder.path()), "front isn't read as one");
        fs::write(folder.path().join("Folder.JPG"), b"x").unwrap();
        assert!(has_folder_cover(folder.path()), "folder.* in any case");
    }
}
