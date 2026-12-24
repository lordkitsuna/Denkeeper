//! Manual import for movies (Radarr's `ManualImportService` and
//! `DownloadedMovieCommandService`; D151): a folder's, a download's or a
//! movie's video files listed with their import decisions, judged again
//! with what the user chose, and imported by the `ManualImport` and
//! `DownloadedMoviesScan` commands.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use denkeeper_db::commands::{Command, CommandError, HandlerResult};
use denkeeper_db::downloads::{self, TrackedDownload};
use denkeeper_db::movies::{self, MovieFileRow, MovieHistoryRow, NewMovieFile};
use denkeeper_db::sqlx::{self, Connection, PgPool};
use denkeeper_matching::find_movie::{
    MovieIdentity, MovieMatch, find_by_title, get_movie, title_candidates,
};
use denkeeper_organizer::movie_file_name_builder::{MovieNamingConfig, NamingMovie};
use denkeeper_parser::movie_language::MovieLanguage;
use denkeeper_parser::movie_language_parser::parse_movie_languages;
use denkeeper_parser::movie_quality::MovieQuality;
use denkeeper_parser::movie_quality_parser::{MovieQualityModel, parse_movie_quality};
use denkeeper_parser::movie_release_group_parser::parse_movie_release_group;
use denkeeper_parser::movie_title_parser::{parse_movie_path, parse_movie_title};
use denkeeper_parser::parsed_movie_info::ParsedMovieInfo;
use serde::Deserialize;
use serde_json::Value;

use crate::import::import_decision::Outcome;
use crate::import::import_download::{download_mode, free_space};
use crate::import::media_files::{FoundFile, list_video_files};
use crate::import::movie_disk_scan::belongs_to_version;
use crate::import::movie_import_decision::{
    ChosenMovieFile, MovieFileDecision, MovieImportContext, decide_chosen_movie_file,
    decide_movie_file,
};
use crate::import::movie_import_download::{Placement, movie_quality_titles, naming_movie_of};
use crate::import::source_folder;
use crate::import::transfer::Mode;
use crate::movie_search::movie_decision::file_formats;
use crate::movie_search::movie_release_search::{LoadedMovie, load_movie, load_movie_version};

/// Radarr's limit: a folder holding more videos than this, for no known
/// movie, is listed without judging them.
const UNJUDGED_ABOVE: usize = 100;

/// One file as manual import shows it (Radarr's `ManualImportItem`).
#[derive(Debug, Clone, PartialEq)]
pub struct MovieManualItem {
    pub path: PathBuf,
    /// Relative to the folder asked for.
    pub relative_path: String,
    /// The folder the movie was read from.
    pub folder_name: Option<String>,
    pub size: i64,
    pub movie_id: Option<i32>,
    /// The library file this is (a movie's own listing).
    pub movie_file_id: Option<i32>,
    pub release_group: Option<String>,
    pub quality: MovieQualityModel,
    /// Radarr language ids.
    pub languages: Vec<i32>,
    pub download_id: Option<String>,
    pub custom_formats: Vec<(i32, String)>,
    pub custom_format_score: i32,
    pub indexer_flags: i32,
    /// Every rejection is Radarr's `Permanent`.
    pub rejections: Vec<String>,
}

impl MovieManualItem {
    fn bare(file: &FoundFile, relative_path: String) -> Self {
        Self {
            path: file.path.clone(),
            relative_path,
            folder_name: None,
            size: file.size,
            movie_id: None,
            movie_file_id: None,
            release_group: parse_movie_release_group(&file.path.to_string_lossy()),
            quality: MovieQualityModel::default(),
            languages: vec![MovieLanguage::UNKNOWN.id],
            download_id: None,
            custom_formats: Vec::new(),
            custom_format_score: 0,
            indexer_flags: 0,
            rejections: Vec::new(),
        }
    }

    /// What the name says, for a file no movie could be found for.
    fn unknown_movie(file: &FoundFile, relative_path: String) -> Self {
        let path = file.path.to_string_lossy();
        Self {
            quality: parse_movie_quality(&path),
            languages: parse_movie_languages(&path)
                .iter()
                .map(|language| language.id)
                .collect(),
            rejections: vec!["Unknown Movie".to_owned()],
            ..Self::bare(file, relative_path)
        }
    }

    fn of_decision(
        decision: MovieFileDecision,
        movie_id: i32,
        relative_path: String,
        folder_name: Option<&str>,
    ) -> Self {
        let rejections = match decision.outcome {
            Outcome::Approved => Vec::new(),
            Outcome::Skipped(reasons) | Outcome::Rejected(reasons) => reasons,
        };
        Self {
            path: decision.file.path,
            relative_path,
            folder_name: folder_name.map(str::to_owned),
            size: decision.file.size,
            movie_id: Some(movie_id),
            movie_file_id: None,
            release_group: decision.release_group,
            quality: decision.quality,
            languages: decision.languages,
            download_id: None,
            custom_formats: decision.custom_formats,
            custom_format_score: decision.format_score,
            indexer_flags: decision.indexer_flags,
            rejections,
        }
    }
}

/// A movie, or one of its extra versions (D186), and what its decisions
/// read, loaded once per request.
struct MovieState {
    loaded: LoadedMovie,
    naming_movie: NamingMovie,
    /// The movie's file, or the version's.
    stored: Option<MovieFileRow>,
    free_space: Option<i64>,
}

