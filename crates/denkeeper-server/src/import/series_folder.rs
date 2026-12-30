//! A series' or movie's folder as a whole (D49): `MoveSeries` (upstream's
//! `MoveSeriesService` with `DiskTransferService.TransferFolder`) and
//! `MoveMovie` (Radarr's `MoveMovieService`; D145), `MoveArtist`
//! (Lidarr's `MoveArtistService`; D177), and
//! deleting it with the series (upstream's `MediaFileDeletionService` for
//! `SeriesDeletedEvent`).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use denkeeper_db::commands::{Command, CommandError, HandlerResult};
use denkeeper_db::library;
use denkeeper_db::sqlx::{self, PgPool};
use serde_json::Value;

use crate::disk;
use crate::import::transfer::{self, Mode};

/// Files left in a folder after its contents moved that stop it being
/// removed (upstream's 100 MiB): a sign the move didn't take everything.
const LEFT_BEHIND_LIMIT: u64 = 100 * 1024 * 1024;

/// Upstream's `ShouldIgnore`: NFS placeholders, a debug log, sockets.
fn ignored(name: &str, is_dir: bool) -> bool {
    name.starts_with(".nfs")
        || (!is_dir && (name == "debug.log" || name.to_ascii_lowercase().ends_with(".socket")))
}

/// Moves `source` to `destination` (its parent made as needed): a rename
/// when the folder isn't there yet and both are on one filesystem,
/// otherwise each file and symbolic link moved into place (copied, or the
/// link made anew, across filesystems) and the emptied folders removed. A
/// destination that is the source folder itself under another path (a
/// symlinked or bind-mounted folder, or another letter case on a
/// case-insensitive filesystem) moves nothing, since moving its files onto
/// themselves would delete them; only a new spelling of its name is
/// taken. Blocking.
///
/// # Errors
/// A folder can't be made or read, a file or link can't be moved, a
/// folder inside is its destination under another path, or more than
/// 100 MiB of files or any link stayed behind in a source folder (left in
/// place then).
pub fn move_folder(source: &Path, destination: &Path) -> io::Result<()> {
    move_folder_as(source, destination, Collisions::Replace).map(drop)
}

/// [`move_folder`] into the recycle bin: merged with a folder of that name
/// there, but a file, link or folder that would land on something there
/// (other than a folder to merge with) takes the next free number
/// (`name_2.ext`), as a recycled file does, so nothing the bin holds is
/// replaced. Where the folder went: `destination`, or numbered when
/// something other than a folder is there. Blocking.
///
/// # Errors
/// As [`move_folder`].
pub fn move_folder_into_bin(source: &Path, destination: &Path) -> io::Result<PathBuf> {
    move_folder_as(source, destination, Collisions::Number)
}

/// What a folder move does with a name taken in the destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Collisions {
    /// A file replaces what is there (`MoveSeries` into an existing
    /// folder, as upstream's `TransferFolder`); a link stays behind.
    Replace,
    /// The next free number: the recycle bin.
    Number,
}

impl Collisions {
    /// Where an entry named `target` goes: `target`, or with
    /// [`Collisions::Number`] the next free number when something other
    /// than a real folder to merge into (`merges`) is there.
    fn target(self, target: PathBuf, merges: bool) -> PathBuf {
        if self == Self::Replace {
            return target;
        }
        match fs::symlink_metadata(&target) {
            Ok(there) if merges && there.is_dir() => target,
            Ok(_) => crate::import::recycle_bin::free_name(&target),
            Err(_) => target,
        }
    }
}

