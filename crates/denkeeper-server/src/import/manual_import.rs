//! Manual import (upstream's `ManualImportService`): the video files of a
//! folder, a download or a series, each judged as an import would judge
//! it, so the user can pick what to import and fix what was read wrong
//! (D62); the `ManualImport` command importing what was picked (D63);
//! and `DownloadedEpisodesScan`, importing what a folder holds without a
//! user picking (D68).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{Command, CommandError, HandlerResult};
use denkeeper_db::downloads::{self, TrackedDownload, TrackedState};
use denkeeper_db::history;
use denkeeper_db::library::{self, StoredFile};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_matching::find_series::{IndexerIds, SeriesMatch, find_series};
use denkeeper_matching::library::{SeriesIdentity, SeriesLibrary};
use denkeeper_parser::language::Language;
use denkeeper_parser::language_parser::parse_languages;
use denkeeper_parser::parsed_episode_info::ParsedEpisodeInfo;
use denkeeper_parser::quality::{Quality, QualityModel};
use denkeeper_parser::quality_parser::parse_quality;
use denkeeper_parser::release_group_parser::parse_release_group;
use denkeeper_parser::title_parser::{clean_series_title, parse_path, parse_title};
use serde::Deserialize;
use serde_json::Value;

use crate::folders::Folders;
use crate::import::import_decision::{
    FileDecision, ImportContext, Outcome, decide_chosen, decide_file,
};
use crate::import::import_download::{
    Placement, download_mode, import_complete_notice, stored_files,
};
use crate::import::manual_command::{
    DownloadedScan, ScannedFolder, database_error, import_mode, import_summary, scan_summary,
};
use crate::import::media_files::{FoundFile, list_video_files};
use crate::import::source_folder;
use crate::import::transfer::Mode;
use crate::media_info::MediaInfos;
use crate::notifications::notice_builder;
use crate::search::languages::original_language;
use crate::search::profile_specs::file_quality;
use crate::search::series_judge::{SeriesJudge, indexer_flags_of};

/// Upstream's limit: a folder of more files than this, for no known
/// series, is listed without judging them.
const UNJUDGED_ABOVE: usize = 100;

/// One file as manual import shows it (upstream's `ManualImportItem`).
#[derive(Debug, Clone, PartialEq)]
pub struct ManualItem {
    pub path: PathBuf,
    /// Relative to the folder asked for.
    pub relative_path: String,
    /// The folder the series was read from.
    pub folder_name: Option<String>,
    pub size: i64,
    pub series_id: Option<i32>,
    /// Set when the episodes are of one season.
    pub season_number: Option<i32>,
    pub episode_ids: Vec<i32>,
    /// The library file this is (a series' own listing).
    pub episode_file_id: Option<i32>,
    pub release_group: Option<String>,
    pub quality: QualityModel,
    pub languages: Vec<Language>,
    pub download_id: Option<String>,
    pub custom_formats: Vec<(i32, String)>,
    pub custom_format_score: i32,
    pub indexer_flags: i32,
    /// Upstream's `ReleaseType` name.
    pub release_type: &'static str,
    /// The messages of [`crate::import::import_decision::rejection_reason`].
    pub rejections: Vec<String>,
}

impl ManualItem {
    fn bare(path: &Path, relative_path: String, size: i64) -> Self {
        Self {
            path: path.to_path_buf(),
            relative_path,
            folder_name: None,
            size,
            series_id: None,
            season_number: None,
            episode_ids: Vec::new(),
            episode_file_id: None,
            release_group: None,
            quality: QualityModel::new(Quality::UNKNOWN),
            languages: vec![Language::UNKNOWN],
            download_id: None,
            custom_formats: Vec::new(),
            custom_format_score: 0,
            indexer_flags: 0,
            release_type: "unknown",
            rejections: Vec::new(),
        }
    }

    /// What the name says, for a file no series could be found for.
    fn unknown_series(file: &FoundFile, relative_path: String, rejection: String) -> Self {
        let path = file.path.to_string_lossy();
        Self {
            release_group: parse_release_group(&path),
            quality: parse_quality(&path),
            languages: parse_languages(&path),
            rejections: vec![rejection],
            ..Self::bare(&file.path, relative_path, file.size)
        }
    }
}

/// Why a file of a series version can't be manually imported: made a
/// main file, its path would be in both tables, the next main upgrade
/// would recycle it and a rename would strip its ending (D186, D192).
const VERSION_FILE: &str = "File is an extra version's file of the series";

/// A series' judge and what its decisions need, loaded once per request.
struct SeriesState {
    judge: SeriesJudge,
    stored: Vec<StoredFile>,
    series_path: String,
    free_space: Option<i64>,
    /// The series' extra versions and their recorded files (D186).
    versions: Vec<library::SeriesVersionRow>,
    version_files: Vec<library::EpisodeVersionFile>,
}

impl SeriesState {
    /// Whether `path`, inside the series folder, is an extra version's
    /// file: recorded as one, or named with a version's ending.
    fn is_version_file(&self, path: &Path) -> bool {
        if self.versions.is_empty() {
            return false;
        }
        path.strip_prefix(&self.series_path)
            .ok()
            .and_then(Path::to_str)
            .is_some_and(|relative| {
                crate::import::episode_version_files::version_of_found(
                    relative,
                    &self.versions,
                    &self.version_files,
                )
                .is_some()
            })
    }
}

/// One listing or reprocessing: the library's titles, the settings
/// decisions read, and each series loaded once.
pub struct ManualImport<'a> {
    pool: &'a PgPool,
    identities: Vec<SeriesIdentity>,
    working_folders: Vec<String>,
    minimum_free_space: Option<i64>,
    /// Analyse video files: files already in the library are read with
    /// ffprobe too (D241).
    analyse_existing: bool,
    series: HashMap<i32, SeriesState>,
}

/// What a download brings to its files.
struct DownloadFacts<'a> {
    tracked: &'a TrackedDownload,
    /// Its title, parsed.
    parsed: Option<ParsedEpisodeInfo>,
    grabbed_episode_ids: Vec<i32>,
    indexer_flags: i32,
}

/// How a name matched the library.
enum NameMatch {
    Found(i32),
    Ambiguous(Vec<String>),
    None,
}