/// What a download brings to its files.
struct DownloadFacts<'a> {
    tracked: &'a TrackedDownload,
    /// Its title, parsed (`DownloadClientMovieInfo`).
    parsed: Option<ParsedMovieInfo>,
    grabs: Vec<MovieHistoryRow>,
    /// The extra version it was grabbed for (D186).
    version: Option<i32>,
}

impl DownloadFacts<'_> {
    /// The version `movie_id`'s files from the download go to: the
    /// download's own when it is the download's movie, else the main one
    /// (D192).
    fn version_for(&self, movie_id: i32) -> Option<i32> {
        self.version
            .filter(|_| self.tracked.movie_id == Some(movie_id))
    }
}

/// The extra version a tracked download was grabbed for (D186); `None`
/// for the main one's.
async fn download_version(
    pool: &PgPool,
    tracked: &TrackedDownload,
) -> Result<Option<i32>, sqlx::Error> {
    Ok(movies::download_versions(pool, &[tracked.id])
        .await?
        .first()
        .map(|(_, version)| *version))
}

/// One listing, reprocessing or import: the library's titles, the
/// settings decisions read, and each movie loaded once.
pub struct MovieManualImport<'a> {
    pool: &'a PgPool,
    identities: Vec<MovieIdentity>,
    working_folders: Vec<String>,
    minimum_free_space: Option<i64>,
    propers: denkeeper_profiles::upgradable::ProperDownloadTypes,
    copy_using_hardlinks: bool,
    hardlinks_only: bool,
    naming: MovieNamingConfig,
    quality_titles: HashMap<i32, String>,
    /// By movie and version (`None`: the main one).
    movies: HashMap<(i32, Option<i32>), MovieState>,
}

impl<'a> MovieManualImport<'a> {
    /// # Errors
    /// The database's.
    pub async fn load(pool: &'a PgPool) -> Result<Self, sqlx::Error> {
        let media = crate::media_settings::media_management(pool).await?;
        Ok(Self {
            pool,
            identities: movies::movie_identities(pool).await?,
            working_folders: denkeeper_db::client_settings::download_client_settings(pool)
                .await?
                .download_client_working_folders
                .split('|')
                .map(str::to_owned)
                .collect(),
            minimum_free_space: (!media.skip_free_space_check_when_importing)
                .then(|| i64::from(media.minimum_free_space_when_importing) * 1024 * 1024),
            propers: crate::media_settings::propers(&media),
            copy_using_hardlinks: media.copy_using_hardlinks,
            hardlinks_only: crate::media_settings::hardlinks_only(pool).await?,
            naming: movies::movie_naming_config(pool).await?,
            quality_titles: movie_quality_titles(pool).await?,
            movies: HashMap::new(),
        })
    }

    /// The movie's state, or its extra version's (D186): judged by the
    /// version's judge, against the version's file.
    async fn movie_state(
        &mut self,
        movie_id: i32,
        version: Option<i32>,
    ) -> Result<Option<&MovieState>, sqlx::Error> {
        let key = (movie_id, version);
        if !self.movies.contains_key(&key) {
            let loaded = match version {
                None => load_movie(self.pool, movie_id).await?,
                Some(version) => load_movie_version(self.pool, movie_id, version).await?,
            };
            let Some(loaded) = loaded else {
                return Ok(None);
            };
            let naming_movie = naming_movie_of(self.pool, &loaded.row).await?;
            let stored = match version {
                None => movies::movie_files(self.pool, Some(&[movie_id]), None)
                    .await?
                    .into_iter()
                    .next(),
                Some(version) => movies::movie_version_files(self.pool, &[movie_id])
                    .await?
                    .into_iter()
                    .find(|found| found.version_id == version)
                    .map(|found| found.file),
            };
            let path = loaded.row.path.clone();
            let free_space = tokio::task::spawn_blocking(move || free_space(&path))
                .await
                .ok()
                .flatten();
            self.movies.insert(
                key,
                MovieState {
                    loaded,
                    naming_movie,
                    stored,
                    free_space,
                },
            );
        }
        Ok(self.movies.get(&key))
    }

    /// Radarr's `ParsingService.GetMovie` over the library; several fitting
    /// is none.
    fn movie_by_name(&self, name: &str) -> Option<i32> {
        match get_movie(&self.identities, name) {
            MovieMatch::Found { movie_id, .. } => Some(movie_id),
            MovieMatch::Ambiguous { movie_ids } => {
                tracing::warn!(name, ?movie_ids, "unable to match movie by title");
                None
            }
            MovieMatch::NotFound => None,
        }
    }

    /// Radarr's `FindByTitle(title, year)`.
    fn movie_by_title(&self, title: &str, year: i32) -> Option<i32> {
        let titles = [title.to_owned()];
        let (candidates, other_titles) = title_candidates(&self.identities, &titles);
        match find_by_title(
            &titles,
            (year > 0).then_some(year),
            &other_titles,
            &candidates,
        ) {
            MovieMatch::Found { movie_id, .. } => Some(movie_id),
            _ => None,
        }
    }