/// [`move_folder`], names taken handled as `collisions` says; where the
/// folder went.
fn move_folder_as(
    source: &Path,
    destination: &Path,
    collisions: Collisions,
) -> io::Result<PathBuf> {
    crate::dry_run::writes_allowed()?;
    if source == destination {
        return Err(io::Error::other(format!(
            "Source and destination can't be the same {}",
            source.display()
        )));
    }
    if transfer::same_file(source, destination)? {
        return respell(source, destination).map(|()| destination.to_path_buf());
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    let destination = collisions.target(destination.to_path_buf(), true);
    if !destination.exists() {
        match fs::rename(source, &destination) {
            Ok(()) => return Ok(destination),
            Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {}
            Err(error) => return Err(error),
        }
    }
    let mut journal = Journal::default();
    if let Err(error) = move_contents(source, &destination, collisions, &mut journal) {
        // Part-way: what moved goes back, so the folder is whole where
        // the stored path (left at the source) says it is.
        journal.undo();
        return Err(error);
    }
    Ok(destination)
}

/// What a folder move did file by file, to undo it when it fails
/// part-way.
#[derive(Debug, Default)]
struct Journal {
    /// Each file and link moved or dropped, in order.
    done: Vec<Done>,
    /// The folders the move made, outer ones first.
    made: Vec<PathBuf>,
}

/// One step of a folder move.
#[derive(Debug)]
enum Done {
    /// A file or link moved: where it was, where it went.
    Moved(PathBuf, PathBuf),
    /// A link dropped, as one pointing the same way was at its new name:
    /// where it was, where it pointed.
    DroppedLink(PathBuf, PathBuf),
}

impl Journal {
    /// Puts each moved file and link back where it was, the last first
    /// (its folder made again when an emptied one was removed), then
    /// removes the folders the move made once they are empty. What can't
    /// be put back is logged and left where it went.
    fn undo(self) {
        let count = self.done.len();
        for done in self.done.into_iter().rev() {
            let (original, back) = match done {
                Done::Moved(original, moved) => {
                    let back = original
                        .parent()
                        .map_or(Ok(()), fs::create_dir_all)
                        .and_then(|()| put_back(&moved, &original));
                    (original, back)
                }
                Done::DroppedLink(original, pointing) => {
                    let back = original
                        .parent()
                        .map_or(Ok(()), fs::create_dir_all)
                        .and_then(|()| std::os::unix::fs::symlink(&pointing, &original));
                    (original, back)
                }
            };
            if let Err(error) = back {
                tracing::error!(
                    path = %original.display(),
                    %error,
                    "a file the failed folder move moved can't be put back"
                );
            }
        }
        for folder in self.made.into_iter().rev() {
            // Only an empty one goes: a folder a file couldn't leave stays.
            let _ = fs::remove_dir(&folder);
        }
        if count > 0 {
            tracing::warn!(
                count,
                "folder move failed part-way: the files moved were put back"
            );
        }
    }
}

/// Moves the file or link at `moved` back to `original`, as the move
/// brought it.
fn put_back(moved: &Path, original: &Path) -> io::Result<()> {
    if fs::symlink_metadata(moved)?.file_type().is_symlink() {
        return move_link(moved, original).map(drop);
    }
    let temporary = transfer::place(moved, original, Mode::Move)?;
    transfer::finish(&temporary, original, moved, Mode::Move)
}

/// `destination` is the folder `source` under another path. When it is
/// the same name in the same folder spelled otherwise (letter case on a
/// case-insensitive filesystem), the folder is renamed through a hidden
/// name beside it, since a rename straight to another spelling of its own
/// name may do nothing; otherwise (a symlinked or bind-mounted path)
/// there is nothing to move, and the caller records the new path.
fn respell(source: &Path, destination: &Path) -> io::Result<()> {
    let (Some(folder), Some(name), Some(destination_folder)) =
        (source.parent(), source.file_name(), destination.parent())
    else {
        return Ok(());
    };
    if Some(name) == destination.file_name()
        || fs::symlink_metadata(source)?.is_symlink()
        || fs::symlink_metadata(destination)?.is_symlink()
        || !transfer::same_file(folder, destination_folder)?
    {
        return Ok(());
    }
    let hidden = |index: u32| folder.join(format!(".{}.moving~{index}", name.to_string_lossy()));
    let mut index = 1;
    while fs::symlink_metadata(hidden(index)).is_ok() {
        index += 1;
    }
    let temporary = hidden(index);
    fs::rename(source, &temporary)?;
    if let Err(error) = fs::rename(&temporary, destination) {
        if let Err(back) = fs::rename(&temporary, source) {
            tracing::error!(
                from = %temporary.display(),
                to = %source.display(),
                error = %back,
                "folder not put back"
            );
        }
        return Err(error);
    }
    Ok(())
}

/// Upstream's recursive `TransferFolder` in move mode, names taken in
/// `destination` handled as `collisions` says; each file, link and
/// folder it moves or makes noted in `journal`.
fn move_contents(
    source: &Path,
    destination: &Path,
    collisions: Collisions,
    journal: &mut Journal,
) -> io::Result<()> {
    // A folder inside reached again in the destination (a link there to
    // it, say): moving onto itself, then removing the source, would
    // delete it.
    if transfer::same_file(source, destination)? {
        return Err(io::Error::other(format!(
            "{} is {} under another path, not moving it",
            destination.display(),
            source.display()
        )));
    }
    let existed = fs::symlink_metadata(destination).is_ok();
    fs::create_dir_all(destination)?;
    if !existed {
        journal.made.push(destination.to_path_buf());
    }
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let name = entry.file_name();
        if ignored(&name.to_string_lossy(), kind.is_dir()) {
            continue;
        }
        let target = collisions.target(destination.join(&name), kind.is_dir());
        if kind.is_dir() {
            move_contents(&entry.path(), &target, collisions, journal)?;
        } else if kind.is_file() {
            let temporary = transfer::place(&entry.path(), &target, Mode::Move)?;
            transfer::finish(&temporary, &target, &entry.path(), Mode::Move)?;
            journal.done.push(Done::Moved(entry.path(), target));
        } else if kind.is_symlink() {
            match move_link(&entry.path(), &target)? {
                LinkMove::Moved => journal.done.push(Done::Moved(entry.path(), target)),
                LinkMove::Dropped(pointing) => {
                    journal.done.push(Done::DroppedLink(entry.path(), pointing));
                }
                LinkMove::Left => {}
            }
        }
    }
    let mut left: u64 = 0;
    let mut linked = false;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_file() {
            left += entry.metadata()?.len();
        } else if kind.is_symlink() && !ignored(&entry.file_name().to_string_lossy(), false) {
            linked = true;
        }
    }
    if left > LEFT_BEHIND_LIMIT || linked {
        return Err(io::Error::other(format!(
            "Large files or links still exist in {} after folder move, not deleting source folder",
            source.display()
        )));
    }
    fs::remove_dir_all(source)
}