impl<'a> ManualImport<'a> {
    /// # Errors
    /// The database.
    pub async fn load(pool: &'a PgPool) -> Result<Self, sqlx::Error> {
        let working_folders = denkeeper_db::client_settings::download_client_settings(pool)
            .await?
            .download_client_working_folders
            .split('|')
            .map(str::to_owned)
            .collect();
        let media = crate::media_settings::media_management(pool).await?;
        Ok(Self {
            pool,
            identities: library::series_identities(pool).await?,
            working_folders,
            minimum_free_space: (!media.skip_free_space_check_when_importing)
                .then(|| crate::media_settings::minimum_free_space_bytes(&media)),
            analyse_existing: media.enable_media_info,
            series: HashMap::new(),
        })
    }

    async fn series_state(&mut self, series_id: i32) -> Result<Option<&SeriesState>, sqlx::Error> {
        if !self.series.contains_key(&series_id) {
            let Some((series_path, _)) = library::series_location(self.pool, series_id).await?
            else {
                return Ok(None);
            };
            let Some(judge) = SeriesJudge::load(self.pool, series_id, &[]).await? else {
                return Ok(None);
            };
            let stored = library::series_files(self.pool, series_id).await?;
            let versions = library::series_versions(self.pool, Some(&[series_id])).await?;
            let version_files = if versions.is_empty() {
                Vec::new()
            } else {
                library::episode_version_files(self.pool, series_id, None).await?
            };
            let free = {
                let path = series_path.clone();
                tokio::task::spawn_blocking(move || crate::disk::free_space(&path))
                    .await
                    .ok()
                    .flatten()
            };
            self.series.insert(
                series_id,
                SeriesState {
                    judge,
                    stored,
                    series_path,
                    free_space: free,
                    versions,
                    version_files,
                },
            );
        }
        Ok(self.series.get(&series_id))
    }

    /// Upstream's `ParsingService.GetSeriesMatch` over a name: as a
    /// release title when it parses, else by its clean title.
    fn series_by_name(&self, name: &str) -> NameMatch {
        let titles = |ids: &[i32]| {
            ids.iter()
                .filter_map(|id| self.identities.iter().find(|identity| identity.id == *id))
                .map(|identity| identity.title.clone())
                .collect::<Vec<_>>()
        };
        if let Some(parsed) = parse_title(name) {
            return match find_series(&self.identities, &parsed, &IndexerIds::default(), None) {
                SeriesMatch::Found { series_id, .. } => NameMatch::Found(series_id),
                SeriesMatch::Ambiguous { series_ids } => NameMatch::Ambiguous(titles(&series_ids)),
                SeriesMatch::NotFound => NameMatch::None,
            };
        }
        self.by_clean_title(name)
    }

    /// Upstream's `FindAllByTitle`: the clean title, or the original one.
    fn by_clean_title(&self, title: &str) -> NameMatch {
        let clean = clean_series_title(title);
        if clean.is_empty() {
            return NameMatch::None;
        }
        let found: Vec<i32> = self
            .identities
            .iter()
            .filter(|identity| {
                identity.clean_title == clean
                    || identity.clean_original_title.as_deref() == Some(clean.as_str())
            })
            .map(|identity| identity.id)
            .collect();
        match found.as_slice() {
            [] => NameMatch::None,
            [one] => NameMatch::Found(*one),
            many => NameMatch::Ambiguous(
                many.iter()
                    .filter_map(|id| self.identities.iter().find(|identity| identity.id == *id))
                    .map(|identity| identity.title.clone())
                    .collect(),
            ),
        }
    }

