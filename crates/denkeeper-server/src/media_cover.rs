//! Series and movie images kept on disk (upstream's and Radarr's
//! `MediaCoverService`; D67, D147): each one's poster and fanart from
//! TMDB, with the smaller sizes the clients ask for, under
//! `MediaCover/{seriesId}/` and `MediaCover/Movies/{movieId}/` beside the
//! config file. TMDB serves sized images, so nothing is resized here.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::UNIX_EPOCH;

use denkeeper_metadata::tmdb::TmdbClient;
use serde_json::Value;

use crate::config_file;

/// The folder's name, as upstream's.
pub(crate) const FOLDER: &str = "MediaCover";
/// Where each cover's TMDB path is noted, so an unchanged cover isn't
/// fetched again.
const SOURCES: &str = "sources.json";

/// A cover type upstream's clients ask for, with its sizes: the file
/// suffix upstream uses (`poster-500.jpg`, a height) and the TMDB width
/// that comes closest to it.
struct CoverKind {
    name: &'static str,
    sizes: &'static [(&'static str, &'static str)],
}

/// Poster: 2:3, so 500 px high is about 333 wide (`w342`), 250 is 167
/// (`w185`). Fanart: 16:9, 360 high is 640 wide (`w780`), 180 is 320
/// (`w300`). TMDB has no banners.
const KINDS: [CoverKind; 2] = [
    CoverKind {
        name: "poster",
        sizes: &[("", "original"), ("-500", "w342"), ("-250", "w185")],
    },
    CoverKind {
        name: "fanart",
        sizes: &[("", "original"), ("-360", "w780"), ("-180", "w300")],
    },
];

/// Set once to use another folder (tests use a temporary one).
static ROOT: OnceLock<PathBuf> = OnceLock::new();

/// Keeps covers under `root` from now on; only the first call counts.
pub fn use_root(root: PathBuf) {
    let _ = ROOT.set(root);
}

/// `MediaCover/` beside the config file (upstream's app data folder), or
/// in the working directory without one.
#[must_use]
pub fn root_folder() -> PathBuf {
    if let Some(root) = ROOT.get() {
        return root.clone();
    }
    config_file::path()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .filter(|parent| !parent.as_os_str().is_empty())
        .map_or_else(|| PathBuf::from(FOLDER), |parent| parent.join(FOLDER))
}

/// Where movies' covers go: Radarr uses `MediaCover/{movieId}/`, which
/// series ids already take (D147).
#[must_use]
pub fn movie_root(root: &Path) -> PathBuf {
    root.join("Movies")
}

fn series_folder(root: &Path, series_id: i32) -> PathBuf {
    root.join(series_id.to_string())
}

/// TMDB's path of an image from a stored `remoteUrl`
/// (`https://image.tmdb.org/t/p/original/abc.jpg` → `/abc.jpg`).
#[must_use]
pub fn tmdb_path(remote_url: &str) -> Option<&str> {
    let (_, rest) = remote_url.split_once("/t/p/")?;
    let (_, path) = rest.split_once('/')?;
    (!path.is_empty() && !path.contains(".."))
        .then_some(&remote_url[remote_url.len() - path.len() - 1..])
}

/// `poster.jpg`, `poster-250.jpg`: a name a cover can have.
#[must_use]
pub fn is_cover_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".jpg") else {
        return false;
    };
    let (kind, size) = stem.split_once('-').unwrap_or((stem, ""));
    KINDS.iter().any(|known| {
        known.name == kind
            && known
                .sizes
                .iter()
                .any(|(suffix, _)| suffix.trim_start_matches('-') == size)
    })
}

/// The file to serve for `name`: it, or the full-size cover when the size
/// asked for isn't there (upstream's fallback). `None` when neither is.
#[must_use]
pub fn cover_file(root: &Path, series_id: i32, name: &str) -> Option<PathBuf> {
    if !is_cover_name(name) {
        return None;
    }
    let folder = series_folder(root, series_id);
    let usable =
        |path: &Path| fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() > 0);
    let asked = folder.join(name);
    if usable(&asked) {
        return Some(asked);
    }
    let stem = name.trim_end_matches(".jpg");
    let base = folder.join(format!("{}.jpg", stem.split('-').next().unwrap_or(stem)));
    (base != asked && usable(&base)).then_some(base)
}