/// Moves the symbolic link `link` to `target` as a link pointing where it
/// did: a rename, or across filesystems the link made anew and the old one
/// removed. Never over something at `target`, which could be the very file
/// the link points to: a link there pointing the same way only drops this
/// one, anything else leaves it in place (and its folder then stays).
fn move_link(link: &Path, target: &Path) -> io::Result<LinkMove> {
    let pointing = fs::read_link(link)?;
    match fs::symlink_metadata(target) {
        Ok(there) => {
            if there.file_type().is_symlink() && fs::read_link(target)? == pointing {
                fs::remove_file(link)?;
                return Ok(LinkMove::Dropped(pointing));
            }
            return Ok(LinkMove::Left);
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    match fs::rename(link, target) {
        Ok(()) => Ok(LinkMove::Moved),
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
            std::os::unix::fs::symlink(&pointing, target)?;
            fs::remove_file(link).map(|()| LinkMove::Moved)
        }
        Err(error) => Err(error),
    }
}

/// What [`move_link`] did with a link.
#[derive(Debug)]
enum LinkMove {
    Moved,
    /// Removed, as one pointing the same way (here) was at its new name.
    Dropped(PathBuf),
    /// Left in place: its new name is taken.
    Left,
}

/// A move command's body: `{seriesId | movieId | artistId, sourcePath,
/// destinationPath}`.
struct MoveRequest {
    id: i32,
    source: String,
    destination: String,
}

fn move_request(body: &Value, id_field: &str) -> Option<MoveRequest> {
    let field = |name: &str| {
        body.as_object()?
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
    };
    Some(MoveRequest {
        id: i32::try_from(field(id_field)?.as_i64()?).ok()?,
        source: field("sourcePath")?.as_str()?.to_owned(),
        destination: field("destinationPath")?.as_str()?.to_owned(),
    })
}

fn database(error: denkeeper_db::sqlx::Error) -> CommandError {
    CommandError::new(format!("Database error: {error}"))
}

/// Which library's folder a move is for.
#[derive(Clone, Copy)]
enum Kind {
    Series,
    Movie,
    Artist,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Series => "series",
            Self::Movie => "movie",
            Self::Artist => "artist",
        }
    }

    fn library(self) -> denkeeper_profiles::Library {
        match self {
            Self::Series => denkeeper_profiles::Library::Series,
            Self::Movie => denkeeper_profiles::Library::Movies,
            Self::Artist => denkeeper_profiles::Library::Music,
        }
    }

    /// Sets the path and clears the pending move; an artist's track files
    /// follow it from `source` (their paths are whole, Lidarr's
    /// `ArtistMovedEvent`).
    async fn finish(
        self,
        pool: &PgPool,
        id: i32,
        path: &str,
        source: &str,
    ) -> Result<(), CommandError> {
        match self {
            Self::Series => library::finish_series_move(pool, id, path).await,
            Self::Movie => denkeeper_db::movies::finish_movie_move(pool, id, path).await,
            Self::Artist => {
                denkeeper_db::music::finish_artist_move(pool, id, path, Some(source)).await
            }
        }
        .map(|_| ())
        .map_err(database)
    }
}