    async fn download_facts<'t>(
        &self,
        tracked: &'t TrackedDownload,
    ) -> Result<DownloadFacts<'t>, sqlx::Error> {
        let grabbed = history::grabbed_history(self.pool, &tracked.view.download_id).await?;
        Ok(DownloadFacts {
            tracked,
            parsed: parse_title(
                tracked
                    .matched_title
                    .as_deref()
                    .unwrap_or(&tracked.view.title),
            ),
            grabbed_episode_ids: grabbed.iter().map(|row| row.episode_id).collect(),
            indexer_flags: grabbed
                .first()
                .and_then(|grab| grab.data.get("indexerFlags")?.as_str())
                .and_then(indexer_flags_of)
                .unwrap_or(0),
        })
    }

    /// `GET /manualimport?folder=` or `?downloadIds=`: a folder's (or a
    /// single file's) video files. `download` is the download it belongs to.
    ///
    /// # Errors
    /// The database.
    pub async fn list_path(
        &mut self,
        path: &Path,
        download: Option<&TrackedDownload>,
        series_id: Option<i32>,
        filter_existing: bool,
    ) -> Result<Vec<ManualItem>, sqlx::Error> {
        let facts = match download {
            Some(tracked) => Some(self.download_facts(tracked).await?),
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
            let name = folder_name(path);
            self.process_folder(&name, "", files, facts.as_ref(), series_id, filter_existing)
                .await?
        } else {
            let mut items = Vec::new();
            for file in files {
                let relative = file
                    .path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                items.push(
                    self.process_file(&file, &relative, facts.as_ref(), series_id)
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

    /// Upstream's `ProcessFolder`. `files` are the video files under the
    /// folder, relative to the root asked for; `prefix` is the folder's
    /// own relative path ('' for the root).
    fn process_folder<'s>(
        &'s mut self,
        name: &'s str,
        prefix: &'s str,
        files: Vec<FoundFile>,
        download: Option<&'s DownloadFacts<'s>>,
        series_id: Option<i32>,
        filter_existing: bool,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Vec<ManualItem>, sqlx::Error>> + Send + 's>,
    > {
        Box::pin(async move {
            let series_id = series_id
                .or_else(|| match self.series_by_name(name) {
                    NameMatch::Found(id) => Some(id),
                    _ => None,
                })
                .or_else(|| download.and_then(|facts| facts.tracked.series_id));
            if let Some(series_id) = series_id {
                let folder_info = parse_title(name);
                let parsed = download
                    .and_then(|facts| facts.parsed.clone())
                    .or(folder_info);
                return self
                    .judge_files(
                        series_id,
                        files,
                        Some(name),
                        parsed.as_ref(),
                        download,
                        filter_existing,
                    )
                    .await;
            }
            if files.len() > UNJUDGED_ABOVE {
                tracing::warn!(
                    folder = name,
                    "unable to determine series from folder name and found more than 100 files; skipping parsing"
                );
                return Ok(files
                    .iter()
                    .map(|file| ManualItem::bare(&file.path, file.relative_path.clone(), file.size))
                    .collect());
            }
            // Files here, then each subfolder on its own.
            let mut items = Vec::new();
            let mut subfolders: BTreeMap<String, Vec<FoundFile>> = BTreeMap::new();
            for file in files {
                let inner = strip_prefix(&file.relative_path, prefix).to_owned();
                match inner.split_once('/') {
                    Some((folder, _)) => {
                        subfolders.entry(folder.to_owned()).or_default().push(file)
                    }
                    None => items.push(self.process_file(&file, &inner, download, None).await?),
                }
            }
            for (folder, files) in subfolders {
                let prefix = if prefix.is_empty() {
                    folder.clone()
                } else {
                    format!("{prefix}/{folder}")
                };
                items.extend(
                    self.process_folder(&folder, &prefix, files, download, None, filter_existing)
                        .await?,
                );
            }
            Ok(items)
        })
    }

    /// Upstream's `ProcessFile`: the series from the file's first folder,
    /// then its whole relative path, then the download, then the parsed
    /// series title; unknown when none fits. `inner` is the path relative
    /// to the folder being processed.
    async fn process_file(
        &mut self,
        file: &FoundFile,
        inner: &str,
        download: Option<&DownloadFacts<'_>>,
        series_id: Option<i32>,
    ) -> Result<ManualItem, sqlx::Error> {
        let mut ambiguous: Option<Vec<String>> = None;
        let mut found = series_id;
        let mut consider = |matched: NameMatch, found: &mut Option<i32>| match matched {
            NameMatch::Found(id) => *found = Some(id),
            NameMatch::Ambiguous(titles) => {
                if ambiguous.is_none() {
                    ambiguous = Some(titles);
                }
            }
            NameMatch::None => {}
        };
        if found.is_none() {
            let first = inner.split('/').next().unwrap_or(inner);
            consider(self.series_by_name(first), &mut found);
        }
        if found.is_none() {
            consider(self.series_by_name(inner), &mut found);
        }
        if found.is_none() {
            found = download.and_then(|facts| facts.tracked.series_id);
        }
        if found.is_none()
            && let Some(parsed) = parse_path(inner)
        {
            consider(self.by_clean_title(&parsed.series_title), &mut found);
        }
        let Some(series_id) = found else {
            let rejection = ambiguous.map_or_else(
                || "Unknown Series".to_owned(),
                |titles| format!("Multiple series match: {}", titles.join(", ")),
            );
            return Ok(ManualItem::unknown_series(
                file,
                file.relative_path.clone(),
                rejection,
            ));
        };
        let parsed = download.and_then(|facts| facts.parsed.clone());
        let mut items = self
            .judge_files(
                series_id,
                vec![file.clone()],
                None,
                parsed.as_ref(),
                download,
                false,
            )
            .await?;
        Ok(items
            .pop()
            .unwrap_or_else(|| ManualItem::bare(&file.path, file.relative_path.clone(), file.size)))
    }

    /// Upstream's `ImportDecisionMaker.GetImportDecisions` for files of one
    /// series. `parsed` is the download's title or the folder's name.
    async fn judge_files(
        &mut self,
        series_id: i32,
        files: Vec<FoundFile>,
        folder_name: Option<&str>,
        parsed: Option<&ParsedEpisodeInfo>,
        download: Option<&DownloadFacts<'_>>,
        filter_existing: bool,
    ) -> Result<Vec<ManualItem>, sqlx::Error> {
        let analyse_existing = self.analyse_existing;
        let working_folders = self.working_folders.clone();
        let minimum_free_space = self.minimum_free_space;
        let Some(state) = self.series_state(series_id).await? else {
            return Ok(files
                .iter()
                .map(|file| {
                    ManualItem::unknown_series(
                        file,
                        file.relative_path.clone(),
                        "Unknown Series".to_owned(),
                    )
                })
                .collect());
        };
        let series_root = Path::new(&state.series_path);
        let existing: Vec<PathBuf> = state
            .stored
            .iter()
            .map(|stored| series_root.join(&stored.relative_path))
            .collect();
        // A version's file is an existing file too, and never the main
        // one's to take (D192): left out with the main files, else listed
        // as refused.
        let files: Vec<FoundFile> = files
            .into_iter()
            .filter(|file| {
                !filter_existing
                    || !(existing.contains(&file.path) || state.is_version_file(&file.path))
            })
            .collect();
        let folder_info = folder_name.and_then(parse_title);
        let media_info = MediaInfos::read(
            files.iter().map(|file| file.path.clone()).collect(),
            Path::new(&state.series_path),
            analyse_existing,
        )
        .await;
        let context = ImportContext {
            judge: &state.judge,
            files: &state.stored,
            grabbed_episode_ids: download.map_or(&[], |facts| &facts.grabbed_episode_ids),
            download: parsed,
            folder: folder_info.as_ref(),
            single_file: files.len() == 1,
            free_space: state.free_space,
            minimum_free_space,
            indexer_flags: download.map_or(0, |facts| facts.indexer_flags),
            indexer: download.and_then(|facts| facts.tracked.indexer.as_deref()),
            working_folders: &working_folders,
            media_info: &media_info,
        };
        Ok(files
            .into_iter()
            .map(|file| {
                let relative = file.relative_path.clone();
                let version_file = state.is_version_file(&file.path);
                let decision = decide_file(&context, file);
                let mut item = item_of(&state.judge, decision, relative);
                item.folder_name = folder_name.map(str::to_owned);
                if version_file {
                    item.rejections.push(VERSION_FILE.to_owned());
                }
                item
            })
            .collect())
    }

    /// `GET /manualimport?seriesId=`: the series' files, and with no
    /// season, the videos in its folder the library doesn't hold (upstream's
    /// `GetMediaFiles(seriesId, seasonNumber)`), but for its extra versions'
    /// files, recorded or named so (the API shows the main version only;
    /// D186, D192).
    ///
    /// # Errors
    /// The database.
    pub async fn list_series(
        &mut self,
        series_id: i32,
        season_number: Option<i32>,
    ) -> Result<Vec<ManualItem>, sqlx::Error> {
        let rows = library::episode_file_rows(self.pool, Some(series_id), None).await?;
        let Some(state) = self.series_state(series_id).await? else {
            return Ok(Vec::new());
        };
        let series_root = PathBuf::from(&state.series_path);
        let folder = folder_name(&series_root);
        let original = original_language(state.judge.info.original_language.as_deref());
        let mut items = Vec::new();
        for row in rows
            .iter()
            .filter(|row| season_number.is_none_or(|season| row.season_number == season))
        {
            let path = series_root.join(&row.relative_path);
            let languages: Vec<Language> = row
                .languages
                .as_array()
                .map(|languages| {
                    languages
                        .iter()
                        .filter_map(|language| language["id"].as_i64())
                        .filter_map(|id| Language::by_id(i32::try_from(id).ok()?))
                        .collect()
                })
                .unwrap_or_default();
            items.push(ManualItem {
                folder_name: Some(folder.clone()),
                series_id: Some(series_id),
                season_number: Some(row.season_number),
                episode_ids: row.episode_ids.clone(),
                episode_file_id: Some(row.id),
                release_group: row.release_group.clone(),
                quality: file_quality(&row.quality)
                    .unwrap_or_else(|| QualityModel::new(Quality::UNKNOWN)),
                languages: if languages.is_empty() {
                    vec![original]
                } else {
                    languages
                },
                indexer_flags: row.indexer_flags,
                release_type: release_type_static(&row.release_type),
                ..ManualItem::bare(&path, row.relative_path.clone(), row.size)
            });
        }
        if season_number.is_none() {
            let root = series_root.clone();
            let found = tokio::task::spawn_blocking(move || list_video_files(&root))
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
            let left_out: Vec<FoundFile> = found
                .into_iter()
                .filter(|file| {
                    !rows
                        .iter()
                        .any(|row| row.relative_path == file.relative_path)
                        && !state.is_version_file(&file.path)
                })
                .collect();
            for file in left_out {
                // Judged as a folder's file is, so a file the scans left out
                // says why, with the episodes it reads as (D246).
                let judged = self
                    .process_file(&file, &file.relative_path, None, Some(series_id))
                    .await?;
                items.push(ManualItem {
                    folder_name: Some(folder.clone()),
                    ..judged
                });
            }
        }
        Ok(items)
    }

    /// `POST /manualimport`: one file judged again with what the user
    /// chose (upstream's `ReprocessItem`). With episodes, they are taken as
    /// chosen; with only a season, the file is rejected until episodes are
    /// picked; otherwise it is processed as a file of the series. A row
    /// meant for an extra version is judged against that version's files
    /// and profile, as its import will be (D213); an unknown version is a
    /// rejection.
    ///
    /// # Errors
    /// The database.
    pub async fn reprocess(
        &mut self,
        request: &Reprocess,
    ) -> Result<Option<ManualItem>, sqlx::Error> {
        let analyse_existing = self.analyse_existing;
        let path = PathBuf::from(&request.path);
        let root = path.parent().unwrap_or(Path::new("/")).to_path_buf();
        let tracked = match request.download_id.as_deref().filter(|id| !id.is_empty()) {
            Some(id) => {
                downloads::tracked_download_by_download_id(
                    self.pool,
                    denkeeper_profiles::Library::Series,
                    id,
                )
                .await?
            }
            None => None,
        };
        let facts = match &tracked {
            Some(tracked) => Some(self.download_facts(tracked).await?),
            None => None,
        };
        let size = {
            let path = path.clone();
            tokio::task::spawn_blocking(move || std::fs::metadata(path).map(|meta| meta.len()))
                .await
                .ok()
                .and_then(Result::ok)
                .and_then(|size| i64::try_from(size).ok())
                .unwrap_or(0)
        };
        let file = FoundFile {
            relative_path: relative_to(&root, &path),
            path: path.clone(),
            size,
            modified: None,
        };
        let working_folders = self.working_folders.clone();
        let minimum_free_space = self.minimum_free_space;
        let pool = self.pool;
        let (version, unknown_version) = match request.version_id {
            Some(id) => match library::series_version(pool, request.series_id, id).await? {
                Some(version) => (Some(version), None),
                None => (None, Some(id)),
            },
            None => (None, None),
        };
        let version_state = match &version {
            Some(version) => {
                let judge =
                    SeriesJudge::load_for(pool, request.series_id, &[], Some(version.clone()));
                let Some(judge) = judge.await? else {
                    return Ok(None);
                };
                let stored = stored_files(pool, request.series_id, Some(version)).await?;
                Some((judge, stored))
            }
            None => None,
        };
        let Some(state) = self.series_state(request.series_id).await? else {
            return Ok(None);
        };
        let (judge, files_now) = match &version_state {
            Some((judge, stored)) => (judge, stored.as_slice()),
            None => (&state.judge, state.stored.as_slice()),
        };
        let version_file = state.is_version_file(&path);
        let mut languages = parse_languages(&request.path);
        if languages.len() <= 1
            && languages
                .first()
                .is_none_or(|first| *first == Language::UNKNOWN)
        {
            languages = vec![original_language(judge.info.original_language.as_deref())];
        }
        let chosen_languages = request
            .languages
            .as_ref()
            .filter(|chosen| {
                chosen.len() > 1
                    || chosen
                        .first()
                        .is_some_and(|first| *first != Language::UNKNOWN)
            })
            .cloned();
        let quality = request
            .quality
            .filter(|quality| quality.quality != Quality::UNKNOWN)
            .unwrap_or_else(|| parse_quality(&request.path));
        let release_group = request
            .release_group
            .clone()
            .or_else(|| parse_release_group(&request.path));
        let media_info = MediaInfos::read(
            vec![path.clone()],
            Path::new(&state.series_path),
            analyse_existing,
        )
        .await;
        let mut item = if request.episode_ids.is_empty() {
            if let Some(season) = request.season_number {
                ManualItem {
                    series_id: Some(request.series_id),
                    season_number: Some(season),
                    release_group,
                    quality,
                    languages: chosen_languages.clone().unwrap_or(languages),
                    rejections: vec!["Episodes not selected".to_owned()],
                    ..ManualItem::bare(&path, file.relative_path.clone(), size)
                }
            } else {
                let context = ImportContext {
                    judge,
                    files: files_now,
                    grabbed_episode_ids: facts
                        .as_ref()
                        .map_or(&[], |facts| &facts.grabbed_episode_ids),
                    download: facts.as_ref().and_then(|facts| facts.parsed.as_ref()),
                    folder: None,
                    single_file: true,
                    free_space: state.free_space,
                    minimum_free_space,
                    indexer_flags: request.indexer_flags,
                    indexer: facts
                        .as_ref()
                        .and_then(|facts| facts.tracked.indexer.as_deref()),
                    working_folders: &working_folders,
                    media_info: &media_info,
                };
                let relative = file.relative_path.clone();
                item_of(judge, decide_file(&context, file), relative)
            }
        } else {
            let context = ImportContext {
                judge,
                files: files_now,
                grabbed_episode_ids: facts
                    .as_ref()
                    .map_or(&[], |facts| &facts.grabbed_episode_ids),
                download: facts.as_ref().and_then(|facts| facts.parsed.as_ref()),
                folder: None,
                single_file: true,
                free_space: state.free_space,
                minimum_free_space,
                indexer_flags: request.indexer_flags,
                indexer: facts
                    .as_ref()
                    .and_then(|facts| facts.tracked.indexer.as_deref()),
                working_folders: &working_folders,
                media_info: &media_info,
            };
            let relative = file.relative_path.clone();
            let decision = decide_chosen(
                &context,
                file,
                &request.episode_ids,
                quality,
                chosen_languages.clone().unwrap_or(languages),
                release_group.clone(),
            );
            let mut item = item_of(judge, decision, relative);
            item.release_group = release_group;
            item.indexer_flags = request.indexer_flags;
            item.release_type = request.release_type;
            item
        };
        // Upstream's controller: what the user set wins.
        if let Some(chosen) = chosen_languages {
            item.languages = chosen;
        }
        if let Some(quality) = request
            .quality
            .filter(|quality| quality.quality != Quality::UNKNOWN)
        {
            item.quality = quality;
        }
        if let Some(group) = &request.release_group {
            item.release_group = Some(group.clone());
        }
        if item.season_number.is_none() {
            item.season_number = request.season_number;
        }
        if let Some(relative) = request
            .relative_path
            .as_ref()
            .filter(|path| !path.trim().is_empty())
        {
            item.relative_path = relative.clone();
        }
        item.download_id = request.download_id.clone();
        if version_file {
            item.rejections.push(VERSION_FILE.to_owned());
        }
        if let Some(id) = unknown_version {
            item.rejections
                .push(format!("Series {} has no version {id}", request.series_id));
        }
        Ok(Some(item))
    }
}

/// One file of a `ManualImport` command (upstream's `ManualImportFile`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ImportFile {
    path: String,
    folder_name: Option<String>,
    series_id: i32,
    episode_ids: Vec<i32>,
    quality: Option<Value>,
    languages: Option<Vec<Value>>,
    release_group: Option<String>,
    indexer_flags: i32,
    /// Upstream's `ReleaseType` name; a value that isn't one, or
    /// `unknown`, keeps the parsed type.
    release_type: Option<Value>,
    download_id: Option<String>,
    /// Denkeeper's own: the series version to import into, chosen on the
    /// Manual Import page (D186); `0` for the main version. Upstream's
    /// `ManualImportFile` has none, and without it a download's file goes
    /// to the version it was grabbed for, else the main one.
    version_id: Option<i32>,
}

impl ImportFile {
    /// The release type chosen (upstream's `ManualImportFile.ReleaseType`);
    /// `None` for none or `unknown`, which keep the parsed one (upstream's
    /// `LocalEpisode.ToEpisodeFile`).
    fn chosen_release_type(&self) -> Option<&'static str> {
        self.release_type
            .as_ref()
            .and_then(Value::as_str)
            .map(|name| release_type_static(name.trim()))
            .filter(|name| *name != "unknown")
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ImportBody {
    files: Vec<ImportFile>,
    /// Upstream's `ImportMode`: `auto`, `move` or `copy`.
    import_mode: Option<String>,
}

/// What one tracked download gave in a command.
struct DownloadImports {
    tracked: TrackedDownload,
    /// The main version's files imported; a version's file ids aren't
    /// `episode_files`' (D192), and connections follow the main files.
    file_ids: Vec<i32>,
    episode_ids: Vec<i32>,
}

/// A file a `ManualImport` command imported.
struct Imported {
    file_id: i32,
    /// The extra version it went to; `None` for the main version.
    version_id: Option<i32>,
}

impl ManualImport<'_> {
    /// Imports one picked file, its metadata files' images from `folders`'
    /// covers. A file of one of the series' versions, already in its
    /// folder, isn't taken (D192). `Ok(Err(reason))` when it couldn't be.
    async fn import_one(
        &mut self,
        folders: &Folders,
        file: &ImportFile,
        mode: Option<Mode>,
        tracked: Option<&TrackedDownload>,
    ) -> Result<Result<Imported, String>, sqlx::Error> {
        let analyse_existing = self.analyse_existing;
        if file.episode_ids.is_empty() {
            return Ok(Err("No episodes chosen".to_owned()));
        }
        let path = PathBuf::from(&file.path);
        // `..` would pass the folder checks below by its components while
        // naming a file elsewhere (D262).
        if path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            return Ok(Err(format!("Not a plain path: {}", file.path)));
        }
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
            Some(tracked) => Some(self.download_facts(tracked).await?),
            None => None,
        };
        let pool = self.pool;
        let naming = denkeeper_db::naming_settings::naming_config(pool).await?;
        let quality_titles = crate::naming_inputs::quality_titles(pool).await?;
        let media = crate::media_settings::media_management(pool).await?;
        let hardlinks_only = crate::media_settings::hardlinks_only(pool).await?;
        let Some((_, season_folders)) = library::series_location(pool, file.series_id).await?
        else {
            return Ok(Err(format!("Series {} not found", file.series_id)));
        };
        let working_folders = self.working_folders.clone();
        // The version the user chose (D186), else: a version's download,
        // fixed here from the queue, goes to the version's files by its
        // judge, as its own import would (D192); put in another series by
        // the user, it is that series' main.
        let version = match (file.version_id, tracked) {
            (Some(id), _) if id > 0 => {
                match library::series_version(pool, file.series_id, id).await? {
                    Some(version) => Some(version),
                    None => {
                        return Ok(Err(format!(
                            "Series {} has no version {id}",
                            file.series_id
                        )));
                    }
                }
            }
            (Some(_), _) | (None, None) => None,
            (None, Some(tracked)) => version_of_download(pool, tracked, file.series_id).await?,
        };
        let version_files = match &version {
            Some(version) => {
                let series_id = file.series_id;
                let judge = SeriesJudge::load_for(pool, series_id, &[], Some(version.clone()));
                let Some(judge) = judge.await? else {
                    return Ok(Err(format!("Series {series_id} not found")));
                };
                let stored = stored_files(pool, series_id, Some(version)).await?;
                Some((judge, stored))
            }
            None => None,
        };
        // Fresh: an earlier file of the command may have changed them.
        self.series.remove(&file.series_id);
        let Some(state) = self.series_state(file.series_id).await? else {
            return Ok(Err(format!("Series {} not found", file.series_id)));
        };
        let (judge, stored_now) = match &version_files {
            Some((judge, stored)) => (judge, stored.as_slice()),
            None => (&state.judge, state.stored.as_slice()),
        };
        let existing_file =
            Path::new(&state.series_path) != path.as_path() && path.starts_with(&state.series_path);
        // A version's file stays the version's (D192): made a main file it
        // would be in both, and the next import of either would recycle
        // the other's.
        if existing_file && state.is_version_file(&path) {
            return Ok(Err(VERSION_FILE.to_owned()));
        }
        // Recorded in place (below), a file keeps its name, which a
        // version's file must end with its version's.
        if existing_file && tracked.is_none() && version.is_some() {
            return Ok(Err(
                "A file already in the series folder can't be imported into a version".to_owned(),
            ));
        }
        let quality = file
            .quality
            .as_ref()
            .and_then(file_quality)
            .filter(|quality| quality.quality != Quality::UNKNOWN)
            .unwrap_or_else(|| parse_quality(&file.path));
        let chosen_languages: Vec<Language> = file
            .languages
            .iter()
            .flatten()
            .filter_map(|language| language.get("id")?.as_i64())
            .filter_map(|id| Language::by_id(i32::try_from(id).ok()?))
            .collect();
        let languages = if chosen_languages.is_empty() {
            let parsed = parse_languages(&file.path);
            if parsed.iter().all(|language| *language == Language::UNKNOWN) {
                vec![original_language(judge.info.original_language.as_deref())]
            } else {
                parsed
            }
        } else {
            chosen_languages
        };
        let release_group = file
            .release_group
            .clone()
            .filter(|group| !group.trim().is_empty())
            .or_else(|| parse_release_group(&file.path));
        let download_parsed = facts.as_ref().and_then(|facts| facts.parsed.clone());
        let media_info = MediaInfos::read(
            vec![path.clone()],
            Path::new(&state.series_path),
            analyse_existing,
        )
        .await;
        let context = ImportContext {
            judge,
            files: stored_now,
            grabbed_episode_ids: &[],
            download: download_parsed.as_ref(),
            folder: None,
            single_file: true,
            free_space: None,
            minimum_free_space: None,
            indexer_flags: file.indexer_flags,
            indexer: facts
                .as_ref()
                .and_then(|facts| facts.tracked.indexer.as_deref()),
            working_folders: &working_folders,
            media_info: &media_info,
        };
        let found = FoundFile {
            relative_path: path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path: path.clone(),
            size,
            modified: None,
        };
        // Upstream imports what the user picked without the specifications.
        let mut decision = decide_chosen(
            &context,
            found,
            &file.episode_ids,
            quality,
            languages,
            release_group,
        );
        decision.outcome = Outcome::Approved;
        decision.indexer_flags = file.indexer_flags;
        // Upstream's `ImportMode.Auto`: a download's own way, else a move;
        // a download's file already in the series folder moves (a rename);
        // one no download holds is recorded in place below.
        let mode = if existing_file {
            Mode::Move
        } else {
            match mode {
                Some(Mode::Copy) if media.copy_using_hardlinks => Mode::HardlinkOrCopy,
                Some(mode) => mode,
                None => tracked.map_or(Mode::Move, |tracked| {
                    download_mode(tracked, media.copy_using_hardlinks)
                }),
            }
            .strict(hardlinks_only)
        };
        let source_title = tracked.map_or_else(
            || {
                file.folder_name
                    .clone()
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| {
                        path.file_stem()
                            .map(|stem| stem.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    })
            },
            |tracked| tracked.view.title.clone(),
        );
        let placement = Placement {
            tracked,
            mode,
            source_title,
            judge,
            series_path: &state.series_path,
            season_folders,
            naming: &naming,
            quality_titles: &quality_titles,
            download: download_parsed.as_ref(),
            single_file: true,
            extras_recursive: file
                .folder_name
                .as_deref()
                .is_some_and(|name| !name.trim().is_empty()),
            version: version.as_ref(),
            release_type: file.chosen_release_type(),
            folders,
        };
        let stored = stored_now.to_vec();
        let version_id = version.as_ref().map(|version| version.id);
        let imported = |result: Result<i32, String>| {
            result.map(|file_id| Imported {
                file_id,
                version_id,
            })
        };
        // Upstream's `newDownload = !existingFile` for a file no download
        // holds: recorded where it is, not imported anew.
        if existing_file && tracked.is_none() {
            return Ok(imported(
                placement.record_in_place(pool, &decision, &stored).await?,
            ));
        }
        Ok(imported(placement.import(pool, &decision, &stored).await?))
    }
}

