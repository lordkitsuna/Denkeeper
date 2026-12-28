//! [`MetadataConsumers`]: `/api/v5/metadata` as a provider kind (upstream's
//! `Sonarr.Api.V5/Metadata`: `MetadataController`, `MetadataResource`; D70),
//! [`MovieMetadataConsumers`]: Radarr's `/api/v3/metadata` with Radarr's
//! four consumers and their settings (D148), and [`MusicMetadataConsumers`]:
//! Lidarr's `/api/v1/metadata` with its three (D177). No controller has
//! bulk routes; none has this.

use denkeeper_db::SaveProviderError;
use denkeeper_db::metadata::{self, MetadataDefinition};
use denkeeper_db::sqlx::{PgConnection, PgPool};
use denkeeper_profiles::Library;
use denkeeper_provider::{FieldDefinition, FieldType, SettingsFailure, ValueKind};
use serde_json::{Map, Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::provider_routes::{
    Definition, LIB_MOVIES, LIB_MUSIC, LIB_SHOWS, ProviderApi, ProviderImplementation,
    ProviderKind, api_of, library_of,
};
use crate::api::series_add::Failures;
use crate::metadata_files::other_consumers::{PLEX, ROKSBOX, WDTV};

/// The metadata consumers of one library (`LIB_*`).
pub(crate) struct MetadataKind<const KIND: u8>;

/// The shows' consumers, `/api/v5/metadata`.
pub(crate) type MetadataConsumers = MetadataKind<LIB_SHOWS>;
/// The movies' consumers, Radarr's `/api/v3/metadata`.
pub(crate) type MovieMetadataConsumers = MetadataKind<LIB_MOVIES>;
/// The music's consumers, Lidarr's `/api/v1/metadata`.
pub(crate) type MusicMetadataConsumers = MetadataKind<LIB_MUSIC>;

/// A consumer: its class, name, settings contract and fields.
pub(crate) type Consumer = (
    &'static str,
    &'static str,
    &'static str,
    Vec<FieldDefinition>,
);

/// `MetadataResource`'s own property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct MetadataOptions {
    pub enable: bool,
}

/// Upstream's Kodi consumer class name, also its files' `consumer`.
pub(crate) const KODI: &str = "XbmcMetadata";
/// Radarr's Emby (Legacy) consumer.
pub(crate) const MEDIA_BROWSER: &str = "MediaBrowserMetadata";

/// A checkbox field, as upstream's `XbmcMetadataSettings` declares them.
fn checkbox(name: &'static str, label: &str, help_text: &str, default: bool) -> FieldDefinition {
    FieldDefinition::new(
        name,
        label,
        FieldType::Checkbox,
        ValueKind::Bool,
        json!(default),
    )
    .with_help_text(help_text)
}

/// Upstream's `XbmcMetadataSettings`, with its English labels.
fn kodi_fields() -> Vec<FieldDefinition> {
    vec![
        checkbox(
            "seriesMetadata",
            "Series Metadata",
            "tvshow.nfo with full series metadata",
            true,
        ),
        checkbox(
            "seriesMetadataEpisodeGuide",
            "Series Metadata Episode Guide",
            "Include JSON formatted episode guide element in tvshow.nfo (Requires 'Series Metadata')",
            false,
        ),
        checkbox(
            "seriesMetadataUrl",
            "Series Metadata URL",
            "Include TheTVDB show URL in tvshow.nfo (can be combined with 'Series Metadata')",
            false,
        ),
        checkbox(
            "episodeMetadata",
            "Episode Metadata",
            "<filename>.nfo",
            true,
        ),
        checkbox(
            "episodeImageThumb",
            "Episode Metadata Image Thumbs",
            "Include image thumb tags in <filename>.nfo (Requires 'Episode Metadata')",
            false,
        ),
        checkbox(
            "seriesImages",
            "Series Images",
            "fanart.jpg, poster.jpg, banner.jpg",
            true,
        ),
        checkbox(
            "seasonImages",
            "Season Images",
            "season##-poster.jpg, season##-banner.jpg, season-specials-poster.jpg, season-specials-banner.jpg",
            true,
        ),
        checkbox(
            "episodeImages",
            "Episode Images",
            "<filename>-thumb.jpg",
            true,
        ),
    ]
}