/// Upstream's `MoveSingleSeries`: moves the folder and sets the series'
/// path to where it ended up; the old path when the move failed (the
/// command fails then, with the reason). A missing source folder only
/// updates the path, as upstream.
///
/// # Errors
/// An unreadable body, the database, or the move failing.
pub async fn move_series(pool: &PgPool, command: &Command) -> HandlerResult {
    let request = move_request(&command.body, "seriesId").ok_or_else(|| {
        CommandError::new("MoveSeries needs seriesId, sourcePath and destinationPath".to_owned())
    })?;
    move_library_folder(pool, Kind::Series, request).await
}

/// Radarr's `MoveMovieCommand` (`MoveSingleMovie`; D145), as
/// [`move_series`].
///
/// # Errors
/// An unreadable body, the database, or the move failing.
pub async fn move_movie(pool: &PgPool, command: &Command) -> HandlerResult {
    let request = move_request(&command.body, "movieId").ok_or_else(|| {
        CommandError::new("MoveMovie needs movieId, sourcePath and destinationPath".to_owned())
    })?;
    move_library_folder(pool, Kind::Movie, request).await
}

/// Lidarr's `MoveArtistCommand` (`MoveSingleArtist`; D177), as
/// [`move_series`]; the artist's track files follow.
///
/// # Errors
/// An unreadable body, the database, or the move failing.
pub async fn move_artist(pool: &PgPool, command: &Command) -> HandlerResult {
    let request = move_request(&command.body, "artistId").ok_or_else(|| {
        CommandError::new("MoveArtist needs artistId, sourcePath and destinationPath".to_owned())
    })?;
    move_library_folder(pool, Kind::Artist, request).await
}