/// The extra version of `series_id` a tracked download was grabbed for,
/// if any (D186); `None` for the main version's, or a version of another
/// series.
async fn version_of_download(
    pool: &PgPool,
    tracked: &TrackedDownload,
    series_id: i32,
) -> Result<Option<library::SeriesVersionRow>, sqlx::Error> {
    match library::series_download_versions(pool, &[tracked.id])
        .await?
        .first()
    {
        Some((_, version_id)) => library::series_version(pool, series_id, *version_id).await,
        None => Ok(None),
    }
}

/// The `ManualImport` command (upstream's `ManualImportService.Execute`):
/// each picked file placed and recorded as an import would, at the
/// episodes, quality and languages chosen; a download whose grabbed
/// episodes are all imported is then `imported` (D63).
///
/// # Errors
/// A body without files, the database, or every file failing.
pub async fn run_manual_import(
    pool: &PgPool,
    folders: &Folders,
    command: &Command,
) -> HandlerResult {
    let body: ImportBody = denkeeper_api::case_insensitive::from_value(command.body.clone())
        .map_err(|error| CommandError::new(format!("Invalid ManualImport body: {error}")))?;
    if body.files.is_empty() {
        return Err(CommandError::new("ManualImport needs files".to_owned()));
    }
    import_files(
        pool,
        folders,
        &body.files,
        import_mode(body.import_mode.as_deref()),
        true,
    )
    .await
}

