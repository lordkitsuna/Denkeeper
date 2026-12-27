//! Artist and album images kept on disk (Lidarr's `MediaCoverService`;
//! D177): under `MediaCover/Artists/{artistId}/` (Lidarr's
//! `MediaCover/{artistId}/` is taken by series, D67) and
//! `MediaCover/Albums/{albumId}/`, as Lidarr's albums. Only the full
//! size is kept: nothing is resized, and a sized name falls back to it
//! as Lidarr's `MediaCoverController` does.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use denkeeper_db::music::{self, AlbumView, ArtistView};
use denkeeper_db::sqlx::PgPool;
use denkeeper_metadata::cover_art::CoverArtClient;
use serde_json::Value;

/// Where each image's remote address is noted, so an unchanged one
/// isn't fetched again.
const SOURCES: &str = "sources.json";

/// The cover types kept: the artist's from fanart.tv, the album's
/// cover.
const KINDS: [&str; 5] = ["poster", "fanart", "banner", "clearlogo", "cover"];

#[must_use]
pub fn artist_root(root: &Path) -> PathBuf {
    root.join("Artists")
}

#[must_use]
pub fn album_root(root: &Path) -> PathBuf {
    root.join("Albums")
}

/// Lidarr's `GetExtension`: a clear logo is a PNG; others keep their
/// address's extension, `.jpg` when it has none.
fn extension(cover_type: &str, remote_url: &str) -> &'static str {
    if cover_type == "clearlogo" {
        return ".png";
    }
    let path = remote_url.split(['?', '#']).next().unwrap_or_default();
    if path.to_ascii_lowercase().ends_with(".png") {
        ".png"
    } else {
        ".jpg"
    }
}

/// `poster.jpg`, `clearlogo.png`: the file an image is kept as.
fn file_name(image: &Value) -> Option<String> {
    let kind = image["coverType"].as_str()?;
    KINDS.contains(&kind).then(|| {
        format!(
            "{kind}{}",
            extension(kind, image["remoteUrl"].as_str().unwrap_or_default())
        )
    })
}

/// The kept files of `images` under `folder_root/{id}`, by cover type,
/// for the metadata consumers to copy. Blocking.
#[must_use]
pub fn kept_images(folder_root: &Path, id: i32, images: &Value) -> Vec<(String, PathBuf)> {
    let folder = folder_root.join(id.to_string());
    images
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|image| {
            let path = folder.join(file_name(image)?);
            let kept = fs::metadata(&path).is_ok_and(|meta| meta.is_file() && meta.len() > 0);
            kept.then(|| {
                (
                    image["coverType"].as_str().unwrap_or_default().to_owned(),
                    path,
                )
            })
        })
        .collect()
}

/// `poster.jpg`, `cover-250.jpg`: a name a kept image can be asked by.
#[must_use]
pub fn is_cover_name(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    if !["jpg", "png"].contains(&ext) {
        return false;
    }
    let (kind, size) = stem.split_once('-').unwrap_or((stem, ""));
    KINDS.contains(&kind) && size.chars().all(|c| c.is_ascii_digit())
}

/// The file to serve for `name` under `folder_root/{id}`: it, or the
/// full size when a sized one was asked for.
#[must_use]
pub fn cover_file(folder_root: &Path, id: i32, name: &str) -> Option<PathBuf> {
    if !is_cover_name(name) {
        return None;
    }
    let folder = folder_root.join(id.to_string());
    let usable =
        |path: &Path| fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() > 0);
    let asked = folder.join(name);
    if usable(&asked) {
        return Some(asked);
    }
    let (stem, ext) = name.rsplit_once('.')?;
    let base = folder.join(format!("{}.{ext}", stem.split('-').next().unwrap_or(stem)));
    (base != asked && usable(&base)).then_some(base)
}

fn last_write(path: &Path) -> Option<u64> {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|when| when.duration_since(UNIX_EPOCH).ok())
        .map(|since| since.as_secs())
}