    /// `version`: the extra version the download was grabbed for.
    async fn download_facts<'t>(
        &self,
        tracked: &'t TrackedDownload,
        version: Option<i32>,
    ) -> Result<DownloadFacts<'t>, sqlx::Error> {
        let title = tracked
            .matched_title
            .as_deref()
            .unwrap_or(&tracked.view.title);
        Ok(DownloadFacts {
            tracked,
            parsed: parse_movie_title(title, false),
            grabs: movies::movie_grab_of_download(self.pool, &tracked.view.download_id)
                .await?
                .into_iter()
                .collect(),
            version,
        })
    }

    /// Radarr's `GetMediaFiles(movieId)`: the movie's file and the other
    /// videos in its folder, but for its extra versions' files, recorded
    /// or named so (the API shows the main version only; D186, D192).
    /// `None` for a movie that doesn't exist.
    ///
    /// # Errors
    /// The database's.
    pub async fn list_movie(
        &mut self,
        movie_id: i32,
    ) -> Result<Option<Vec<MovieManualItem>>, sqlx::Error> {
        let versions = movies::movie_versions(self.pool, Some(&[movie_id])).await?;
        let version_files = if versions.is_empty() {
            Vec::new()
        } else {
            movies::movie_version_files(self.pool, &[movie_id]).await?
        };
        let Some(state) = self.movie_state(movie_id, None).await? else {
            return Ok(None);
        };
        let movie_path = PathBuf::from(&state.loaded.row.path);
        let folder_name = movie_path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        let mut items = Vec::new();
        if let Some(file) = &state.stored {
            let path = movie_path.join(&file.relative_path);
            let (formats, score) = file_formats(
                &state.loaded.judge.profile,
                &state.loaded.judge.formats,
                &state.loaded.judge.movie,
                file,
            );
            let size = {
                let path = path.clone();
                tokio::task::spawn_blocking(move || std::fs::metadata(path).map(|meta| meta.len()))
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .and_then(|size| i64::try_from(size).ok())
                    .unwrap_or(file.size)
            };
            items.push(MovieManualItem {
                path,
                relative_path: file.relative_path.clone(),
                folder_name: folder_name.clone(),
                size,
                movie_id: Some(movie_id),
                movie_file_id: Some(file.id),
                release_group: file.release_group.clone(),
                quality: stored_quality(file),
                languages: file.languages.clone(),
                download_id: None,
                custom_formats: formats,
                custom_format_score: score,
                indexer_flags: file.indexer_flags,
                rejections: Vec::new(),
            });
        }
        let stored = state.stored.as_ref().map(|file| file.relative_path.clone());
        let listed = {
            let movie_path = movie_path.clone();
            tokio::task::spawn_blocking(move || list_video_files(&movie_path))
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default()
        };
        for file in listed {
            if stored.as_deref() == Some(file.relative_path.as_str())
                || belongs_to_version(&file, &versions, &version_files)
            {
                continue;
            }
            items.push(MovieManualItem {
                movie_id: Some(movie_id),
                folder_name: folder_name.clone(),
                ..MovieManualItem::bare(&file, file.relative_path.clone())
            });
        }
        Ok(Some(items))
    }

    /// Radarr's `GetMediaFiles(path, downloadId, movieId, filterExistingFiles)`:
    /// a folder's videos (or one file) judged for the movie its name, the
    /// download or `movie_id` gives. Nothing for a path that isn't there.
    ///
    /// # Errors
    /// The database's.
    pub async fn list_path(
        &mut self,
        path: &Path,
        download: Option<&TrackedDownload>,
        movie_id: Option<i32>,
        filter_existing: bool,
    ) -> Result<Vec<MovieManualItem>, sqlx::Error> {
        let facts = match download {
            Some(tracked) => {
                let version = download_version(self.pool, tracked).await?;
                Some(self.download_facts(tracked, version).await?)
            }
            None => None,
        };
        let root = path.to_path_buf();
        let listed = tokio::task::spawn_blocking(move || {
            let metadata = std::fs::metadata(&root).ok()?;
            let files = list_video_files(&root).ok()?;
            Some((metadata.is_dir(), files))
        })
        .await
        .ok()
        .flatten();
        let Some((is_folder, files)) = listed else {
            return Ok(Vec::new());
        };
        let mut items = if is_folder {
            self.process_folder(path, files, facts.as_ref(), movie_id, filter_existing)
                .await?
        } else {
            let mut items = Vec::new();
            for file in files {
                let name = file
                    .path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                items.push(
                    self.process_file(&file, &name, name.clone(), facts.as_ref())
                        .await?,
                );
            }
            items
        };
        if let Some(tracked) = download {
            for item in &mut items {
                item.download_id = Some(tracked.view.download_id.clone());
            }
        }
        Ok(items)
    }

    /// Radarr's `ProcessFolder`, its recursion as a work list: a folder
    /// whose movie is known has all its videos judged for it; else its
    /// own videos are each looked at alone and each subfolder in turn.
    async fn process_folder(
        &mut self,
        root: &Path,
        files: Vec<FoundFile>,
        download: Option<&DownloadFacts<'_>>,
        movie_id: Option<i32>,
        filter_existing: bool,
    ) -> Result<Vec<MovieManualItem>, sqlx::Error> {
        let root_name = folder_name(root);
        let mut items = Vec::new();
        // (the folder's path from the root, its name, the movie given)
        let mut folders = vec![(String::new(), root_name, movie_id)];
        while let Some((prefix, name, given)) = folders.pop() {
            let under: Vec<FoundFile> = files
                .iter()
                .filter(|file| {
                    prefix.is_empty() || file.relative_path.starts_with(&format!("{prefix}/"))
                })
                .cloned()
                .collect();
            let movie = given
                .or_else(|| self.movie_by_name(&name))
                .or_else(|| download.and_then(|facts| facts.tracked.movie_id));
            if let Some(movie_id) = movie {
                items.extend(
                    self.judge_files(movie_id, under, Some(&name), download, filter_existing)
                        .await?,
                );
                continue;
            }
            let inner = |file: &FoundFile| {
                if prefix.is_empty() {
                    file.relative_path.clone()
                } else {
                    file.relative_path[prefix.len() + 1..].to_owned()
                }
            };
            let direct: Vec<&FoundFile> = under
                .iter()
                .filter(|file| !inner(file).contains('/'))
                .collect();
            if direct.len() > UNJUDGED_ABOVE {
                tracing::warn!(
                    folder = name,
                    "unable to determine movie from folder name and found more than 100 files; skipping parsing"
                );
                items.extend(
                    direct
                        .into_iter()
                        .map(|file| MovieManualItem::bare(file, file.relative_path.clone())),
                );
                continue;
            }
            for file in direct {
                let inner = inner(file);
                items.push(
                    self.process_file(file, &inner, file.relative_path.clone(), download)
                        .await?,
                );
            }
            let subfolders: BTreeSet<String> = under
                .iter()
                .filter_map(|file| {
                    inner(file)
                        .split_once('/')
                        .map(|(folder, _)| folder.to_owned())
                })
                .collect();
            for subfolder in subfolders.into_iter().rev() {
                let path = if prefix.is_empty() {
                    subfolder.clone()
                } else {
                    format!("{prefix}/{subfolder}")
                };
                folders.push((path, subfolder, None));
            }
        }
        Ok(items)
    }

    /// Radarr's `ProcessFile`: the movie from the file's first folder,
    /// then its path, then the download, then its parsed title and year;
    /// unknown when none fits. `inner` is relative to the folder being
    /// looked at, `relative_path` to the root asked for.
    async fn process_file(
        &mut self,
        file: &FoundFile,
        inner: &str,
        relative_path: String,
        download: Option<&DownloadFacts<'_>>,
    ) -> Result<MovieManualItem, sqlx::Error> {
        let first = inner.split(['/', '\\']).next().unwrap_or(inner);
        let movie = self
            .movie_by_name(first)
            .or_else(|| self.movie_by_name(inner))
            .or_else(|| download.and_then(|facts| facts.tracked.movie_id))
            .or_else(|| {
                let parsed = parse_movie_path(inner)?;
                self.movie_by_title(parsed.primary_movie_title(), parsed.year)
            });
        let Some(movie_id) = movie else {
            return Ok(MovieManualItem::unknown_movie(file, relative_path));
        };
        let mut items = self
            .judge_files(movie_id, vec![file.clone()], None, download, false)
            .await?;
        Ok(match items.pop() {
            Some(item) => MovieManualItem {
                relative_path,
                ..item
            },
            None => MovieManualItem::bare(file, relative_path),
        })
    }

    /// The context Radarr's import decisions read for this movie.
    fn context<'s>(
        &'s self,
        state: &'s MovieState,
        folder: Option<&'s ParsedMovieInfo>,
        download: Option<&'s DownloadFacts<'s>>,
        siblings: &'s [PathBuf],
        movie_path: &'s Path,
    ) -> MovieImportContext<'s> {
        MovieImportContext {
            judge: &state.loaded.judge,
            movie_path,
            download: download.and_then(|facts| facts.parsed.as_ref()),
            folder,
            grabs: download.map_or(&[], |facts| facts.grabs.as_slice()),
            history: &state.loaded.history,
            download_id: download.map(|facts| facts.tracked.view.download_id.as_str()),
            other_video_files: siblings.len() > 1,
            siblings,
            free_space: state.free_space,
            minimum_free_space: self.minimum_free_space,
            working_folders: &self.working_folders,
            propers: self.propers,
            naming: &self.naming,
            naming_movie: &state.naming_movie,
            quality_titles: &self.quality_titles,
        }
    }

    /// Radarr's `GetImportDecisions` for files of one movie; with
    /// `filter_existing` its own file is left out. A download's files for
    /// its movie are judged for the version it was grabbed for (D192).
    async fn judge_files(
        &mut self,
        movie_id: i32,
        files: Vec<FoundFile>,
        folder_name: Option<&str>,
        download: Option<&DownloadFacts<'_>>,
        filter_existing: bool,
    ) -> Result<Vec<MovieManualItem>, sqlx::Error> {
        let version = download.and_then(|facts| facts.version_for(movie_id));
        if self.movie_state(movie_id, version).await?.is_none() {
            return Ok(files
                .iter()
                .map(|file| MovieManualItem::unknown_movie(file, file.relative_path.clone()))
                .collect());
        }
        let state = &self.movies[&(movie_id, version)];
        let movie_path = PathBuf::from(&state.loaded.row.path);
        let stored = state
            .stored
            .as_ref()
            .map(|file| movie_path.join(&file.relative_path));
        let files: Vec<FoundFile> = files
            .into_iter()
            .filter(|file| !filter_existing || stored.as_ref() != Some(&file.path))
            .collect();
        let folder = folder_name.and_then(|name| {
            parse_movie_title(&name.replace("_UNPACK_", "").replace("_FAILED_", ""), false)
        });
        let siblings: Vec<PathBuf> = files.iter().map(|file| file.path.clone()).collect();
        let context = self.context(state, folder.as_ref(), download, &siblings, &movie_path);
        Ok(files
            .into_iter()
            .map(|file| {
                let relative = file.relative_path.clone();
                let decision = decide_movie_file(&context, file);
                MovieManualItem::of_decision(decision, movie_id, relative, folder_name)
            })
            .collect())
    }

    /// Radarr's `ReprocessItem`: the file judged for the chosen movie with
    /// the user's choices; a quality left unknown, languages left unknown
    /// and a release group left empty are read from the name. `None` for a
    /// movie that doesn't exist.
    ///
    /// # Errors
    /// The database's.
    pub async fn reprocess(
        &mut self,
        request: &Reprocess,
    ) -> Result<Option<MovieManualItem>, sqlx::Error> {
        let tracked = match request
            .download_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
        {
            Some(id) => {
                downloads::tracked_download_by_download_id(
                    self.pool,
                    denkeeper_profiles::Library::Movies,
                    id,
                )
                .await?
            }
            None => None,
        };
        let facts = match &tracked {
            Some(tracked) => {
                let version = download_version(self.pool, tracked).await?;
                Some(self.download_facts(tracked, version).await?)
            }
            None => None,
        };
        let version = facts
            .as_ref()
            .and_then(|facts| facts.version_for(request.movie_id));
        if self.movie_state(request.movie_id, version).await?.is_none() {
            return Ok(None);
        }
        let state = &self.movies[&(request.movie_id, version)];
        let path = PathBuf::from(&request.path);
        let size = {
            let path = path.clone();
            tokio::task::spawn_blocking(move || std::fs::metadata(path).map(|meta| meta.len()))
                .await
                .ok()
                .and_then(Result::ok)
                .and_then(|size| i64::try_from(size).ok())
                .unwrap_or(0)
        };
        let chosen = chosen(state, request);
        let movie_path = PathBuf::from(&state.loaded.row.path);
        let siblings = vec![path.clone()];
        let context = self.context(state, None, facts.as_ref(), &siblings, &movie_path);
        let file = FoundFile {
            relative_path: file_name(&path),
            path: path.clone(),
            size,
            modified: None,
        };
        let decision = decide_chosen_movie_file(&context, file, &chosen);
        let relative = path
            .parent()
            .and_then(|parent| path.strip_prefix(parent).ok())
            .map_or_else(
                || request.path.clone(),
                |rest| rest.to_string_lossy().into_owned(),
            );
        let mut item = MovieManualItem::of_decision(decision, request.movie_id, relative, None);
        item.download_id.clone_from(&request.download_id);
        Ok(Some(item))
    }
}