/// Imports each file; see [`run_manual_import`]. `by_hand` for the
/// user's picks (not a scanned folder's): a main file placed on other
/// episodes than its name reads as is marked so (D265).
async fn import_files(
    pool: &PgPool,
    folders: &Folders,
    files: &[ImportFile],
    mode: Option<Mode>,
    by_hand: bool,
) -> HandlerResult {
    let database = |error: sqlx::Error| CommandError::new(format!("Database error: {error}"));
    let mut manual = ManualImport::load(pool).await.map_err(database)?;
    let mut imported = 0;
    let mut failures = Vec::new();
    let mut by_download: Vec<DownloadImports> = Vec::new();
    let mut libraries: HashMap<i32, Option<(SeriesLibrary, String)>> = HashMap::new();
    for file in files {
        let tracked = match file
            .download_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
        {
            Some(id) => downloads::tracked_download_by_download_id(
                pool,
                denkeeper_profiles::Library::Series,
                id,
            )
            .await
            .map_err(database)?,
            None => None,
        };
        match manual
            .import_one(folders, file, mode, tracked.as_ref())
            .await
            .map_err(database)?
        {
            Ok(Imported {
                file_id,
                version_id,
            }) => {
                imported += 1;
                tracing::info!(path = %file.path, file_id, ?version_id, "manually imported");
                if by_hand && version_id.is_none() {
                    mark_by_hand(
                        pool,
                        &mut libraries,
                        file.series_id,
                        file_id,
                        &file.episode_ids,
                    )
                    .await
                    .map_err(database)?;
                }
                if let Some(tracked) = tracked {
                    let index = by_download
                        .iter()
                        .position(|entry| entry.tracked.id == tracked.id)
                        .unwrap_or_else(|| {
                            by_download.push(DownloadImports {
                                tracked,
                                file_ids: Vec::new(),
                                episode_ids: Vec::new(),
                            });
                            by_download.len() - 1
                        });
                    let entry = &mut by_download[index];
                    if version_id.is_none() {
                        entry.file_ids.push(file_id);
                    }
                    entry.episode_ids.extend(file.episode_ids.iter().copied());
                }
            }
            Err(reason) => {
                tracing::warn!(path = %file.path, %reason, "manual import failed");
                failures.push(format!("{}: {reason}", file.path));
            }
        }
    }
    for entry in by_download {
        finish_download(pool, &entry).await.map_err(database)?;
        // Upstream: a download's folder goes once only samples are left,
        // when the client lets its files move (D89).
        if entry.tracked.view.can_move_files {
            source_folder::delete_if_done(pool, Path::new(&entry.tracked.view.output_path))
                .await
                .map_err(database)?;
        }
    }
    import_summary(imported, files.len(), &failures)
}