/// Help texts of Roksbox's and WDTV's four fields: where each file goes.
type PlayerHelp = [&'static str; 4];
const ROKSBOX_HELP: PlayerHelp = [
    "Season##\\filename.xml",
    "Series Title.jpg",
    "Season ##.jpg",
    "Season##\\filename.jpg",
];
const WDTV_HELP: PlayerHelp = [
    "Season##\\filename.xml",
    "folder.jpg",
    "Season##\\folder.jpg",
    "Season##\\filename.metathumb",
];

/// Upstream's `RoksboxMetadataSettings` and `WdtvMetadataSettings`.
fn player_fields(help: &PlayerHelp) -> Vec<FieldDefinition> {
    vec![
        checkbox("episodeMetadata", "Episode Metadata", help[0], true),
        checkbox("seriesImages", "Series Images", help[1], true),
        checkbox("seasonImages", "Season Images", help[2], true),
        checkbox("episodeImages", "Episode Images", help[3], true),
    ]
}

/// Upstream's `PlexMetadataSettings`.
fn plex_fields() -> Vec<FieldDefinition> {
    vec![
        checkbox(
            "seriesPlexMatchFile",
            "Series Plex Match File",
            "Creates a .plexmatch file in the series folder",
            true,
        ),
        checkbox(
            "episodeMappings",
            "Episode Mappings",
            "Include episode mappings for all files in .plexmatch file",
            false,
        ),
    ]
}

/// A Radarr checkbox in a section of the form (`metadata`, `image`),
/// with no help text unless given.
fn movie_checkbox(
    name: &'static str,
    label: &str,
    help_text: Option<&str>,
    section: &'static str,
    default: bool,
) -> FieldDefinition {
    let field = FieldDefinition::new(
        name,
        label,
        FieldType::Checkbox,
        ValueKind::Bool,
        json!(default),
    )
    .with_section(section);
    match help_text {
        Some(help_text) => field.with_help_text(help_text),
        None => field,
    }
}

/// Radarr's `XbmcMetadataSettings`, with its English labels.
fn kodi_movie_fields() -> Vec<FieldDefinition> {
    vec![
        movie_checkbox(
            "movieMetadata",
            "Movie Metadata",
            Some(".nfo with full movie metadata"),
            "metadata",
            true,
        ),
        movie_checkbox(
            "useMovieNfo",
            "Use movie.nfo",
            Some("Write metadata to movie.nfo instead of the default <movie-filename>.nfo"),
            "metadata",
            false,
        ),
        FieldDefinition::new(
            "movieMetadataLanguage",
            "Movie Metadata Language",
            FieldType::Select,
            ValueKind::Integer,
            json!(1),
        )
        .with_select_options(denkeeper_indexers::movie_language_options())
        .with_help_text("Include selected language if available in .nfo")
        .with_section("metadata"),
        movie_checkbox(
            "movieMetadataURL",
            "Movie Metadata URL",
            Some("Include TMDb and IMDb movie URLs in .nfo"),
            "metadata",
            false,
        )
        .advanced(),
        movie_checkbox(
            "addCollectionName",
            "Movie Collection Name",
            Some("Include collection name in .nfo"),
            "metadata",
            true,
        )
        .advanced(),
        movie_checkbox(
            "movieImages",
            "Movie Images",
            Some("fanart.jpg, poster.jpg"),
            "image",
            true,
        ),
    ]
}

/// Radarr's `RoksboxMetadataSettings` and `WdtvMetadataSettings`.
fn movie_player_fields() -> Vec<FieldDefinition> {
    vec![
        movie_checkbox("movieMetadata", "Movie Metadata", None, "metadata", true),
        movie_checkbox("movieImages", "Movie Images", None, "image", true),
    ]
}

/// Radarr's consumers, by name as Radarr's schema lists them.
pub(crate) fn movie_implementations() -> Vec<Consumer> {
    vec![
        (
            MEDIA_BROWSER,
            "Emby (Legacy)",
            "MediaBrowserMetadataSettings",
            vec![movie_checkbox(
                "movieMetadata",
                "Movie Metadata",
                None,
                "metadata",
                true,
            )],
        ),
        (
            KODI,
            "Kodi (XBMC) / Emby",
            "XbmcMetadataSettings",
            kodi_movie_fields(),
        ),
        (
            ROKSBOX,
            "Roksbox",
            "RoksboxMetadataSettings",
            movie_player_fields(),
        ),
        (WDTV, "WDTV", "WdtvMetadataSettings", movie_player_fields()),
    ]
}

/// Lidarr's `XbmcMetadataSettings`, with its English labels.
fn kodi_music_fields() -> Vec<FieldDefinition> {
    vec![
        movie_checkbox(
            "artistMetadata",
            "Artist Metadata",
            Some("artist.nfo"),
            "metadata",
            true,
        ),
        movie_checkbox(
            "albumMetadata",
            "Album Metadata",
            Some("album.nfo"),
            "metadata",
            true,
        ),
        movie_checkbox("artistImages", "Artist Images", None, "image", true),
        movie_checkbox("albumImages", "Album Images", None, "image", true),
    ]
}

/// Lidarr's consumers, by name as its schema lists them.
pub(crate) fn music_implementations() -> Vec<Consumer> {
    vec![
        (
            KODI,
            "Kodi (XBMC) / Emby",
            "XbmcMetadataSettings",
            kodi_music_fields(),
        ),
        (
            ROKSBOX,
            "Roksbox",
            "RoksboxMetadataSettings",
            vec![
                movie_checkbox(
                    "trackMetadata",
                    "Track Metadata",
                    Some("Album\\filename.xml"),
                    "metadata",
                    true,
                ),
                movie_checkbox(
                    "artistImages",
                    "Artist Images",
                    Some("Artist Title.jpg"),
                    "image",
                    true,
                ),
                movie_checkbox(
                    "albumImages",
                    "Album Images",
                    Some("Album Title.jpg"),
                    "image",
                    true,
                ),
            ],
        ),
        (
            WDTV,
            "WDTV",
            "WdtvMetadataSettings",
            vec![movie_checkbox(
                "trackMetadata",
                "Track Metadata",
                None,
                "metadata",
                true,
            )],
        ),
    ]
}

/// Upstream's consumers, in the order `/api/v5/metadata/schema` has
/// listed them since D70 (upstream sorts by name; D148).
fn series_implementations() -> Vec<Consumer> {
    vec![
        (
            KODI,
            "Kodi (XBMC) / Emby",
            "XbmcMetadataSettings",
            kodi_fields(),
        ),
        (
            ROKSBOX,
            "Roksbox",
            "RoksboxMetadataSettings",
            player_fields(&ROKSBOX_HELP),
        ),
        (
            WDTV,
            "WDTV",
            "WdtvMetadataSettings",
            player_fields(&WDTV_HELP),
        ),
        (PLEX, "Plex", "PlexMetadataSettings", plex_fields()),
    ]
}

fn to_definition(row: MetadataDefinition) -> Definition<MetadataOptions> {
    Definition {
        name: row.name,
        implementation: row.implementation,
        config_contract: row.config_contract,
        settings: row.settings,
        tags: row.tags,
        options: MetadataOptions { enable: row.enable },
    }
}

fn to_row(definition: &Definition<MetadataOptions>) -> MetadataDefinition {
    MetadataDefinition {
        name: definition.name.clone(),
        implementation: definition.implementation.clone(),
        config_contract: definition.config_contract.clone(),
        settings: definition.settings.clone(),
        enable: definition.options.enable,
        tags: definition.tags.clone(),
    }
}

impl<const KIND: u8> MetadataKind<KIND> {
    const LIBRARY: Library = library_of(KIND);
}

impl<const KIND: u8> ProviderKind for MetadataKind<KIND> {
    type Options = MetadataOptions;

    const PATH: &'static str = "metadata";
    const NOUN: &'static str = "metadata";
    const BULK: bool = false;
    const API: ProviderApi = api_of(KIND);

    /// Upstream's four consumers (D70, D91), Radarr's (D148) or Lidarr's
    /// (D177).
    fn implementations() -> Vec<ProviderImplementation> {
        let (consumers, app) = match KIND {
            LIB_SHOWS => (series_implementations(), "sonarr"),
            LIB_MOVIES => (movie_implementations(), "radarr"),
            _ => (music_implementations(), "lidarr"),
        };
        consumers
            .into_iter()
            .map(
                |(implementation, implementation_name, config_contract, fields)| {
                    ProviderImplementation {
                        implementation,
                        implementation_name,
                        config_contract,
                        protocol: "",
                        fields,
                        info_link: format!(
                            "https://wiki.servarr.com/{app}/supported#{}",
                            implementation.to_lowercase()
                        ),
                        presets: Vec::new(),
                        validate: Box::new(|_| Vec::new()),
                    }
                },
            )
            .collect()
    }

    /// Upstream's `MetadataDefinition` default: off.
    fn default_options(_implementation: &ProviderImplementation) -> MetadataOptions {
        MetadataOptions::default()
    }

    fn options_from_body(
        body: &Value,
        _implementation: &ProviderImplementation,
    ) -> Result<MetadataOptions, ApiError> {
        let enable = body.as_object().and_then(|object| {
            object
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("enable"))
                .map(|(_, value)| value)
        });
        match enable {
            None | Some(Value::Null) => Ok(MetadataOptions { enable: false }),
            Some(Value::Bool(enable)) => Ok(MetadataOptions { enable: *enable }),
            Some(other) => Err(ApiError::BadRequest(format!(
                "Invalid metadata: 'enable' must be true or false, not {other}"
            ))),
        }
    }

    async fn validate_options(
        _api: &ApiState,
        _options: &MetadataOptions,
        _failures: &mut Failures,
    ) -> Result<(), ApiError> {
        Ok(())
    }

    /// `enable`, and Radarr's deprecation warning on Emby (Legacy)
    /// (`MediaBrowserMetadata.Message`).
    fn options_json(
        options: &MetadataOptions,
        implementation: Option<&ProviderImplementation>,
    ) -> Map<String, Value> {
        let mut map = Map::new();
        if KIND == LIB_MOVIES
            && implementation.is_some_and(|found| found.implementation == MEDIA_BROWSER)
        {
            map.insert(
                "message".to_owned(),
                json!({
                    "message": "Media Browser metadata is deprecated, support will be removed completely in v6.",
                    "type": "warning"
                }),
            );
        }
        map.insert("enable".to_owned(), Value::Bool(options.enable));
        map
    }

    fn is_enabled(options: &MetadataOptions) -> bool {
        options.enable
    }

    /// No bulk routes (`BULK` is false).
    fn apply_bulk(_options: &mut MetadataOptions, _body: &Value) -> Result<(), ApiError> {
        Ok(())
    }

    async fn list(pool: &PgPool) -> Result<Vec<(i32, Definition<MetadataOptions>)>, ApiError> {
        Ok(metadata::metadata_consumers(pool, Self::LIBRARY)
            .await?
            .into_iter()
            .map(|row| (row.id, to_definition(row.definition)))
            .collect())
    }

    async fn get(pool: &PgPool, id: i32) -> Result<Option<Definition<MetadataOptions>>, ApiError> {
        Ok(metadata::metadata_consumer(pool, Self::LIBRARY, id)
            .await?
            .map(|row| to_definition(row.definition)))
    }

    async fn insert(
        pool: &PgPool,
        definition: &Definition<MetadataOptions>,
    ) -> Result<i32, SaveProviderError> {
        metadata::insert_metadata_consumer(pool, Self::LIBRARY, &to_row(definition)).await
    }

    async fn update(
        connection: &mut PgConnection,
        id: i32,
        definition: &Definition<MetadataOptions>,
    ) -> Result<bool, SaveProviderError> {
        metadata::update_metadata_consumer(connection, Self::LIBRARY, id, &to_row(definition)).await
    }

    async fn delete(pool: &PgPool, ids: &[i32]) -> Result<(), ApiError> {
        metadata::delete_metadata_consumers(pool, Self::LIBRARY, ids).await?;
        Ok(())
    }

    /// Upstream's `MetadataBase.Test()`: nothing to reach.
    async fn test(
        _api: &ApiState,
        _definition: &Definition<MetadataOptions>,
    ) -> Vec<SettingsFailure> {
        Vec::new()
    }

    async fn action(_name: &str, _definition: &Definition<MetadataOptions>) -> Value {
        Value::Null
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enable_is_read_in_any_case_and_must_be_a_boolean() {
        let implementation = &MetadataConsumers::implementations()[0];
        let read = |body| MetadataConsumers::options_from_body(&body, implementation);
        assert!(
            read(json!({"ENABLE": true})).unwrap().enable,
            "enable is read in any letter case"
        );
        assert!(
            !read(json!({})).unwrap().enable,
            "no enable field means off"
        );
        assert!(
            read(json!({"enable": "yes"})).is_err(),
            "an enable that isn't a boolean is refused"
        );
        assert_eq!(implementation.fields.len(), 8);
    }
}