/// One item of `POST /api/v3/manualimport`.
#[derive(Debug, Clone, Default)]
pub struct Reprocess {
    pub path: String,
    pub movie_id: i32,
    pub quality: Option<MovieQualityModel>,
    /// Radarr language ids.
    pub languages: Option<Vec<i32>>,
    pub release_group: Option<String>,
    pub download_id: Option<String>,
    pub indexer_flags: i32,
}

/// The user's choices over what the name says (Radarr's `ReprocessItem`):
/// an unknown quality is read from the path; unknown languages too, else
/// the movie's own language.
fn chosen(state: &MovieState, request: &Reprocess) -> ChosenMovieFile {
    let quality = request
        .quality
        .filter(|quality| quality.quality != MovieQuality::UNKNOWN)
        .unwrap_or_else(|| parse_movie_quality(&request.path));
    let unknown = |languages: &[i32]| {
        languages.len() <= 1
            && languages
                .first()
                .is_none_or(|id| *id == MovieLanguage::UNKNOWN.id)
    };
    let languages = match &request.languages {
        Some(languages) if !unknown(languages) => languages.clone(),
        _ => {
            let parsed: Vec<i32> = parse_movie_languages(&request.path)
                .iter()
                .map(|language| language.id)
                .collect();
            if unknown(&parsed) {
                vec![state.loaded.judge.movie.original_language]
            } else {
                parsed
            }
        }
    };
    ChosenMovieFile {
        quality: Some(quality),
        languages: Some(languages),
        release_group: request
            .release_group
            .clone()
            .filter(|group| !group.trim().is_empty())
            .or_else(|| parse_movie_release_group(&request.path)),
        indexer_flags: Some(request.indexer_flags),
    }
}