/// Marks the imported file placed by hand when a scan would read its
/// name as other episodes, and unmarks it otherwise (a file placed again
/// where its name puts it follows the numbering once more; D265).
async fn mark_by_hand(
    pool: &PgPool,
    libraries: &mut HashMap<i32, Option<(SeriesLibrary, String)>>,
    series_id: i32,
    file_id: i32,
    episode_ids: &[i32],
) -> Result<(), sqlx::Error> {
    if let std::collections::hash_map::Entry::Vacant(slot) = libraries.entry(series_id) {
        let loaded = match (
            library::series_library(pool, series_id).await?,
            library::series_location(pool, series_id).await?,
        ) {
            (Some(series_library), Some((path, _))) => Some((series_library, path)),
            _ => None,
        };
        slot.insert(loaded);
    }
    let Some(Some((series_library, path))) = libraries.get(&series_id) else {
        return Ok(());
    };
    let Some(row) = library::episode_file_rows(pool, None, Some(&[file_id]))
        .await?
        .into_iter()
        .next()
    else {
        return Ok(());
    };
    let by_hand = crate::import::disk_scan::reads_otherwise(
        series_library,
        Path::new(path),
        &row.relative_path,
        episode_ids,
    );
    library::set_placed_by_hand(pool, file_id, by_hand).await
}