/// Lidarr's `ConvertToLocalUrls`: each image kept on disk gets `url`,
/// `{prefix}/{id}/{file}?lastWrite=`, and every image its `extension`.
pub fn add_local_urls(images: &mut Value, prefix: &str, folder_root: &Path, id: i32) {
    for image in images.as_array_mut().into_iter().flatten() {
        let Some(name) = file_name(image) else {
            continue;
        };
        if let Some((_, ext)) = name.rsplit_once('.') {
            image["extension"] = Value::String(format!(".{ext}"));
        }
        if let Some(written) = last_write(&folder_root.join(id.to_string()).join(&name)) {
            image["url"] = Value::String(format!("{prefix}/{id}/{name}?lastWrite={written}"));
        }
    }
}

/// Fetches into `folder` the images not there yet or whose address
/// changed; `fetch` gets one image by its stored image. Failures are
/// logged and tried again at the next refresh. The number written.
async fn keep_images<F, Fut>(folder: PathBuf, images: &Value, fetch: F) -> usize
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Option<Vec<u8>>>,
{
    let sources_path = folder.join(SOURCES);
    let mut sources: serde_json::Map<String, Value> = {
        let path = sources_path.clone();
        tokio::task::spawn_blocking(move || {
            fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default()
        })
        .await
        .unwrap_or_default()
    };
    let mut written = 0;
    for image in images.as_array().into_iter().flatten() {
        let (Some(name), Some(remote)) = (file_name(image), image["remoteUrl"].as_str()) else {
            continue;
        };
        let file = folder.join(&name);
        let present = {
            let file = file.clone();
            tokio::task::spawn_blocking(move || fs::metadata(file).is_ok_and(|meta| meta.len() > 0))
                .await
                .unwrap_or(false)
        };
        if present && sources.get(&name).and_then(Value::as_str) == Some(remote) {
            continue;
        }
        let Some(bytes) = fetch(remote.to_owned()).await else {
            continue;
        };
        let (target, dir) = (file.clone(), folder.clone());
        let saved = tokio::task::spawn_blocking(move || {
            fs::create_dir_all(&dir)?;
            crate::media_cover::write_atomically(&target, &bytes)
        })
        .await
        .unwrap_or_else(|error| Err(io::Error::other(error)));
        match saved {
            Ok(()) => {
                written += 1;
                sources.insert(name, Value::String(remote.to_owned()));
            }
            Err(error) => tracing::warn!(file = %file.display(), %error, "image not saved"),
        }
    }
    if written > 0 {
        let text = Value::Object(sources).to_string();
        let saved = tokio::task::spawn_blocking(move || fs::write(sources_path, text)).await;
        if let Ok(Err(error)) = saved {
            tracing::warn!(%error, "image sources not saved");
        }
    }
    written
}

/// After an artist's refresh: its images from fanart.tv (stored, when
/// a key is set) and its albums' covers from the Cover Art Archive,
/// kept on disk. Never fails the refresh. The number of files written.
pub async fn ensure_artist_covers(
    client: &CoverArtClient,
    pool: &PgPool,
    root: &Path,
    artist: &ArtistView,
) -> usize {
    // Dry run (D178): covers are kept on disk, so none are fetched.
    if crate::dry_run::active() {
        return 0;
    }
    let mut images = artist.images.clone();
    if client.has_fanart_key() {
        match client.artist_images(&artist.foreign_artist_id).await {
            Ok(found) => {
                if found != images {
                    if let Err(error) =
                        music::set_artist_images(pool, artist.artist_metadata_id, &found).await
                    {
                        tracing::warn!(artist_id = artist.id, %error, "artist images not stored");
                    }
                    images = found;
                }
            }
            Err(error) => {
                tracing::warn!(artist_id = artist.id, %error, "artist images not fetched");
            }
        }
    }
    let folder = artist_root(root).join(artist.id.to_string());
    let mut written = keep_images(folder, &images, |url| async move {
        match client.image(&url).await {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::warn!(%error, "artist image not fetched");
                None
            }
        }
    })
    .await;
    let albums = music::album_views(
        pool,
        &music::AlbumSelection {
            artist_id: Some(artist.id),
            ..music::AlbumSelection::default()
        },
    )
    .await;
    match albums {
        Ok(albums) => written += ensure_album_covers(client, root, &albums).await,
        Err(error) => tracing::warn!(artist_id = artist.id, %error, "albums not read for covers"),
    }
    written
}