/// A stored file's quality as a model.
fn stored_quality(file: &MovieFileRow) -> MovieQualityModel {
    let mut model = MovieQualityModel {
        quality: MovieQuality::find_by_id(file.quality_id).unwrap_or(MovieQuality::UNKNOWN),
        ..MovieQualityModel::default()
    };
    model.revision.version = i32::from(file.revision_version);
    model.revision.real = i32::from(file.revision_real);
    model.revision.is_repack = file.revision_is_repack;
    model
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn file_name(path: &Path) -> String {
    folder_name(path)
}

/// One file of a `ManualImport` command (Radarr's `ManualImportFile`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ImportFile {
    path: String,
    folder_name: Option<String>,
    movie_id: i32,
    quality: Option<Value>,
    languages: Option<Vec<Value>>,
    release_group: Option<String>,
    indexer_flags: i32,
    download_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ImportBody {
    files: Vec<ImportFile>,
    /// Radarr's `ImportMode`: `auto`, `move` or `copy`.
    import_mode: Option<String>,
}

/// Whether a `ManualImport` body is Radarr's: its files name movies, not
/// series.
#[must_use]
pub fn is_movie_import(body: &Value) -> bool {
    let files = body
        .as_object()
        .and_then(|body| {
            body.iter()
                .find(|(key, _)| key.eq_ignore_ascii_case("files"))
                .map(|(_, files)| files)
        })
        .and_then(Value::as_array);
    let named = |file: &Value, field: &str| {
        file.as_object().is_some_and(|file| {
            file.iter().any(|(key, value)| {
                key.eq_ignore_ascii_case(field) && value.as_i64().is_some_and(|id| id != 0)
            })
        })
    };
    files.is_some_and(|files| {
        files
            .iter()
            .any(|file| named(file, "movieId") && !named(file, "seriesId"))
    })
}

/// Radarr's `ImportMode`: `None` is `auto`.
fn import_mode(text: Option<&str>) -> Option<Mode> {
    match text.map(str::to_ascii_lowercase).as_deref() {
        Some("move") => Some(Mode::Move),
        Some("copy") => Some(Mode::Copy),
        _ => None,
    }
}

impl MovieManualImport<'_> {
    /// Imports one picked file (Radarr's `ManualImportService.Execute` for
    /// one file, then `ImportApprovedMovie`). `version` is the extra
    /// version a download of the movie was grabbed for: the file becomes
    /// that version's, as the download's import would make it (D186,
    /// D192). A file of one of the movie's versions, already in its
    /// folder, isn't taken. `Ok(Err(reason))` when it couldn't be.
    async fn import_one(
        &mut self,
        file: &ImportFile,
        mode: Option<Mode>,
        tracked: Option<&TrackedDownload>,
        version: Option<i32>,
    ) -> Result<Result<i32, String>, sqlx::Error> {
        let path = PathBuf::from(&file.path);
        let size = {
            let path = path.clone();
            tokio::task::spawn_blocking(move || std::fs::metadata(path).map(|meta| meta.len()))
                .await
                .ok()
                .and_then(Result::ok)
        };
        let Some(size) = size.and_then(|size| i64::try_from(size).ok()) else {
            return Ok(Err(format!("File not found: {}", file.path)));
        };
        let facts = match tracked {
            Some(tracked) => Some(self.download_facts(tracked, version).await?),
            None => None,
        };
        // Fresh: an earlier file of the command may have changed it.
        let key = (file.movie_id, version);
        self.movies.remove(&key);
        if self.movie_state(file.movie_id, version).await?.is_none() {
            return Ok(Err(format!("Movie {} not found", file.movie_id)));
        }
        let state = &self.movies[&key];
        let movie_path = PathBuf::from(&state.loaded.row.path);
        let existing_file = !state.loaded.row.path.is_empty()
            && path != movie_path
            && path.starts_with(&movie_path);
        // A version's file stays the version's (D192): made the main file
        // it would be in both, and the next import of either would recycle
        // the other's.
        if existing_file {
            let versions = movies::movie_versions(self.pool, Some(&[file.movie_id])).await?;
            if !versions.is_empty() {
                let version_files =
                    movies::movie_version_files(self.pool, &[file.movie_id]).await?;
                let in_folder = FoundFile {
                    relative_path: path
                        .strip_prefix(&movie_path)
                        .map(|relative| relative.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    path: path.clone(),
                    size,
                    modified: None,
                };
                if belongs_to_version(&in_folder, &versions, &version_files) {
                    return Ok(Err(
                        "File is an extra version's file of the movie".to_owned()
                    ));
                }
            }
        }
        let folder_name = file
            .folder_name
            .as_deref()
            .filter(|name| !name.trim().is_empty());
        let folder = folder_name.and_then(|name| parse_movie_title(name, false));
        let mut quality = parse_movie_quality(&file.path);
        if let Some(given) = &file.quality {
            let mut chosen = quality;
            crate::api::movie_release_routes::overridden_quality(&mut chosen, given);
            if chosen.quality != MovieQuality::UNKNOWN {
                quality = chosen;
            }
        }
        // Radarr: the user's languages when each is a real one.
        let languages: Option<Vec<i32>> = file
            .languages
            .as_ref()
            .map(|languages| {
                languages
                    .iter()
                    .filter_map(|language| language.get("id")?.as_i64())
                    .filter_map(|id| i32::try_from(id).ok())
                    .collect::<Vec<i32>>()
            })
            .filter(|ids| {
                !ids.is_empty() && ids.iter().all(|id| MovieLanguage::by_id(*id).is_some())
            });
        let chosen = ChosenMovieFile {
            quality: Some(quality),
            languages,
            release_group: file
                .release_group
                .clone()
                .filter(|group| !group.trim().is_empty()),
            indexer_flags: Some(file.indexer_flags),
        };
        let siblings = vec![path.clone()];
        let context = self.context(
            state,
            folder.as_ref(),
            facts.as_ref(),
            &siblings,
            &movie_path,
        );
        // The download's own relative path, for its file rows.
        let relative_path = tracked
            .and_then(|tracked| path.strip_prefix(&tracked.view.output_path).ok())
            .map(|relative| relative.to_string_lossy().into_owned())
            .filter(|relative| !relative.is_empty())
            .unwrap_or_else(|| file_name(&path));
        let found = FoundFile {
            relative_path,
            path: path.clone(),
            size,
            modified: None,
        };
        // Radarr imports what the user picked without the specifications.
        let mut decision = decide_chosen_movie_file(&context, found, &chosen);
        decision.outcome = Outcome::Approved;
        if existing_file && tracked.is_none() {
            let relative = path
                .strip_prefix(&movie_path)
                .map(|relative| relative.to_string_lossy().into_owned())
                .unwrap_or_default();
            return record_in_place(self.pool, &state.loaded, &decision, &relative)
                .await
                .map(Ok);
        }
        // Radarr's `ImportMode.Auto`: the download's own way, else a move.
        let mode = match mode {
            Some(Mode::Copy) if self.copy_using_hardlinks => Mode::HardlinkOrCopy,
            Some(mode) => mode,
            None => tracked.map_or(Mode::Move, |tracked| {
                download_mode(tracked, self.copy_using_hardlinks)
            }),
        }
        .strict(self.hardlinks_only);
        let client = match tracked {
            Some(tracked) => downloads::download_client(self.pool, tracked.download_client_id)
                .await?
                .map(|client| (client.definition.implementation, client.definition.name)),
            None => None,
        };
        let placement = Placement {
            tracked,
            folder_name,
            loaded: &state.loaded,
            naming: &self.naming,
            naming_movie: &state.naming_movie,
            quality_titles: &self.quality_titles,
            mode,
            client,
            extras_recursive: folder_name.is_some(),
            copy_using_hardlinks: self.copy_using_hardlinks,
        };
        placement.import(self.pool, &decision).await
    }
}

/// Radarr's `ImportApprovedMovie` for a file already in the movie's
/// folder (not a new download): recorded where it is, in place of the
/// movie's file (history `movieFileDeleted`, `ManualOverride`; the file
/// itself stays on disk). A movie keeps one file, so the replaced row goes
/// whatever its path (D151).
async fn record_in_place(
    pool: &PgPool,
    loaded: &LoadedMovie,
    decision: &MovieFileDecision,
    relative_path: &str,
) -> Result<i32, sqlx::Error> {
    let movie = &loaded.row;
    let old = movies::movie_files(pool, Some(&[movie.id]), None)
        .await?
        .into_iter()
        .next();
    let revision = decision.quality.revision;
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    if let Some(old) = &old
        && movies::delete_movie_files(&mut *transaction, &[old.id]).await? > 0
    {
        crate::api::movie_file_routes::deleted_history(
            &mut transaction,
            &movie.path,
            old,
            "ManualOverride",
        )
        .await?;
    }
    let file_id = NewMovieFile {
        movie_id: movie.id,
        relative_path: relative_path.to_owned(),
        size: decision.file.size,
        scene_name: decision.scene_name.clone(),
        release_group: decision.release_group.clone(),
        edition: decision.edition.clone(),
        original_file_path: None,
        indexer_flags: decision.indexer_flags,
        indexer: decision.indexer.clone(),
        quality_id: decision.quality.quality.id,
        revision_version: i16::try_from(revision.version).unwrap_or(1),
        revision_real: i16::try_from(revision.real).unwrap_or(0),
        revision_is_repack: revision.is_repack,
        languages: decision.languages.clone(),
    }
    .insert(&mut transaction)
    .await?;
    transaction.commit().await?;
    tracing::info!(
        movie_id = movie.id,
        file = relative_path,
        "movie file recorded in place"
    );
    Ok(file_id)
}

/// What one tracked download gave in a command.
struct DownloadImports {
    tracked: TrackedDownload,
    imported: usize,
}

/// The `ManualImport` command for movies (Radarr's
/// `ManualImportService.Execute`): each picked file placed and recorded
/// as an import would, at the quality, languages and group chosen; a
/// download with a file imported is then `imported` (D151).
///
/// # Errors
/// A body without files, the database, or every file failing.
pub async fn run_movie_manual_import(pool: &PgPool, command: &Command) -> HandlerResult {
    let body: ImportBody = denkeeper_api::case_insensitive::from_value(command.body.clone())
        .map_err(|error| CommandError::new(format!("Invalid ManualImport body: {error}")))?;
    if body.files.is_empty() {
        return Err(CommandError::new("ManualImport needs files".to_owned()));
    }
    import_files(pool, &body.files, import_mode(body.import_mode.as_deref())).await
}

/// Imports each file; see [`run_movie_manual_import`]. One file per movie,
/// as Radarr's `ImportApprovedMovie` imports one: a later file for a movie
/// already imported in the command is skipped. A download grabbed for an
/// extra version imports into the version (D192), one file per version.
async fn import_files(pool: &PgPool, files: &[ImportFile], mode: Option<Mode>) -> HandlerResult {
    let database = |error: sqlx::Error| CommandError::new(format!("Database error: {error}"));
    let mut manual = MovieManualImport::load(pool).await.map_err(database)?;
    let mut imported = 0;
    let mut failures = Vec::new();
    // (movie, version) imported.
    let mut done_movies: Vec<(i32, Option<i32>)> = Vec::new();
    let mut by_download: Vec<DownloadImports> = Vec::new();
    for file in files {
        let tracked = match file
            .download_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
        {
            Some(id) => downloads::tracked_download_by_download_id(
                pool,
                denkeeper_profiles::Library::Movies,
                id,
            )
            .await
            .map_err(database)?,
            None => None,
        };
        let version = match &tracked {
            Some(tracked) if tracked.movie_id == Some(file.movie_id) => {
                download_version(pool, tracked).await.map_err(database)?
            }
            _ => None,
        };
        if done_movies.contains(&(file.movie_id, version)) {
            failures.push(format!("{}: Movie has already been imported", file.path));
            continue;
        }
        match manual
            .import_one(file, mode, tracked.as_ref(), version)
            .await
            .map_err(database)?
        {
            Ok(file_id) => {
                imported += 1;
                done_movies.push((file.movie_id, version));
                tracing::info!(path = %file.path, file_id, "movie manually imported");
                if let Some(tracked) = tracked {
                    match by_download
                        .iter_mut()
                        .find(|entry| entry.tracked.id == tracked.id)
                    {
                        Some(entry) => entry.imported += 1,
                        None => by_download.push(DownloadImports {
                            tracked,
                            imported: 1,
                        }),
                    }
                }
            }
            Err(reason) => {
                tracing::warn!(path = %file.path, %reason, "movie manual import failed");
                failures.push(format!("{}: {reason}", file.path));
            }
        }
    }
    for entry in by_download {
        // Radarr: the folder goes once only samples are left, when the
        // client lets its files move (D89); the download is imported.
        if entry.tracked.view.can_move_files {
            source_folder::delete_if_done(pool, Path::new(&entry.tracked.view.output_path))
                .await
                .map_err(database)?;
        }
        if entry.imported > 0 {
            downloads::set_import_outcome(pool, entry.tracked.id, "imported", "ok", &[])
                .await
                .map_err(database)?;
            tracing::info!(title = %entry.tracked.view.title, "movie download imported by hand");
        }
    }
    let total = files.len();
    if imported == 0 {
        return Err(CommandError::new(format!(
            "No files imported: {}",
            failures.join("; ")
        )));
    }
    Ok(Some(if failures.is_empty() {
        format!("Manually imported {imported} files")
    } else {
        format!(
            "Manually imported {imported} of {total} files; {}",
            failures.join("; ")
        )
    }))
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ScanBody {
    path: String,
    download_client_id: Option<String>,
    import_mode: Option<String>,
}

/// `DownloadedMoviesScan` (Radarr's `DownloadedMovieCommandService`, the
/// command download clients' scripts send): the path's files judged as an
/// import judges them, the approved ones imported as `ManualImport`
/// imports a pick, the biggest first for each movie. With
/// `downloadClientId` of a known download, its movie and grab decide.
///
/// # Errors
/// No path, a path that isn't there, the database, or nothing imported.
pub async fn run_downloaded_movies_scan(pool: &PgPool, command: &Command) -> HandlerResult {
    let body: ScanBody = denkeeper_api::case_insensitive::from_value(command.body.clone())
        .map_err(|error| {
            CommandError::new(format!("Invalid DownloadedMoviesScan body: {error}"))
        })?;
    let path = body.path.trim().to_owned();
    if path.is_empty() {
        return Err(CommandError::new("A path must be provided".to_owned()));
    }
    let exists = {
        let path = path.clone();
        tokio::task::spawn_blocking(move || Path::new(&path).exists())
            .await
            .unwrap_or(false)
    };
    if !exists {
        tracing::warn!(%path, "folder or file to scan doesn't exist");
        return Err(CommandError::new(format!(
            "Folder/File specified for import scan [{path}] doesn't exist"
        )));
    }
    let database = |error: sqlx::Error| CommandError::new(format!("Database error: {error}"));
    let tracked = match body
        .download_client_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
    {
        Some(id) => {
            let found = downloads::tracked_download_by_download_id(
                pool,
                denkeeper_profiles::Library::Movies,
                id,
            )
            .await
            .map_err(database)?;
            if found.is_none() {
                tracing::warn!(download_id = id, %path, "scan for an unknown download; importing as a folder");
            }
            found
        }
        None => None,
    };
    let mut manual = MovieManualImport::load(pool).await.map_err(database)?;
    let mut items = manual
        .list_path(Path::new(&path), tracked.as_ref(), None, true)
        .await
        .map_err(database)?;
    // Radarr's `ImportApprovedMovie` order: the biggest first.
    items.sort_by_key(|item| std::cmp::Reverse(item.size));
    let mut files = Vec::new();
    let mut rejected = Vec::new();
    for item in items {
        match item.movie_id {
            Some(movie_id) if item.rejections.is_empty() => files.push(ImportFile {
                path: item.path.to_string_lossy().into_owned(),
                folder_name: item.folder_name,
                movie_id,
                quality: Some(crate::api::movie_release_routes::quality_json(
                    &item.quality,
                )),
                languages: Some(crate::api::movie_history_routes::languages_json(
                    &item.languages,
                )),
                release_group: item.release_group,
                indexer_flags: item.indexer_flags,
                download_id: tracked
                    .as_ref()
                    .map(|tracked| tracked.view.download_id.clone()),
            }),
            _ => rejected.push(format!(
                "{}: {}",
                item.relative_path,
                if item.rejections.is_empty() {
                    "Unknown Movie".to_owned()
                } else {
                    item.rejections.join("; ")
                }
            )),
        }
    }
    if files.is_empty() {
        return Err(CommandError::new(if rejected.is_empty() {
            format!("No video files found in {path}")
        } else {
            format!("Nothing imported: {}", rejected.join(" | "))
        }));
    }
    let mode = import_mode(body.import_mode.as_deref());
    let message = import_files(pool, &files, mode).await?;
    // Radarr's `ProcessFolder`: a folder imported by moving goes once only
    // samples are left (D89).
    let moving = match mode {
        Some(Mode::Move) => true,
        Some(_) => false,
        None => tracked
            .as_ref()
            .is_none_or(|tracked| tracked.view.can_move_files),
    };
    if moving {
        source_folder::delete_if_done(pool, Path::new(&path))
            .await
            .map_err(database)?;
    }
    Ok(Some(match (message, rejected.is_empty()) {
        (Some(message), true) => message,
        (Some(message), false) => format!("{message}; not imported: {}", rejected.join(" | ")),
        (None, _) => format!("Not imported: {}", rejected.join(" | ")),
    }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn movie_bodies_are_told_from_series_bodies() {
        assert!(is_movie_import(
            &json!({"files": [{"path": "/x.mkv", "movieId": 3}]})
        ));
        assert!(is_movie_import(
            &json!({"Files": [{"path": "/x.mkv", "MovieId": 3}]})
        ));
        assert!(!is_movie_import(
            &json!({"files": [{"path": "/x.mkv", "seriesId": 3, "episodeIds": [1]}]})
        ));
        assert!(!is_movie_import(&json!({"files": []})));
    }

    #[test]
    fn import_modes_read_back() {
        let mode = import_mode(Some("Copy"));
        assert_eq!(mode, Some(Mode::Copy));
        assert_eq!(import_mode(Some("auto")), None);
    }
}