/// `DownloadedEpisodesScan` (upstream's `DownloadedEpisodesCommandService`,
/// the command download clients' scripts and other apps send; D68): the
/// path's files judged as an import judges them, the approved ones
/// imported as `ManualImport` imports a pick. With `downloadClientId` of a
/// known download, its series and grab decide as for the download.
///
/// # Errors
/// No path, a path that isn't there, the database, or nothing imported
/// (upstream completes such a scan as unsuccessful; here it fails, its
/// message saying why).
pub async fn run_downloaded_episodes_scan(
    pool: &PgPool,
    folders: &Folders,
    command: &Command,
) -> HandlerResult {
    let scan = DownloadedScan::read(
        pool,
        command,
        denkeeper_profiles::Library::Series,
        command_names::DOWNLOADED_EPISODES_SCAN,
    )
    .await?;
    let mut manual = ManualImport::load(pool).await.map_err(database_error)?;
    let items = manual
        .list_path(Path::new(&scan.path), scan.tracked.as_ref(), None, true)
        .await
        .map_err(database_error)?;
    let mut files = Vec::new();
    let mut rejected = Vec::new();
    // Upstream's `ImportApprovedEpisodes`: the files holding the most
    // episodes first, then the largest, and none for an episode another
    // file of the scan already takes (D262); each is judged against the
    // library as it was, so two for one episode would replace each other.
    let mut items = items;
    items.sort_by(|a, b| {
        b.episode_ids
            .len()
            .cmp(&a.episode_ids.len())
            .then(b.size.cmp(&a.size))
            .then(a.relative_path.cmp(&b.relative_path))
    });
    let mut taken: std::collections::HashSet<(i32, i32)> = std::collections::HashSet::new();
    for item in items {
        if let Some(series_id) = item.series_id
            && item.rejections.is_empty()
            && item
                .episode_ids
                .iter()
                .any(|id| taken.contains(&(series_id, *id)))
        {
            rejected.push(format!(
                "{}: Episode already imported from another file of this download",
                item.relative_path
            ));
            continue;
        }
        match item.series_id {
            Some(series_id) if item.rejections.is_empty() && !item.episode_ids.is_empty() => {
                taken.extend(item.episode_ids.iter().map(|id| (series_id, *id)));
                files.push(ImportFile {
                    path: item.path.to_string_lossy().into_owned(),
                    folder_name: item.folder_name,
                    series_id,
                    episode_ids: item.episode_ids,
                    quality: Some(serde_json::json!(item.quality)),
                    languages: Some(
                        item.languages
                            .iter()
                            .map(|language| serde_json::json!(language))
                            .collect(),
                    ),
                    release_group: item.release_group,
                    indexer_flags: item.indexer_flags,
                    release_type: None,
                    download_id: scan.download_id(),
                    version_id: None,
                });
            }
            _ => rejected.push(format!(
                "{}: {}",
                item.relative_path,
                if item.rejections.is_empty() {
                    "Unknown Series".to_owned()
                } else {
                    item.rejections.join("; ")
                }
            )),
        }
    }
    if files.is_empty() {
        return Err(scan.nothing_to_import(&rejected));
    }
    // Upstream's `ProcessFolder` imports from a folder only for the
    // series its name gives; a folder whose files were matched one by
    // one is left, with whatever else is in it.
    let scanned = match manual.series_by_name(&folder_name(Path::new(&scan.path))) {
        NameMatch::Found(series_id) if files.iter().all(|file| file.series_id == series_id) => {
            ScannedFolder::Named
        }
        _ => ScannedFolder::Unnamed,
    };
    let message = import_files(pool, folders, &files, scan.mode, false).await?;
    scan.remove_folder_if_moved(pool, scanned).await?;
    Ok(Some(scan_summary(message, &rejected)))
}

