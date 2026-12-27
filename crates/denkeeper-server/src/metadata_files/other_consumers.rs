//! Upstream's Roksbox, WDTV and Plex metadata consumers (D91): episode XML
//! and images in the folders Roksbox and WD TV players read, and Plex's
//! `.plexmatch`. Written and tracked as the Kodi files are (D71): rows in
//! `extra_files` with the consumer's class name, an XML or `.plexmatch` not
//! written again while unchanged, images only when not there yet.
// Ported from Sonarr's RoksboxMetadata.cs, WdtvMetadata.cs and
// PlexMetadata.cs (Copyright (c) Team Sonarr, GPLv3).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use denkeeper_db::library::{
    self, EpisodeFilter, EpisodeView, ExtraFile, NewExtraFile, SeasonView, SeriesView, StoredFile,
};
use denkeeper_db::metadata;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_metadata::tmdb::TmdbClient;
use serde_json::{Map, Value};

use super::kodi::without_extension;
use super::nfo_xml::NfoXml;
use super::writer::{
    Followed, cover_url, download, follow_to_new_name, hash, move_unless_taken, write_file,
};

/// Upstream's consumer class names, also their files' `consumer`.
pub const ROKSBOX: &str = "RoksboxMetadata";
pub const WDTV: &str = "WdtvMetadata";
pub const PLEX: &str = "PlexMetadata";

const SERIES_METADATA: &str = "SeriesMetadata";
const SERIES_IMAGE: &str = "SeriesImage";
const SEASON_IMAGE: &str = "SeasonImage";
const EPISODE_METADATA: &str = "EpisodeMetadata";
const EPISODE_IMAGE: &str = "EpisodeImage";
const PLEXMATCH: &str = ".plexmatch";

/// Upstream's `ValidCertification` for Roksbox's `mpaa`.
const ROKSBOX_CERTIFICATIONS: [&str; 15] = [
    "G", "NC-17", "PG", "PG-13", "R", "UR", "UNRATED", "NR", "TV-Y", "TV-Y7", "TV-Y7-FV", "TV-G",
    "TV-PG", "TV-14", "TV-MA",
];

/// Roksbox and WDTV: the same files under other names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Player {
    Roksbox,
    Wdtv,
}

impl Player {
    fn consumer(self) -> &'static str {
        match self {
            Self::Roksbox => ROKSBOX,
            Self::Wdtv => WDTV,
        }
    }
}

fn flag(settings: &Map<String, Value>, name: &str, default: bool) -> bool {
    settings
        .get(name)
        .and_then(Value::as_bool)
        .unwrap_or(default)
}

/// Upstream's `RoksboxMetadataSettings` and `WdtvMetadataSettings`, all on
/// by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerSettings {
    pub episode_metadata: bool,
    pub series_images: bool,
    pub season_images: bool,
    pub episode_images: bool,
}

impl PlayerSettings {
    #[must_use]
    pub fn from_settings(settings: &Map<String, Value>) -> Self {
        Self {
            episode_metadata: flag(settings, "episodeMetadata", true),
            series_images: flag(settings, "seriesImages", true),
            season_images: flag(settings, "seasonImages", true),
            episode_images: flag(settings, "episodeImages", true),
        }
    }
}

/// Upstream's `PlexMetadataSettings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlexSettings {
    pub series_plex_match_file: bool,
    pub episode_mappings: bool,
}

impl PlexSettings {
    #[must_use]
    pub fn from_settings(settings: &Map<String, Value>) -> Self {
        Self {
            series_plex_match_file: flag(settings, "seriesPlexMatchFile", true),
            episode_mappings: flag(settings, "episodeMappings", false),
        }
    }
}

/// What the episode XML says of the series.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SeriesFacts {
    pub title: String,
    pub genres: Vec<String>,
    /// `(name, character)`, in billing order.
    pub actors: Vec<(String, String)>,
    pub runtime: i32,
    pub certification: Option<String>,
}

/// What the episode XML says of one episode.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EpisodeFacts {
    pub season_number: i32,
    pub episode_number: i32,
    pub title: Option<String>,
    /// `yyyy-MM-dd`.
    pub air_date: Option<String>,
    pub overview: Option<String>,
}