/// Seconds since 1970 the cover was last written, for `?lastWrite=`.
#[must_use]
pub fn last_write(root: &Path, series_id: i32, kind: &str) -> Option<u64> {
    fs::metadata(series_folder(root, series_id).join(format!("{kind}.jpg")))
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|when| when.duration_since(UNIX_EPOCH).ok())
        .map(|since| since.as_secs())
}

pub(crate) fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    crate::dry_run::writes_allowed()?;
    let partial = path.with_extension("jpg.partial~");
    let mut file = fs::File::create(&partial)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&partial, path)
}

/// Fetches the series' covers that are missing or whose TMDB image
/// changed. A failure is logged and the cover tried again at the next
/// refresh; it never fails the refresh. The number of files written.
pub async fn ensure_covers(
    tmdb: &TmdbClient,
    root: &Path,
    series_id: i32,
    images: &Value,
) -> usize {
    // Dry run (D178): covers are kept on disk, so none are fetched.
    if crate::dry_run::active() {
        return 0;
    }
    let folder = series_folder(root, series_id);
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
    let mut changed = false;
    for kind in &KINDS {
        let Some(path) = images
            .as_array()
            .into_iter()
            .flatten()
            .find(|image| image["coverType"] == kind.name)
            .and_then(|image| image["remoteUrl"].as_str())
            .and_then(tmdb_path)
            .map(str::to_owned)
        else {
            continue;
        };
        let same = sources.get(kind.name).and_then(Value::as_str) == Some(path.as_str());
        for (suffix, size) in kind.sizes {
            let file = folder.join(format!("{}{suffix}.jpg", kind.name));
            let present = {
                let file = file.clone();
                tokio::task::spawn_blocking(move || {
                    fs::metadata(file).is_ok_and(|meta| meta.len() > 0)
                })
                .await
                .unwrap_or(false)
            };
            if same && present {
                continue;
            }
            let bytes = match tmdb.image(&path, size).await {
                Ok(bytes) => bytes,
                Err(error) => {
                    tracing::warn!(folder = %folder.display(), cover = kind.name, size, %error, "cover not fetched");
                    continue;
                }
            };
            let (target, dir) = (file.clone(), folder.clone());
            let saved = tokio::task::spawn_blocking(move || {
                fs::create_dir_all(&dir)?;
                write_atomically(&target, &bytes)
            })
            .await
            .unwrap_or_else(|error| Err(io::Error::other(error)));
            match saved {
                Ok(()) => written += 1,
                Err(error) => {
                    tracing::warn!(file = %file.display(), %error, "cover not saved");
                }
            }
        }
        if !same {
            sources.insert(kind.name.to_owned(), Value::String(path));
            changed = true;
        }
    }
    if changed && written > 0 {
        let text = Value::Object(sources).to_string();
        let saved = tokio::task::spawn_blocking(move || fs::write(sources_path, text)).await;
        if let Ok(Err(error)) = saved {
            tracing::warn!(folder = %folder.display(), %error, "cover sources not saved");
        }
    }
    written
}

/// Blocking: removes a deleted series' covers (upstream's
/// `SeriesDeletedEvent` handler).
pub fn remove_covers(root: &Path, series_id: i32) {
    if crate::dry_run::active() {
        return;
    }
    let folder = series_folder(root, series_id);
    match fs::remove_dir_all(&folder) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => tracing::warn!(folder = %folder.display(), %error, "covers not removed"),
    }
}

/// Upstream's `ConvertToLocalUrls`: each poster or fanart image of a
/// series resource gets `url`, the local copy's address with its last
/// write, when there is one.
pub fn add_local_urls(images: &mut Value, url_base: &str, root: &Path, series_id: i32) {
    add_urls(images, &format!("{url_base}/MediaCover"), root, series_id);
}