/// Upstream: a download whose grabbed episodes (at least one) were all
/// imported is done, with the import-complete notice.
async fn finish_download(pool: &PgPool, entry: &DownloadImports) -> Result<(), sqlx::Error> {
    let tracked = &entry.tracked;
    let mut episodes = entry.episode_ids.clone();
    episodes.sort_unstable();
    episodes.dedup();
    if episodes.len() < tracked.episode_ids.len().max(1) {
        return Ok(());
    }
    let Some(series_id) = tracked.series_id else {
        downloads::set_import_outcome(pool, tracked, TrackedState::Imported, "ok", &[]).await?;
        return Ok(());
    };
    let Some((series_path, _)) = library::series_location(pool, series_id).await? else {
        return Ok(());
    };
    // Only the main version's imports are in `file_ids` (D192):
    // connections follow the main files only.
    let stored = if entry.file_ids.is_empty() {
        Vec::new()
    } else {
        library::series_files(pool, series_id).await?
    };
    let files: Vec<&StoredFile> = stored
        .iter()
        .filter(|file| entry.file_ids.contains(&file.id))
        .collect();
    let grabbed = history::grabbed_history(pool, &tracked.view.download_id).await?;
    let client_type = downloads::download_client(pool, tracked.download_client_id)
        .await?
        .map(|client| client.definition.implementation);
    let mut connection = pool.acquire().await?;
    let mut transaction = sqlx::Connection::begin(&mut *connection).await?;
    // A queue action taken meanwhile stands; the files are in the
    // library all the same, so their notice goes out.
    let written = downloads::set_import_outcome(
        &mut *transaction,
        tracked,
        TrackedState::Imported,
        "ok",
        &[],
    )
    .await?;
    if !files.is_empty() {
        let notice = import_complete_notice(
            &mut transaction,
            tracked,
            series_id,
            Path::new(&series_path),
            &files,
            &grabbed,
            client_type,
        )
        .await?;
        notice_builder::queue(&mut transaction, &notice).await?;
    }
    transaction.commit().await?;
    if written {
        tracing::info!(title = %tracked.view.title, "download imported by hand");
    }
    Ok(())
}

/// One item of `POST /manualimport`.
#[derive(Debug, Clone, Default)]
pub struct Reprocess {
    pub path: String,
    pub relative_path: Option<String>,
    pub series_id: i32,
    pub season_number: Option<i32>,
    pub episode_ids: Vec<i32>,
    pub quality: Option<QualityModel>,
    pub languages: Option<Vec<Language>>,
    pub release_group: Option<String>,
    pub download_id: Option<String>,
    pub indexer_flags: i32,
    pub release_type: &'static str,
    /// The extra version the file is meant for (D213), judged against its
    /// files; `None` for the main version.
    pub version_id: Option<i32>,
}

/// A decision as manual import shows it (upstream's `MapItem`): the
/// episodes only when they are of one season; skipped files rejected too,
/// since the user decides here.
fn item_of(judge: &SeriesJudge, decision: FileDecision, relative_path: String) -> ManualItem {
    let episode_ids = decision.episode_ids();
    let mut seasons: Vec<i32> = episode_ids
        .iter()
        .filter_map(|id| judge.episodes.get(id))
        .map(|episode| episode.season_number)
        .collect();
    seasons.dedup();
    let one_season = match seasons.as_slice() {
        [season] => Some(*season),
        _ => None,
    };
    let rejections = match decision.outcome {
        Outcome::Approved => Vec::new(),
        Outcome::Skipped(reasons) | Outcome::Rejected(reasons) => reasons,
    };
    let parsed = decision.parsed.as_ref();
    let (custom_formats, custom_format_score) = if one_season.is_some() {
        (decision.custom_formats.clone(), decision.format_score)
    } else {
        (Vec::new(), 0)
    };
    ManualItem {
        path: decision.file.path.clone(),
        relative_path,
        folder_name: None,
        size: decision.file.size,
        series_id: Some(judge.info.id),
        season_number: one_season,
        episode_ids: if one_season.is_some() {
            episode_ids
        } else {
            Vec::new()
        },
        episode_file_id: None,
        release_group: parsed.and_then(|parsed| parsed.release_group.clone()),
        quality: decision.quality,
        languages: decision.languages,
        download_id: None,
        custom_formats,
        custom_format_score,
        indexer_flags: decision.indexer_flags,
        release_type: parsed.map_or("unknown", |parsed| parsed.release_type().as_str()),
        rejections,
    }
}

/// A stored release type name as one of upstream's names.
#[must_use]
pub fn release_type_static(name: &str) -> &'static str {
    [
        "singleEpisode",
        "multiEpisode",
        "seasonPack",
        "multiSeasonPack",
    ]
    .into_iter()
    .find(|known| known.eq_ignore_ascii_case(name))
    .unwrap_or("unknown")
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn strip_prefix<'p>(relative: &'p str, prefix: &str) -> &'p str {
    if prefix.is_empty() {
        return relative;
    }
    relative
        .strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(relative)
}

fn relative_to(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .map(|relative| relative.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_inside_subfolders() {
        assert_eq!(strip_prefix("Show/S01/a.mkv", "Show"), "S01/a.mkv");
        assert_eq!(strip_prefix("a.mkv", ""), "a.mkv");
        assert_eq!(strip_prefix("Other/a.mkv", "Show"), "Other/a.mkv");
        assert_eq!(
            relative_to(Path::new("/downloads"), Path::new("/downloads/Show/a.mkv")),
            "Show/a.mkv"
        );
    }

    #[test]
    fn release_types_read_back() {
        assert_eq!(release_type_static("seasonPack"), "seasonPack");
        assert_eq!(release_type_static("SINGLEEPISODE"), "singleEpisode");
        assert_eq!(release_type_static("weird"), "unknown");
    }

    #[test]
    fn a_chosen_release_type_unless_unknown() {
        let file = |release_type: Option<Value>| ImportFile {
            release_type,
            ..ImportFile::default()
        };
        assert_eq!(
            file(Some(Value::from("multiSeasonPack"))).chosen_release_type(),
            Some("multiSeasonPack"),
            "a known name is chosen"
        );
        assert_eq!(
            file(Some(Value::from("unknown"))).chosen_release_type(),
            None,
            "unknown keeps the parsed type"
        );
        assert_eq!(
            file(Some(Value::from(3))).chosen_release_type(),
            None,
            "not a name"
        );
        assert_eq!(file(None).chosen_release_type(), None, "none sent");
    }
}