/// One `XDocument` per episode, as `doc.ToString()` writes it (indented,
/// no declaration), joined by new lines.
fn documents(episodes: &[EpisodeFacts], one: impl Fn(&mut NfoXml, &EpisodeFacts)) -> String {
    episodes
        .iter()
        .map(|episode| {
            let mut xml = NfoXml::new("");
            one(&mut xml, episode);
            xml.finish().trim_start_matches('\n').to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Upstream's Roksbox `EpisodeMetadata`: a `<video>` per episode.
#[must_use]
pub fn roksbox_xml(series: &SeriesFacts, episodes: &[EpisodeFacts]) -> String {
    let actors = series
        .actors
        .iter()
        .take(3)
        .map(|(name, character)| format!("{name} - {character}"))
        .collect::<Vec<_>>()
        .join(" , ");
    let mpaa = series
        .certification
        .as_deref()
        .map(str::to_uppercase)
        .filter(|certification| ROKSBOX_CERTIFICATIONS.contains(&certification.as_str()))
        .unwrap_or_else(|| "UNRATED".to_owned());
    documents(episodes, |xml, episode| {
        xml.open("video");
        xml.element(
            "title",
            Some(&format!(
                "{} - {}x{} - {}",
                series.title,
                episode.season_number,
                episode.episode_number,
                episode.title.as_deref().unwrap_or_default()
            )),
        );
        xml.element("year", episode.air_date.as_deref());
        xml.element("genre", Some(&series.genres.join(" / ")));
        xml.element("actors", Some(&actors));
        xml.element("description", episode.overview.as_deref());
        xml.element("length", Some(&series.runtime.to_string()));
        xml.element("mpaa", Some(&mpaa));
        xml.close("video");
    })
}

/// Upstream's WDTV `EpisodeMetadata`: a `<details>` per episode.
#[must_use]
pub fn wdtv_xml(series_id: i32, series: &SeriesFacts, episodes: &[EpisodeFacts]) -> String {
    let actors = series
        .actors
        .iter()
        .map(|(name, character)| format!("{name} - {character}"))
        .collect::<Vec<_>>()
        .join(" / ");
    documents(episodes, |xml, episode| {
        let title = episode.title.as_deref().unwrap_or_default();
        xml.open("details");
        xml.element("id", Some(&series_id.to_string()));
        xml.element(
            "title",
            Some(&format!(
                "{} - {}x{:02} - {title}",
                series.title, episode.season_number, episode.episode_number
            )),
        );
        xml.element("series_name", Some(&series.title));
        xml.element("episode_name", episode.title.as_deref());
        xml.element(
            "season_number",
            Some(&format!("{:02}", episode.season_number)),
        );
        xml.element(
            "episode_number",
            Some(&format!("{:02}", episode.episode_number)),
        );
        xml.element("firstaired", episode.air_date.as_deref());
        xml.element("genre", Some(&series.genres.join(" / ")));
        xml.element("actor", Some(&actors));
        xml.element("overview", episode.overview.as_deref());
        xml.close("details");
    })
}

/// One episode file for `.plexmatch`: its path and `(season, episode)`s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappedFile {
    pub relative_path: String,
    pub season_number: i32,
    pub episode_numbers: Vec<i32>,
}

/// Upstream's Plex `SeriesMetadata`: `.plexmatch` with the title, year and
/// ids, and with "Episode Mappings" a line per episode file.
#[must_use]
pub fn plexmatch(
    title: &str,
    year: i32,
    tvdb_id: &str,
    imdb_id: &str,
    files: Option<&[MappedFile]>,
) -> String {
    let mut text = format!("Title: {title}\nYear: {year}\nTvdbId: {tvdb_id}\nImdbId: {imdb_id}\n");
    for file in files.unwrap_or_default() {
        let format = if file.season_number == 0 {
            format!(
                "SP{:02}",
                file.episode_numbers.first().copied().unwrap_or(0)
            )
        } else {
            let episodes = file
                .episode_numbers
                .iter()
                .map(|number| format!("E{number:02}"))
                .collect::<Vec<_>>()
                .join("-");
            format!("S{:02}{episodes}", file.season_number)
        };
        text.push_str(&format!("Episode: {format}: {}\n", file.relative_path));
    }
    text
}

/// Upstream's `GetSeasonFolders`: folders named `Season N`, by number.
/// Upstream's pattern also takes `Specials`, then fails to number it, so
/// specials get no season image; the same here.
#[must_use]
pub fn season_folders(names: &[String]) -> HashMap<i32, String> {
    let mut folders = HashMap::new();
    for name in names {
        let lower = name.to_lowercase();
        let Some(rest) = lower.strip_prefix("season ") else {
            continue;
        };
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if let Ok(number) = digits.parse() {
            folders.insert(number, name.clone());
        }
    }
    folders
}

fn episode_metadata_path(episode_relative_path: &str) -> String {
    format!("{}.xml", without_extension(episode_relative_path))
}

fn episode_image_path(player: Player, episode_relative_path: &str) -> String {
    let extension = match player {
        Player::Roksbox => "jpg",
        Player::Wdtv => "metathumb",
    };
    format!("{}.{extension}", without_extension(episode_relative_path))
}

fn series_image_path(player: Player, series_folder: &Path) -> String {
    match player {
        Player::Roksbox => format!(
            "{}.jpg",
            series_folder
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        ),
        Player::Wdtv => "folder.jpg".to_owned(),
    }
}

fn season_image_path(player: Player, season_folder: &str) -> String {
    match player {
        Player::Roksbox => format!("{season_folder}/{season_folder}.jpg"),
        Player::Wdtv => format!("{season_folder}/folder.jpg"),
    }
}

/// The root element's name of an XML text (upstream's
/// `MetadataXmlRootReader`), past any declaration, comment or space.
#[must_use]
pub fn xml_root_name(text: &str) -> Option<&str> {
    let mut rest = text.trim_start_matches('\u{feff}');
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("<?") {
            rest = &after[after.find("?>")? + 2..];
        } else if let Some(after) = rest.strip_prefix("<!--") {
            rest = &after[after.find("-->")? + 3..];
        } else {
            let tag = rest.strip_prefix('<')?;
            let end = tag.find(|c: char| c.is_whitespace() || c == '>' || c == '/')?;
            return Some(&tag[..end]);
        }
    }
}

/// Upstream's `SeasonImagesRegex` for these players' folders:
/// `Season N`, or `Specials` as season 0.
fn season_of_folder(name: &str) -> Option<i32> {
    let lower = name.to_lowercase();
    if let Some(rest) = lower.strip_prefix("season ") {
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if let Ok(number) = digits.parse() {
            return Some(number);
        }
    }
    lower.contains("specials").then_some(0)
}

/// Upstream's Plex, WDTV and Roksbox `FindMetadataFile`, in that order:
/// which consumer's file `relative_path` (from the series folder) is.
/// `root_name` reads an `.xml`'s root element when asked.
pub fn find_metadata_file(
    relative_path: &str,
    root_name: impl FnOnce() -> Option<String>,
) -> Option<(&'static str, super::kodi::FoundMetadata)> {
    use super::kodi::FoundMetadata;
    if relative_path == PLEXMATCH {
        return Some((PLEX, FoundMetadata::SeriesMetadata));
    }
    let path = Path::new(relative_path);
    let name = path.file_name()?.to_string_lossy().into_owned();
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let parent = path
        .parent()
        .and_then(Path::file_name)
        .map(|parent| parent.to_string_lossy().into_owned())
        .unwrap_or_default();
    let image = |consumer| {
        Some((
            consumer,
            season_of_folder(&parent)
                .map_or(FoundMetadata::SeriesImage, FoundMetadata::SeasonImage),
        ))
    };
    if name.eq_ignore_ascii_case("folder.jpg") {
        return image(WDTV);
    }
    if !parent.is_empty() && stem.eq_ignore_ascii_case(&parent) {
        return image(ROKSBOX);
    }
    let parsed = denkeeper_parser::title_parser::parse_title(&name)?;
    if parsed.full_season {
        return None;
    }
    let extension = path
        .extension()
        .map(|extension| extension.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "xml" => match root_name().as_deref() {
            Some("details") => Some((WDTV, FoundMetadata::EpisodeMetadata)),
            Some("video") => Some((ROKSBOX, FoundMetadata::EpisodeMetadata)),
            _ => None,
        },
        "metathumb" => Some((WDTV, FoundMetadata::EpisodeImage)),
        "jpg" if !stem.ends_with("-thumb") && !parent.eq_ignore_ascii_case("metadata") => {
            Some((ROKSBOX, FoundMetadata::EpisodeImage))
        }
        _ => None,
    }
}

/// The enabled consumers among these three.
#[derive(Debug, Default)]
struct Enabled {
    players: Vec<(Player, PlayerSettings)>,
    plex: Option<PlexSettings>,
}

async fn enabled(pool: &PgPool) -> Result<Enabled, sqlx::Error> {
    let mut found = Enabled::default();
    for row in metadata::metadata_consumers(pool, denkeeper_profiles::Library::Series).await? {
        let definition = row.definition;
        if !definition.enable {
            continue;
        }
        match definition.implementation.as_str() {
            ROKSBOX => found.players.push((
                Player::Roksbox,
                PlayerSettings::from_settings(&definition.settings),
            )),
            WDTV => found.players.push((
                Player::Wdtv,
                PlayerSettings::from_settings(&definition.settings),
            )),
            PLEX => found.plex = Some(PlexSettings::from_settings(&definition.settings)),
            _ => {}
        }
    }
    Ok(found)
}

/// Everything the files are written from, read once.
struct Context {
    enabled: Enabled,
    series: SeriesView,
    folder: PathBuf,
    seasons: Vec<SeasonView>,
    files: Vec<StoredFile>,
    episodes: HashMap<i32, EpisodeView>,
    extras: Vec<ExtraFile>,
}

async fn load(pool: &PgPool, series_id: i32) -> Result<Option<Context>, sqlx::Error> {
    let enabled = enabled(pool).await?;
    if enabled.players.is_empty() && enabled.plex.is_none() {
        return Ok(None);
    }
    let Some(series) = library::series_views(pool, Some(&[series_id]))
        .await?
        .into_iter()
        .next()
    else {
        return Ok(None);
    };
    let folder = PathBuf::from(&series.path);
    if !tokio::fs::try_exists(&folder).await.unwrap_or(false) {
        return Ok(None);
    }
    let filter = EpisodeFilter {
        series_ids: Some(vec![series_id]),
        ..EpisodeFilter::default()
    };
    let episodes = library::episode_views(pool, &filter)
        .await?
        .into_iter()
        .map(|episode| (episode.id, episode))
        .collect();
    // Dry run (D178): planned, not written.
    if crate::dry_run::active() {
        crate::dry_run::plan_paths(
            pool,
            denkeeper_profiles::Library::Series,
            crate::dry_run::PlannedKind::WriteMetadata,
            &series.title,
            &folder,
            std::path::Path::new(""),
        )
        .await;
        return Ok(None);
    }
    Ok(Some(Context {
        enabled,
        seasons: library::season_views(pool, Some(&[series_id])).await?,
        files: library::series_files(pool, series_id).await?,
        extras: library::series_extra_files(pool, series_id).await?,
        episodes,
        series,
        folder,
    }))
}

impl Context {
    fn series_facts(&self) -> SeriesFacts {
        let actors = self
            .series
            .actors
            .as_array()
            .map(|actors| {
                actors
                    .iter()
                    .filter_map(|actor| {
                        Some((
                            actor.get("name")?.as_str()?.to_owned(),
                            actor
                                .get("character")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        SeriesFacts {
            title: self.series.title.clone(),
            genres: self.series.genres.clone(),
            actors,
            runtime: self.series.runtime.unwrap_or(0),
            certification: self.series.certification.clone(),
        }
    }

    /// The file's episodes, in number order.
    fn episodes_of(&self, file: &StoredFile) -> Vec<&EpisodeView> {
        let mut episodes: Vec<&EpisodeView> = file
            .episode_ids
            .iter()
            .filter_map(|id| self.episodes.get(id))
            .collect();
        episodes.sort_by_key(|episode| (episode.season_number, episode.episode_number));
        episodes
    }

    fn row(
        &self,
        consumer: &str,
        metadata_type: &str,
        episode_file_id: Option<i32>,
    ) -> Option<&ExtraFile> {
        self.extras.iter().find(|extra| {
            extra.kind == "metadata"
                && extra.consumer.as_deref() == Some(consumer)
                && extra.metadata_type.as_deref() == Some(metadata_type)
                && (episode_file_id.is_none() || extra.episode_file_id == episode_file_id)
        })
    }

    /// Another extra (not metadata) at `relative_path`: left alone, and
    /// nothing written over it.
    fn taken_by_other(&self, relative_path: &str) -> bool {
        self.extras
            .iter()
            .any(|extra| extra.kind != "metadata" && extra.relative_path == relative_path)
    }
}

/// A row for a file just written.
struct Written<'a> {
    consumer: &'a str,
    metadata_type: &'a str,
    relative_path: String,
    episode_file_id: Option<i32>,
    season_number: Option<i32>,
    hash: Option<String>,
}

async fn record(pool: &PgPool, series_id: i32, written: Written<'_>) -> Result<(), sqlx::Error> {
    let extension = Path::new(&written.relative_path)
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_else(|| written.relative_path.clone());
    library::upsert_extra_file(
        pool,
        &NewExtraFile {
            series_id,
            episode_file_id: written.episode_file_id,
            season_number: written.season_number,
            kind: "metadata".to_owned(),
            relative_path: written.relative_path,
            extension,
            consumer: Some(written.consumer.to_owned()),
            metadata_type: Some(written.metadata_type.to_owned()),
            hash: written.hash,
            ..NewExtraFile::default()
        },
    )
    .await?;
    Ok(())
}

/// A text file, unless what it would say is what it says; one kept under an
/// older name is moved first, and stays there while another file holds
/// the new one (D206).
async fn write_text(
    pool: &PgPool,
    context: &Context,
    mut written: Written<'_>,
    contents: &str,
) -> Result<(), sqlx::Error> {
    let hash = hash(contents);
    let path = context.folder.join(&written.relative_path);
    let existing = context
        .row(
            written.consumer,
            written.metadata_type,
            written.episode_file_id,
        )
        .cloned();
    if context.taken_by_other(&written.relative_path) {
        tracing::debug!(path = %path.display(), "another extra file is there; metadata not written");
        return Ok(());
    }
    let mut previous_hash = None;
    if let Some(existing) = &existing {
        previous_hash.clone_from(&existing.hash);
        if existing.relative_path != written.relative_path {
            let from = context.folder.join(&existing.relative_path);
            match follow_to_new_name(&from, &path).await {
                Followed::Moved => {}
                Followed::Gone => previous_hash = None,
                Followed::Stayed => return Ok(()),
            }
            library::move_extra_file(pool, existing.id, &written.relative_path, existing.copy)
                .await?;
        }
    }
    if previous_hash.as_deref() == Some(hash.as_str())
        && tokio::fs::try_exists(&path).await.unwrap_or(false)
    {
        return Ok(());
    }
    if write_file(&path, contents.as_bytes()).await {
        written.hash = Some(hash);
        record(pool, context.series.id, written).await?;
    }
    Ok(())
}

/// Where an image comes from.
enum Source {
    /// A cover kept under `MediaCover/` (D67).
    Cover(PathBuf),
    /// TMDB's image at this URL.
    Remote(String),
}

/// An image, when not there yet (upstream leaves one already there alone);
/// an episode's kept under an older name is moved instead.
async fn place_image(
    pool: &PgPool,
    context: &Context,
    written: Written<'_>,
    source: Source,
    tmdb: Option<&TmdbClient>,
) -> Result<(), sqlx::Error> {
    let path = context.folder.join(&written.relative_path);
    if tokio::fs::try_exists(&path).await.unwrap_or(true)
        || context.taken_by_other(&written.relative_path)
    {
        return Ok(());
    }
    if written.episode_file_id.is_some()
        && let Some(existing) = context.row(
            written.consumer,
            written.metadata_type,
            written.episode_file_id,
        )
        && existing.relative_path != written.relative_path
    {
        let from = context.folder.join(&existing.relative_path);
        if move_unless_taken(&from, &path).await.is_ok() {
            library::move_extra_file(pool, existing.id, &written.relative_path, existing.copy)
                .await?;
            return Ok(());
        }
    }
    let placed = match source {
        Source::Cover(cover) => match tokio::fs::copy(&cover, &path).await {
            Ok(_) => true,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "series image not written");
                false
            }
        },
        Source::Remote(url) => match tmdb {
            Some(tmdb) => download(tmdb, &url, &path).await,
            None => false,
        },
    };
    if placed {
        record(pool, context.series.id, written).await?;
    }
    Ok(())
}

fn episode_facts(episodes: &[&EpisodeView]) -> Vec<EpisodeFacts> {
    episodes
        .iter()
        .map(|episode| EpisodeFacts {
            season_number: episode.season_number,
            episode_number: episode.episode_number,
            title: episode.title.clone(),
            air_date: episode
                .air_date
                .map(|date| date.format("%Y-%m-%d").to_string()),
            overview: episode.overview.clone(),
        })
        .collect()
}

async fn episode_files(
    pool: &PgPool,
    context: &Context,
    file: &StoredFile,
    tmdb: Option<&TmdbClient>,
) -> Result<(), sqlx::Error> {
    let episodes = context.episodes_of(file);
    let Some(first) = episodes.first() else {
        return Ok(());
    };
    let season_number = Some(first.season_number);
    let facts = episode_facts(&episodes);
    for (player, settings) in &context.enabled.players {
        if settings.episode_metadata {
            let contents = match player {
                Player::Roksbox => roksbox_xml(&context.series_facts(), &facts),
                Player::Wdtv => wdtv_xml(context.series.id, &context.series_facts(), &facts),
            };
            let written = Written {
                consumer: player.consumer(),
                metadata_type: EPISODE_METADATA,
                relative_path: episode_metadata_path(&file.relative_path),
                episode_file_id: Some(file.id),
                season_number,
                hash: None,
            };
            write_text(pool, context, written, &contents).await?;
        }
        if settings.episode_images
            && let Some(url) = cover_url(&first.images, "screenshot")
        {
            let written = Written {
                consumer: player.consumer(),
                metadata_type: EPISODE_IMAGE,
                relative_path: episode_image_path(*player, &file.relative_path),
                episode_file_id: Some(file.id),
                season_number,
                hash: None,
            };
            place_image(pool, context, written, Source::Remote(url), tmdb).await?;
        }
    }
    Ok(())
}

/// `.plexmatch` and the players' series and season images: the series
/// image from the covers kept under `covers`.
async fn series_files(
    pool: &PgPool,
    context: &Context,
    covers: &Path,
    tmdb: Option<&TmdbClient>,
) -> Result<(), sqlx::Error> {
    if let Some(plex) = context.enabled.plex
        && plex.series_plex_match_file
    {
        let mapped: Vec<MappedFile> = context
            .files
            .iter()
            .filter_map(|file| {
                let episodes = context.episodes_of(file);
                Some(MappedFile {
                    relative_path: file.relative_path.clone(),
                    season_number: episodes.first()?.season_number,
                    episode_numbers: episodes
                        .iter()
                        .map(|episode| episode.episode_number)
                        .collect(),
                })
            })
            .collect();
        let series = &context.series;
        let contents = plexmatch(
            &series.title,
            series.year.unwrap_or(0),
            series.tvdb_id.as_deref().unwrap_or("0"),
            series.imdb_id.as_deref().unwrap_or_default(),
            plex.episode_mappings.then_some(mapped.as_slice()),
        );
        let written = Written {
            consumer: PLEX,
            metadata_type: SERIES_METADATA,
            relative_path: PLEXMATCH.to_owned(),
            episode_file_id: None,
            season_number: None,
            hash: None,
        };
        write_text(pool, context, written, &contents).await?;
    }
    let folder_names: Vec<String> = match std::fs::read_dir(&context.folder) {
        Ok(entries) => entries
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => Vec::new(),
    };
    let season_folders = season_folders(&folder_names);
    for (player, settings) in &context.enabled.players {
        if settings.series_images {
            // Upstream: the poster, else the first cover.
            let cover = ["poster.jpg", "fanart.jpg"]
                .iter()
                .find_map(|name| crate::media_cover::cover_file(covers, context.series.id, name));
            if let Some(cover) = cover {
                let written = Written {
                    consumer: player.consumer(),
                    metadata_type: SERIES_IMAGE,
                    relative_path: series_image_path(*player, &context.folder),
                    episode_file_id: None,
                    season_number: None,
                    hash: None,
                };
                place_image(pool, context, written, Source::Cover(cover), tmdb).await?;
            }
        }
        if settings.season_images {
            for season in &context.seasons {
                let Some(folder) = season_folders.get(&season.season_number) else {
                    continue;
                };
                let Some(url) = cover_url(&season.images, "poster") else {
                    continue;
                };
                let written = Written {
                    consumer: player.consumer(),
                    metadata_type: SEASON_IMAGE,
                    relative_path: season_image_path(*player, folder),
                    episode_file_id: None,
                    season_number: Some(season.season_number),
                    hash: None,
                };
                place_image(pool, context, written, Source::Remote(url), tmdb).await?;
            }
        }
    }
    Ok(())
}

/// After a refresh or rescan: every file of the enabled consumers; images
/// that come from TMDB only when `tmdb` can fetch them.
///
/// # Errors
/// The database's.
pub(super) async fn write_series(
    pool: &PgPool,
    covers: &Path,
    series_id: i32,
    tmdb: Option<&TmdbClient>,
) -> Result<(), sqlx::Error> {
    let Some(context) = load(pool, series_id).await? else {
        return Ok(());
    };
    series_files(pool, &context, covers, tmdb).await?;
    for file in &context.files {
        episode_files(pool, &context, file, tmdb).await?;
    }
    Ok(())
}

/// After an import: the file's XML, `.plexmatch` (its mappings change)
/// and the series image when not there yet.
///
/// # Errors
/// The database's.
pub(super) async fn write_imported(
    pool: &PgPool,
    covers: &Path,
    series_id: i32,
    episode_file_id: i32,
) -> Result<(), sqlx::Error> {
    let Some(context) = load(pool, series_id).await? else {
        return Ok(());
    };
    series_files(pool, &context, covers, None).await?;
    if let Some(file) = context.files.iter().find(|file| file.id == episode_file_id) {
        episode_files(pool, &context, file, None).await?;
    }
    Ok(())
}

/// After a rename: the episode's XML and image take its new name.
///
/// # Errors
/// The database's.
pub(super) async fn move_after_rename(
    pool: &PgPool,
    series_folder: &Path,
    episode_file_id: i32,
    episode_relative_path: &str,
) -> Result<(), sqlx::Error> {
    for extra in library::episode_files_extras(pool, &[episode_file_id]).await? {
        let player = match extra.consumer.as_deref() {
            Some(ROKSBOX) => Player::Roksbox,
            Some(WDTV) => Player::Wdtv,
            _ => continue,
        };
        let target = match extra.metadata_type.as_deref() {
            Some(EPISODE_METADATA) => episode_metadata_path(episode_relative_path),
            Some(EPISODE_IMAGE) => episode_image_path(player, episode_relative_path),
            _ => continue,
        };
        if extra.kind != "metadata" || target == extra.relative_path {
            continue;
        }
        let (from, to) = (
            series_folder.join(&extra.relative_path),
            series_folder.join(&target),
        );
        if let Err(error) = move_unless_taken(&from, &to).await {
            tracing::warn!(from = %from.display(), %error, "metadata file not moved after rename");
            continue;
        }
        library::move_extra_file(pool, extra.id, &target, extra.copy).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series() -> SeriesFacts {
        SeriesFacts {
            title: "Show & Co".to_owned(),
            genres: vec!["Drama".to_owned(), "Crime".to_owned()],
            actors: vec![
                ("A".to_owned(), "One".to_owned()),
                ("B".to_owned(), "Two".to_owned()),
                ("C".to_owned(), "Three".to_owned()),
                ("D".to_owned(), "Four".to_owned()),
            ],
            runtime: 42,
            certification: Some("tv-14".to_owned()),
        }
    }

    fn episodes() -> Vec<EpisodeFacts> {
        vec![
            EpisodeFacts {
                season_number: 1,
                episode_number: 2,
                title: Some("Two".to_owned()),
                air_date: Some("2020-01-02".to_owned()),
                overview: None,
            },
            EpisodeFacts {
                season_number: 1,
                episode_number: 3,
                title: Some("Three".to_owned()),
                air_date: None,
                overview: Some("Third.".to_owned()),
            },
        ]
    }

    #[test]
    fn roksbox_writes_a_video_per_episode() {
        assert_eq!(
            roksbox_xml(&series(), &episodes()[..1]),
            "<video>\n  <title>Show &amp; Co - 1x2 - Two</title>\n  <year>2020-01-02</year>\n  \
             <genre>Drama / Crime</genre>\n  <actors>A - One , B - Two , C - Three</actors>\n  \
             <description />\n  <length>42</length>\n  <mpaa>TV-14</mpaa>\n</video>"
        );
        let two = roksbox_xml(&SeriesFacts::default(), &episodes());
        assert_eq!(two.matches("<video>").count(), 2);
        assert!(two.contains("</video>\n<video>"), "{two}");
        assert!(
            two.contains("<mpaa>UNRATED</mpaa>"),
            "an episode without a rating is UNRATED: {two}"
        );
    }

    #[test]
    fn wdtv_writes_details_per_episode() {
        assert_eq!(
            wdtv_xml(7, &series(), &episodes()[1..]),
            "<details>\n  <id>7</id>\n  <title>Show &amp; Co - 1x03 - Three</title>\n  \
             <series_name>Show &amp; Co</series_name>\n  <episode_name>Three</episode_name>\n  \
             <season_number>01</season_number>\n  <episode_number>03</episode_number>\n  \
             <firstaired />\n  <genre>Drama / Crime</genre>\n  \
             <actor>A - One / B - Two / C - Three / D - Four</actor>\n  \
             <overview>Third.</overview>\n</details>"
        );
    }

    #[test]
    fn plexmatch_maps_files_when_asked() {
        let files = [
            MappedFile {
                relative_path: "Season 1/S01E01-E02.mkv".to_owned(),
                season_number: 1,
                episode_numbers: vec![1, 2],
            },
            MappedFile {
                relative_path: "Specials/S00E05.mkv".to_owned(),
                season_number: 0,
                episode_numbers: vec![5],
            },
        ];
        assert_eq!(
            plexmatch("Show", 2020, "123", "tt1", Some(&files)),
            "Title: Show\nYear: 2020\nTvdbId: 123\nImdbId: tt1\n\
             Episode: S01E01-E02: Season 1/S01E01-E02.mkv\nEpisode: SP05: Specials/S00E05.mkv\n"
        );
        assert_eq!(
            plexmatch("Show", 0, "0", "", None),
            "Title: Show\nYear: 0\nTvdbId: 0\nImdbId: \n"
        );
    }

    #[test]
    fn their_files_are_recognized() {
        use crate::metadata_files::kodi::FoundMetadata;
        let none = || None;
        assert_eq!(
            find_metadata_file(".plexmatch", none),
            Some((PLEX, FoundMetadata::SeriesMetadata))
        );
        assert_eq!(
            find_metadata_file("folder.jpg", none),
            Some((WDTV, FoundMetadata::SeriesImage))
        );
        assert_eq!(
            find_metadata_file("Season 02/folder.jpg", none),
            Some((WDTV, FoundMetadata::SeasonImage(2)))
        );
        assert_eq!(
            find_metadata_file("Specials/Specials.jpg", none),
            Some((ROKSBOX, FoundMetadata::SeasonImage(0)))
        );
        assert_eq!(
            find_metadata_file("Season 1/Show - S01E02.xml", || Some("details".to_owned())),
            Some((WDTV, FoundMetadata::EpisodeMetadata))
        );
        assert_eq!(
            find_metadata_file("Season 1/Show - S01E02.xml", || Some("video".to_owned())),
            Some((ROKSBOX, FoundMetadata::EpisodeMetadata))
        );
        assert_eq!(find_metadata_file("Season 1/Show - S01E02.xml", none), None);
        assert_eq!(
            find_metadata_file("Season 1/Show - S01E02.metathumb", none),
            Some((WDTV, FoundMetadata::EpisodeImage))
        );
        assert_eq!(
            find_metadata_file("Season 1/Show - S01E02.jpg", none),
            Some((ROKSBOX, FoundMetadata::EpisodeImage))
        );
        assert_eq!(
            find_metadata_file("Season 1/Show - S01E02-thumb.jpg", none),
            None
        );
        assert_eq!(
            xml_root_name("<?xml version=\"1.0\"?>\n<!-- x -->\n<details>"),
            Some("details")
        );
        assert_eq!(xml_root_name("<video><title/></video>"), Some("video"));
        assert_eq!(xml_root_name("plain"), None);
    }

    #[test]
    fn names_follow_upstream() {
        let names = ["Season 01", "season 2", "Specials", "Extras"].map(str::to_owned);
        let folders = season_folders(&names);
        assert_eq!(folders.get(&1).map(String::as_str), Some("Season 01"));
        assert_eq!(folders.get(&2).map(String::as_str), Some("season 2"));
        assert_eq!(folders.len(), 2, "specials get none, as upstream");
        assert_eq!(
            episode_metadata_path("Season 1/Show - S01E02.mkv"),
            "Season 1/Show - S01E02.xml"
        );
        assert_eq!(
            episode_image_path(Player::Wdtv, "Season 1/Show - S01E02.mkv"),
            "Season 1/Show - S01E02.metathumb"
        );
        assert_eq!(
            series_image_path(Player::Roksbox, Path::new("/tv/The Show (2020)")),
            "The Show (2020).jpg"
        );
        assert_eq!(
            season_image_path(Player::Roksbox, "Season 01"),
            "Season 01/Season 01.jpg"
        );
        assert_eq!(
            season_image_path(Player::Wdtv, "Season 01"),
            "Season 01/folder.jpg"
        );
    }
}