/// [`add_local_urls`] for a movie resource (Radarr's `ConvertToLocalUrls`):
/// `{url_base}/MediaCover/Movies/{movieId}/poster.jpg`.
pub fn add_local_movie_urls(images: &mut Value, url_base: &str, root: &Path, movie_id: i32) {
    add_urls(
        images,
        &format!("{url_base}/MediaCover/Movies"),
        &movie_root(root),
        movie_id,
    );
}

/// `url` for each poster or fanart there is a local copy of, under
/// `prefix`.
fn add_urls(images: &mut Value, prefix: &str, root: &Path, id: i32) {
    for image in images.as_array_mut().into_iter().flatten() {
        let Some(kind) = image["coverType"].as_str().map(str::to_owned) else {
            continue;
        };
        if !KINDS.iter().any(|known| known.name == kind) {
            continue;
        }
        if let Some(written) = last_write(root, id, &kind) {
            image["url"] = Value::String(format!("{prefix}/{id}/{kind}.jpg?lastWrite={written}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tmdb_paths_from_stored_urls() {
        assert_eq!(
            tmdb_path("https://image.tmdb.org/t/p/original/abc.jpg"),
            Some("/abc.jpg")
        );
        assert_eq!(
            tmdb_path("https://image.tmdb.org/t/p/w500/x/y.jpg"),
            Some("/x/y.jpg")
        );
        assert_eq!(tmdb_path("https://example.com/abc.jpg"), None);
        assert_eq!(
            tmdb_path("https://image.tmdb.org/t/p/original/../x.jpg"),
            None
        );
    }

    #[test]
    fn cover_names_and_the_fallback() {
        assert!(is_cover_name("poster.jpg"));
        assert!(is_cover_name("poster-250.jpg"));
        assert!(is_cover_name("fanart-360.jpg"));
        assert!(!is_cover_name("poster-999.jpg"));
        assert!(!is_cover_name("banner.jpg"));
        assert!(!is_cover_name("../poster.jpg"));
        assert!(!is_cover_name("sources.json"));
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("7")).unwrap();
        fs::write(root.path().join("7/poster.jpg"), b"big").unwrap();
        assert_eq!(
            cover_file(root.path(), 7, "poster-250.jpg"),
            Some(root.path().join("7/poster.jpg")),
            "the full size when the small one is missing"
        );
        fs::write(root.path().join("7/poster-250.jpg"), b"small").unwrap();
        assert_eq!(
            cover_file(root.path(), 7, "poster-250.jpg"),
            Some(root.path().join("7/poster-250.jpg"))
        );
        assert_eq!(cover_file(root.path(), 7, "fanart.jpg"), None);
        let mut images = serde_json::json!([
            {"coverType": "poster", "remoteUrl": "r"},
            {"coverType": "fanart", "remoteUrl": "f"},
        ]);
        add_local_urls(&mut images, "/base", root.path(), 7);
        assert!(
            images[0]["url"]
                .as_str()
                .unwrap()
                .starts_with("/base/MediaCover/7/poster.jpg?lastWrite="),
            "{images}"
        );
        assert!(images[1].get("url").is_none(), "no fanart on disk");
        let movies = movie_root(root.path());
        fs::create_dir_all(movies.join("7")).unwrap();
        fs::write(movies.join("7/fanart.jpg"), b"film").unwrap();
        add_local_movie_urls(&mut images, "", root.path(), 7);
        assert!(
            images[1]["url"]
                .as_str()
                .unwrap()
                .starts_with("/MediaCover/Movies/7/fanart.jpg?lastWrite="),
            "{images}"
        );
        assert_eq!(
            cover_file(&movies, 7, "fanart-180.jpg"),
            Some(movies.join("7/fanart.jpg"))
        );
        remove_covers(root.path(), 7);
        assert!(!root.path().join("7").exists());
    }
}