/// The albums' missing images fetched from the Cover Art Archive; how
/// many were written. Local albums are left as they are.
async fn ensure_album_covers(client: &CoverArtClient, root: &Path, albums: &[AlbumView]) -> usize {
    let mut written = 0;
    for album in albums {
        let foreign = album.foreign_album_id.as_str();
        // A local album's cover came from its folder (D198); the Cover
        // Art Archive doesn't know it.
        if denkeeper_db::music::is_local_id(foreign) {
            continue;
        }
        let folder = album_root(root).join(album.id.to_string());
        written += keep_images(folder, &album.images, |_| async move {
            match client.album_cover(foreign).await {
                Ok(bytes) => bytes,
                Err(error) => {
                    tracing::warn!(album = foreign, %error, "album cover not fetched");
                    None
                }
            }
        })
        .await;
    }
    written
}

/// Blocking: removes the folders under `folder_root` named by an id not
/// in `keep` (deleted artists and albums, albums a refresh dropped).
pub fn remove_gone(folder_root: &Path, keep: &[i32]) {
    if crate::dry_run::active() {
        return;
    }
    let Ok(entries) = fs::read_dir(folder_root) else {
        return;
    };
    for entry in entries.flatten() {
        let gone = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<i32>().ok())
            .is_some_and(|id| !keep.contains(&id));
        if gone && let Err(error) = fs::remove_dir_all(entry.path()) {
            tracing::warn!(folder = %entry.path().display(), %error, "covers not removed");
        }
    }
}

/// After a `RefreshArtist`: drops the folders of artists and albums
/// that are gone.
pub async fn remove_gone_covers(pool: &PgPool, root: &Path) {
    let artists = music::artist_briefs(pool).await;
    let albums = music::album_ids(pool).await;
    let (Ok(artists), Ok(albums)) = (artists, albums) else {
        return;
    };
    let artist_ids: Vec<i32> = artists.iter().map(|artist| artist.id).collect();
    let root = root.to_owned();
    crate::blocking::run("remove gone covers", move || {
        remove_gone(&artist_root(&root), &artist_ids);
        remove_gone(&album_root(&root), &albums);
    })
    .await;
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn names_and_extensions_follow_lidarr() {
        assert!(
            is_cover_name("poster.jpg"),
            "poster.jpg is one of Lidarr's cover names"
        );
        assert!(
            is_cover_name("cover-250.jpg"),
            "a sized cover name is a cover"
        );
        assert!(is_cover_name("clearlogo.png"), "a PNG logo is a cover");
        assert!(!is_cover_name("poster.gif"), "a GIF is no cover");
        assert!(
            !is_cover_name("../poster.jpg"),
            "a name that climbs out of the folder is no cover"
        );
        assert!(
            !is_cover_name("cover-x.jpg"),
            "a size that isn't a number is no cover"
        );
        assert_eq!(
            file_name(&json!({"coverType": "clearlogo", "remoteUrl": "https://x.invalid/l.jpg"})),
            Some("clearlogo.png".to_owned())
        );
        assert_eq!(
            file_name(&json!({"coverType": "fanart", "remoteUrl": "https://x.invalid/b.PNG"})),
            Some("fanart.png".to_owned())
        );
        assert_eq!(
            file_name(&json!({"coverType": "cover", "remoteUrl": "https://x.invalid/front"})),
            Some("cover.jpg".to_owned())
        );
        assert_eq!(file_name(&json!({"coverType": "disc"})), None);
    }

    #[test]
    fn sized_names_fall_back_and_gone_folders_go() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("7");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("cover.jpg"), b"jpeg").unwrap();
        assert_eq!(
            cover_file(root.path(), 7, "cover-250.jpg"),
            Some(folder.join("cover.jpg"))
        );
        assert_eq!(cover_file(root.path(), 7, "poster.jpg"), None);
        fs::create_dir_all(root.path().join("8")).unwrap();
        fs::create_dir_all(root.path().join("other")).unwrap();
        remove_gone(root.path(), &[7]);
        assert!(
            folder.exists(),
            "artist 7 is still in the library, so its covers stay"
        );
        assert!(
            !root.path().join("8").exists(),
            "artist 8 is gone, so its covers go"
        );
        assert!(
            root.path().join("other").exists(),
            "a folder not named by an id stays"
        );
    }
}