async fn move_library_folder(pool: &PgPool, kind: Kind, request: MoveRequest) -> HandlerResult {
    let MoveRequest {
        id,
        source,
        destination,
    } = request;
    let what = kind.name();
    if !disk::is_valid_path(&source) {
        tracing::warn!(%source, kind = what, "folder is invalid, unable to move; move the files yourself");
        kind.finish(pool, id, &destination, &source).await?;
        return Ok(Some(format!(
            "Path set to {destination}; the old folder was invalid"
        )));
    }
    // Never into or over another series', movie's or artist's folder,
    // whichever library it belongs to: a move merges into a folder that's
    // there, replacing files of the same name (D181). The path stored is
    // still the source's while the move is pending.
    let others: Vec<String> = folders_in_use(pool)
        .await
        .map_err(database)?
        .into_iter()
        .filter(|other| disk::clean_path(other) != disk::clean_path(&source))
        .collect();
    // The download clients' folders count as root folders here: a move
    // must never merge into one (the audit's J3).
    let mut roots = all_root_folders(pool).await.map_err(database)?;
    roots.extend(
        crate::import::source_folder::client_folders(pool)
            .await
            .map_err(database)?,
    );
    if let Some(reason) = move_refused(&destination, &others, &roots) {
        tracing::error!(id, kind = what, %source, %destination, reason, "move refused");
        kind.finish(pool, id, &source, &source).await?;
        return Err(CommandError::new(format!(
            "Unable to move {what} from '{source}' to '{destination}': {reason}"
        )));
    }
    if crate::dry_run::active() {
        // Planned (D178): the path stays the old one, which still holds
        // the files.
        let subject = Path::new(&source).file_name().map_or_else(
            || source.clone(),
            |name| name.to_string_lossy().into_owned(),
        );
        crate::dry_run::plan_paths(
            pool,
            kind.library(),
            crate::dry_run::PlannedKind::MoveFolder,
            &subject,
            Path::new(&source),
            Path::new(&destination),
        )
        .await;
        kind.finish(pool, id, &source, &source).await?;
        return Ok(Some(crate::dry_run::NOT_DONE.to_owned()));
    }
    let (from, to) = (source.clone(), destination.clone());
    let outcome = tokio::task::spawn_blocking(move || {
        let (from, to) = (Path::new(&from), Path::new(&to));
        if !from.is_dir() {
            return Ok(false);
        }
        move_folder(from, to).map(|()| true)
    })
    .await
    .map_err(|error| CommandError::new(format!("The move stopped: {error}")))?;
    match outcome {
        Ok(true) => {
            kind.finish(pool, id, &destination, &source).await?;
            tracing::info!(id, kind = what, %source, %destination, "folder moved");
            Ok(Some(format!("Moved to {destination}")))
        }
        Ok(false) => {
            tracing::warn!(id, kind = what, %source, %destination, "folder doesn't exist; path updated anyway");
            kind.finish(pool, id, &destination, &source).await?;
            Ok(Some(format!(
                "{source} didn't exist; path set to {destination}"
            )))
        }
        Err(error) => {
            tracing::error!(id, kind = what, %source, %destination, %error, "unable to move; move the files yourself");
            kind.finish(pool, id, &source, &source).await?;
            Err(CommandError::new(format!(
                "Unable to move {what} from '{source}' to '{destination}': {error}"
            )))
        }
    }
}

/// Why a folder can't be moved to `destination`: it is, holds or sits
/// inside one of `others` (other items' folders, every library), or is
/// or holds a root folder.
#[must_use]
pub fn move_refused(
    destination: &str,
    others: &[String],
    roots: &[String],
) -> Option<&'static str> {
    let destination = disk::clean_path(destination);
    if others.iter().any(|other| {
        let other = disk::clean_path(other);
        other == destination
            || disk::is_parent_path(&destination, &other)
            || disk::is_parent_path(&other, &destination)
    }) {
        return Some("it is, holds or sits inside another series', movie's or artist's folder");
    }
    if roots.iter().any(|root| {
        let root = disk::clean_path(root);
        root == destination || disk::is_parent_path(&destination, &root)
    }) {
        return Some("it is or holds a root folder or a download client's folder");
    }
    None
}

/// Why a deleted series' folder must stay: it is (or holds) another
/// series' folder, as upstream checks, or a root folder or a system
/// folder, which upstream doesn't check.
#[must_use]
pub fn kept_because(
    path: &str,
    other_series: &[String],
    root_folders: &[String],
) -> Option<&'static str> {
    let path = disk::clean_path(path);
    if other_series.iter().any(|other| {
        let other = disk::clean_path(other);
        other == path || disk::is_parent_path(&path, &other)
    }) {
        return Some("it is or holds another series' folder");
    }
    if root_folders.iter().any(|root| {
        let root = disk::clean_path(root);
        root == path || disk::is_parent_path(&path, &root)
    }) {
        return Some("it is or holds a root folder or a download client's folder");
    }
    if disk::system_folder(&path).is_some() {
        return Some("it is a system folder");
    }
    None
}

/// Every series, movie and artist folder.
pub(crate) async fn folders_in_use(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    let mut paths = library::series_paths(pool).await?;
    paths.extend(library::movie_paths(pool).await?);
    paths.extend(denkeeper_db::music::artist_paths(pool).await?);
    Ok(paths)
}

/// Every library's root folders.
pub(crate) async fn all_root_folders(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    let mut roots: Vec<String> = library::root_folders(pool)
        .await?
        .into_iter()
        .map(|root| root.path)
        .collect();
    roots.extend(
        library::movie_root_folders(pool)
            .await?
            .into_iter()
            .map(|root| root.path),
    );
    roots.extend(
        denkeeper_db::music::music_root_folders(pool)
            .await?
            .into_iter()
            .map(|root| root.path),
    );
    Ok(roots)
}

/// Deletes a deleted series' or movie's folder (`deleteFiles=true`)
/// unless [`kept_because`] says not to, minding both libraries' folders:
/// into the recycle bin when the settings name one, else permanently
/// (D54). Run after the delete is committed; failures are logged.
pub async fn delete_series_folder(
    pool: &PgPool,
    library: denkeeper_profiles::Library,
    path: String,
) {
    let others = match folders_in_use(pool).await {
        Ok(paths) => paths,
        Err(error) => {
            tracing::error!(%path, %error, "series folder not deleted: can't read the other series");
            return;
        }
    };
    // The download clients' folders count as root folders: a series
    // folder that is or holds one stays (the audit's J3).
    let roots: Vec<String> = match all_root_folders(pool).await {
        Ok(mut roots) => match crate::import::source_folder::client_folders(pool).await {
            Ok(clients) => {
                roots.extend(clients);
                roots
            }
            Err(error) => {
                tracing::error!(%path, %error, "series folder not deleted: can't read the download clients' folders");
                return;
            }
        },
        Err(error) => {
            tracing::error!(%path, %error, "series folder not deleted: can't read the root folders");
            return;
        }
    };
    if let Some(reason) = kept_because(&path, &others, &roots) {
        tracing::error!(%path, reason, "series folder not deleted");
        return;
    }
    let bin = match crate::media_settings::media_management(pool).await {
        Ok(settings) => settings.recycle_bin,
        Err(error) => {
            tracing::error!(%path, %error, "series folder not deleted: can't read the settings");
            return;
        }
    };
    if crate::dry_run::active() {
        let subject = Path::new(&path)
            .file_name()
            .map_or_else(|| path.clone(), |name| name.to_string_lossy().into_owned());
        crate::dry_run::plan_paths(
            pool,
            library,
            crate::dry_run::PlannedKind::DeleteFolder,
            &subject,
            Path::new(&path),
            Path::new(&bin),
        )
        .await;
        return;
    }
    let target = path.clone();
    let deleted = tokio::task::spawn_blocking(move || {
        let target = Path::new(&target);
        if target.is_dir() {
            crate::import::recycle_bin::recycle_folder(&bin, target).map(|()| true)
        } else {
            Ok(false)
        }
    })
    .await;
    match deleted {
        Ok(Ok(true)) => tracing::info!(%path, "series folder deleted"),
        Ok(Ok(false)) => tracing::debug!(%path, "series folder didn't exist"),
        Ok(Err(error)) => tracing::error!(%path, %error, "series folder not deleted"),
        Err(error) => tracing::error!(%path, %error, "series folder delete stopped"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_keep_clear_of_other_folders() {
        let others = ["/movies/Heat (1995)".to_owned(), "/music/Band".to_owned()];
        let roots = ["/tv".to_owned(), "/movies".to_owned()];
        assert_eq!(move_refused("/tv/Show", &others, &roots), None);
        for refused in [
            "/movies/Heat (1995)",
            "/movies/Heat (1995)/Show",
            "/music",
            "/tv",
            "/",
        ] {
            assert!(
                move_refused(refused, &others, &roots).is_some(),
                "{refused}"
            );
        }
    }

    #[test]
    fn folders_of_others_roots_and_the_system_stay() {
        let others = vec!["/tv/Show B".to_owned(), "/tv/Group/Show C".to_owned()];
        let roots = vec!["/tv".to_owned(), "/anime".to_owned()];
        assert_eq!(kept_because("/tv/Show A", &others, &roots), None);
        assert!(
            kept_because("/tv/Show B", &others, &roots).is_some(),
            "another series' folder stays"
        );
        assert!(
            kept_because("/tv/Group", &others, &roots).is_some(),
            "a folder holding another series stays"
        );
        assert!(
            kept_because("/tv", &others, &roots).is_some(),
            "a root folder stays"
        );
        assert!(
            kept_because("/", &others, &roots).is_some(),
            "the system's root stays"
        );
        assert!(
            kept_because("/anime/", &others, &roots).is_some(),
            "a root folder with a trailing slash stays"
        );
    }

    #[test]
    fn a_folder_moves_whole_or_by_its_files() {
        let disk = tempfile::tempdir().expect("a temporary folder");
        let source = disk.path().join("Show");
        fs::create_dir_all(source.join("Season 1")).expect("made");
        fs::write(source.join("Season 1/s01e01.mkv"), b"video").expect("written");
        fs::write(source.join(".nfs0001"), b"placeholder").expect("written");
        let destination = disk.path().join("new/Show");
        move_folder(&source, &destination).expect("moved by rename");
        assert!(!source.exists(), "the source is gone");
        assert_eq!(
            fs::read(destination.join("Season 1/s01e01.mkv")).expect("there"),
            b"video"
        );

        // Into a folder that exists: file by file, the ignored file left
        // and the source removed (it holds less than 100 MiB).
        fs::create_dir_all(source.join("Season 2")).expect("made");
        fs::write(source.join("Season 2/s02e01.mkv"), b"more").expect("written");
        fs::write(source.join("debug.log"), b"log").expect("written");
        move_folder(&source, &destination).expect("moved by files");
        assert!(
            destination.join("Season 2/s02e01.mkv").is_file(),
            "a move into a folder that exists brings the new season"
        );
        assert!(
            destination.join("Season 1/s01e01.mkv").is_file(),
            "the files already there stay"
        );
        assert!(
            !destination.join("debug.log").exists(),
            "ignored, not moved"
        );
        assert!(!source.exists(), "the emptied source is removed");

        let same = move_folder(&destination, &destination);
        assert!(same.is_err(), "a folder can't move onto itself");
    }

    #[test]
    fn a_folder_moved_onto_itself_through_a_link_stays_whole() {
        let disk = tempfile::tempdir().expect("a temporary folder");
        let real = disk.path().join("real");
        let source = real.join("Show");
        fs::create_dir_all(&source).expect("made");
        fs::write(source.join("e01.mkv"), b"video").expect("written");
        fs::write(source.join("e01.nfo"), b"info").expect("written");
        let alias = disk.path().join("alias");
        std::os::unix::fs::symlink(&real, &alias).expect("linked");
        let destination = alias.join("Show");
        move_folder(&source, &destination).expect("nothing to move");
        let files: [(&str, &[u8]); 2] = [("e01.mkv", b"video"), ("e01.nfo", b"info")];
        for (name, contents) in files {
            assert_eq!(
                fs::read(source.join(name)).expect("still there"),
                contents,
                "{name} kept"
            );
            assert_eq!(
                fs::read(destination.join(name)).expect("there"),
                contents,
                "{name} seen at the new path"
            );
        }
        let names: Vec<_> = fs::read_dir(&source)
            .expect("listed")
            .map(|entry| entry.expect("an entry").file_name())
            .collect();
        assert_eq!(names.len(), 2, "no temporary names left: {names:?}");

        // A folder inside that the destination reaches again through a
        // link is refused, its files kept.
        let elsewhere = disk.path().join("new/Show");
        fs::create_dir_all(source.join("Season 1")).expect("made");
        fs::write(source.join("Season 1/e02.mkv"), b"more").expect("written");
        fs::create_dir_all(&elsewhere).expect("made");
        std::os::unix::fs::symlink(source.join("Season 1"), elsewhere.join("Season 1"))
            .expect("linked");
        let refused = move_folder(&source, &elsewhere);
        assert!(refused.is_err(), "refused: {refused:?}");
        assert_eq!(
            fs::read(source.join("Season 1/e02.mkv")).expect("still there"),
            b"more",
            "the folder inside is kept"
        );
        assert!(source.is_dir(), "the source stays after the refusal");
    }

    #[test]
    fn links_in_a_merged_folder_move_as_links() {
        let disk = tempfile::tempdir().expect("a temporary folder");
        let art = disk.path().join("art.jpg");
        fs::write(&art, b"art").expect("written");
        let source = disk.path().join("Show");
        fs::create_dir_all(&source).expect("made");
        fs::write(source.join("e01.mkv"), b"video").expect("written");
        std::os::unix::fs::symlink(&art, source.join("poster.jpg")).expect("linked");
        let destination = disk.path().join("new/Show");
        fs::create_dir_all(&destination).expect("made");
        move_folder(&source, &destination).expect("merged");
        assert!(!source.exists(), "the emptied source is removed");
        let link = destination.join("poster.jpg");
        assert!(
            fs::symlink_metadata(&link).expect("there").is_symlink(),
            "still a link"
        );
        assert_eq!(
            fs::read_link(&link).expect("a link"),
            art,
            "pointing where it did"
        );
        assert_eq!(fs::read(&art).expect("there"), b"art", "untouched");
        assert_eq!(
            fs::read(destination.join("e01.mkv")).expect("there"),
            b"video",
            "the file moved"
        );

        // A link whose name is taken by a file there isn't put over it,
        // and its folder stays.
        let again = disk.path().join("Again");
        fs::create_dir_all(&again).expect("made");
        std::os::unix::fs::symlink(&art, again.join("e01.mkv")).expect("linked");
        let refused = move_folder(&again, &destination);
        assert!(refused.is_err(), "a link left behind: {refused:?}");
        let left = fs::symlink_metadata(again.join("e01.mkv")).expect("there");
        assert!(left.is_symlink(), "the link stays in its folder");
        assert_eq!(
            fs::read(destination.join("e01.mkv")).expect("there"),
            b"video",
            "the file isn't replaced by the link"
        );
    }

    /// A move that fails part-way (here a link left behind, its name
    /// taken in the destination) puts back what it moved: every file is
    /// where it was, where the stored path still says, and the folders
    /// it made are gone.
    #[test]
    fn a_move_failing_part_way_puts_back_what_it_moved() {
        let disk = tempfile::tempdir().expect("a temporary folder");
        let art = disk.path().join("art.jpg");
        fs::write(&art, b"art").expect("written");
        let source = disk.path().join("Band");
        fs::create_dir_all(source.join("First")).expect("made");
        fs::write(source.join("First/01 One.flac"), b"one").expect("written");
        fs::write(source.join("02 Two.flac"), b"two").expect("written");
        std::os::unix::fs::symlink(&art, source.join("cover.jpg")).expect("linked");
        let destination = disk.path().join("new/Band");
        fs::create_dir_all(&destination).expect("made");
        fs::write(destination.join("cover.jpg"), b"theirs").expect("written");

        let failed = move_folder(&source, &destination);
        assert!(failed.is_err(), "the link stays behind: {failed:?}");
        assert_eq!(
            fs::read(source.join("First/01 One.flac")).expect("put back"),
            b"one",
            "the album folder's file is back"
        );
        assert_eq!(
            fs::read(source.join("02 Two.flac")).expect("put back"),
            b"two",
            "the file beside it is back"
        );
        assert!(
            fs::symlink_metadata(source.join("cover.jpg"))
                .expect("there")
                .is_symlink(),
            "the link never moved"
        );
        assert!(
            !destination.join("First").exists() && !destination.join("02 Two.flac").exists(),
            "nothing of the source is left in the destination"
        );
        assert_eq!(
            fs::read(destination.join("cover.jpg")).expect("there"),
            b"theirs",
            "the destination's own file is untouched"
        );
    }

    #[test]
    fn the_body_is_read_case_insensitively() {
        let request = move_request(
            &serde_json::json!({
                "SeriesId": 3, "sourcePath": "/tv/A", "DESTINATIONPATH": "/tv/B"
            }),
            "seriesId",
        )
        .expect("a full body");
        assert_eq!(
            (
                request.id,
                request.source.as_str(),
                request.destination.as_str()
            ),
            (3, "/tv/A", "/tv/B")
        );
        assert!(
            move_request(&serde_json::json!({"seriesId": 3}), "seriesId").is_none(),
            "a body without the paths is no move"
        );
        let movie =
            serde_json::json!({"movieId": 4, "sourcePath": "/m/A", "destinationPath": "/m/B"});
        assert_eq!(
            move_request(&movie, "movieId").map(|request| request.id),
            Some(4)
        );
        assert!(
            move_request(&movie, "seriesId").is_none(),
            "a body naming a movie is no series move"
        );
    }
}
