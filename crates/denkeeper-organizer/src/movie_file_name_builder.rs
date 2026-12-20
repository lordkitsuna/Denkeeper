//! Radarr's `FileNameBuilder`, `FileNameSampleService` and
//! `FileNameValidation` for movies (D141): movie file and folder names
//! from Radarr's naming settings. Ported from Radarr (GPLv3, Copyright
//! Team Radarr). Media info isn't read (D28): its tokens are empty.

use std::sync::LazyLock;

use denkeeper_parser::movie_language::MovieIsoLanguage;
use denkeeper_parser::movie_title_parser::parse_movie_title;
use denkeeper_parser::upstream_regex::{Captures, Options, UpstreamRegex};

use crate::file_name_builder::{NamingFormatError, truncate};
use crate::naming_config::{ColonReplacement, NamingConfig};
use crate::naming_input::NamingFormat;
use crate::title_forms;
use crate::token_match::{TokenMatch, Tokens};

static TITLE: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"(?<tag>\{(?<prefix>[-{ ._\[(]*)(?:imdb(?:id)?-|edition-))?\{(?<prefix>[-{ ._\[(]*)(?<token>(?:[a-z0-9]+)(?:(?<separator>[- ._]+)(?:[a-z0-9]+))?)(?::(?<customFormat>[ ,a-z0-9|+-]+(?<![- ])))?(?<suffix>[-} ._)\]]*)\}",
        Options::IGNORE_CASE,
    )
});
static RELEASE_YEAR: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"\{[-{ ._\[(]*Release[- ._]Year[-} ._)\]]*\}",
        Options::IGNORE_CASE,
    )
});
static MOVIE_TITLE: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"(?<token>\{(?:Movie)(?<separator>[- ._])(?:Clean)?(?:OriginalTitle|Title(?:The)?)(?::(?<customFormat>[a-z0-9|-]+))?\})",
        Options::IGNORE_CASE,
    )
});
static TRIM_SEPARATORS: LazyLock<UpstreamRegex> =
    LazyLock::new(|| UpstreamRegex::fixed(r"[- ._]+$", Options::NONE));
static DEPRECATED_FOLDER_TOKENS: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"(\{[- ._\[\(]?(?:Original[- ._](?:Title|Filename)|Release[- ._]Group|Edition[- ._]Tags|Quality[- ._](?:Full|Title|Proper|Real)|MediaInfo[- ._](?:Video|VideoCodec|VideoBitDepth|Audio|AudioCodec|AudioChannels|AudioLanguages|AudioLanguagesAll|SubtitleLanguages|SubtitleLanguagesAll|3D|Simple|Full|VideoDynamicRange|VideoDynamicRangeType))[- ._\]\)]?\})",
        Options::IGNORE_CASE,
    )
});
static ORIGINAL_TOKEN: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"(\{Original[- ._](?:Title|Filename)\})",
        Options::IGNORE_CASE,
    )
});
static ORDINAL: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"((?:\b|_)\d{1,3}(?:st|th|rd|nd|mm)(?:\b|_))",
        Options::IGNORE_CASE,
    )
});
static UPPER_EDITION: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"((?:\b|_)(?:IMAX|3D|SDR|HDR|DV)(?:\b|_))",
        Options::IGNORE_CASE,
    )
});

/// Radarr's `NamingConfig`; the API sends the colon replacement's number
/// (0 to 4: Radarr has no custom replacement).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieNamingConfig {
    pub rename_movies: bool,
    pub replace_illegal_characters: bool,
    pub colon_replacement: ColonReplacement,
    pub standard_movie_format: String,
    pub movie_folder_format: String,
}

impl Default for MovieNamingConfig {
    /// Radarr's `NamingConfig.Default`.
    fn default() -> Self {
        Self {
            rename_movies: false,
            replace_illegal_characters: true,
            colon_replacement: ColonReplacement::Smart,
            standard_movie_format: "{Movie Title} ({Release Year}) {Quality Full}".to_owned(),
            movie_folder_format: "{Movie Title} ({Release Year})".to_owned(),
        }
    }
}

impl MovieNamingConfig {
    /// The shows' config with these cleaning rules, for the shared helpers.
    fn cleaning(&self) -> NamingConfig {
        NamingConfig {
            replace_illegal_characters: self.replace_illegal_characters,
            colon_replacement: self.colon_replacement,
            ..NamingConfig::default()
        }
    }
}

/// The movie fields naming reads (Radarr's `Movie` and `MovieMetadata`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NamingMovie {
    pub title: String,
    pub original_title: Option<String>,
    /// 0 when unknown.
    pub year: i32,
    pub imdb_id: Option<String>,
    pub tmdb_id: i64,
    pub certification: Option<String>,
    pub collection_title: Option<String>,
    /// Translated titles by Radarr language id.
    pub translations: Vec<(i32, String)>,
}

/// The movie file (Radarr's `MovieFile`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NamingMovieFile {
    pub scene_name: Option<String>,
    /// Relative to the movie folder; the path stands in without one.
    pub relative_path: Option<String>,
    pub path: Option<String>,
    pub release_group: Option<String>,
    pub edition: Option<String>,
    /// The quality definition's title (`Bluray-1080p`); empty for none.
    pub quality_title: String,
    pub revision_version: i32,
    pub revision_real: i32,
}

/// Radarr's `BuildFileName`: the file's name without its extension,
/// folders from the format joined by `/`; the original name when renaming
/// is off.
///
/// # Errors
/// The standard movie format is empty while renaming is on.
pub fn build_movie_file_name(
    config: &MovieNamingConfig,
    movie: &NamingMovie,
    file: &NamingMovieFile,
    formats: &[NamingFormat],
) -> Result<String, NamingFormatError> {
    if !config.rename_movies {
        return Ok(original_title(file, false));
    }
    if config.standard_movie_format.trim().is_empty() {
        return Err(NamingFormatError("Standard movie format cannot be empty"));
    }
    let pattern = &config.standard_movie_format;
    let multiple_tokens = TITLE.captures_all(pattern).len() > 1;
    let mut tokens = Tokens::default();
    add_movie_tokens(&mut tokens, movie);
    add_release_year_tokens(&mut tokens, movie.year);
    add_id_tokens(&mut tokens, movie);
    add_quality_tokens(&mut tokens, file);
    add_file_tokens(&mut tokens, file, multiple_tokens);
    add_edition_tokens(&mut tokens, file);
    add_custom_format_tokens(&mut tokens, formats);
    let cleaning = config.cleaning();
    let mut components = Vec::new();
    for part in pattern.split(['\\', '/']).filter(|part| !part.is_empty()) {
        let component = replace_tokens(part, &tokens, &cleaning);
        let component = title_forms::collapse_separators(component.trim());
        let component = TRIM_SEPARATORS.replace_all(&component, "");
        let component = component.replace("{ellipsis}", "...");
        let component = title_forms::replace_reserved_device_names(&component);
        if !component.trim().is_empty() {
            components.push(component);
        }
    }
    Ok(components.join("/"))
}

/// Radarr's `GetMovieFolder`: the folder (or folders, `/` between) the
/// movie folder format names.
#[must_use]
pub fn movie_folder(config: &MovieNamingConfig, movie: &NamingMovie) -> String {
    let mut tokens = Tokens::default();
    add_movie_tokens(&mut tokens, movie);
    add_release_year_tokens(&mut tokens, movie.year);
    add_id_tokens(&mut tokens, movie);
    let cleaning = config.cleaning();
    let mut components = Vec::new();
    for part in config
        .movie_folder_format
        .split(['\\', '/'])
        .filter(|part| !part.is_empty())
    {
        let component = replace_tokens(part, &tokens, &cleaning);
        let component = title_forms::clean_folder_name(&component);
        let component = component.replace("{ellipsis}", "...");
        let component = title_forms::replace_reserved_device_names(&component);
        if !component.trim().is_empty() {
            components.push(component);
        }
    }
    components.join("/")
}

fn add_movie_tokens<'a>(tokens: &mut Tokens<'a>, movie: &'a NamingMovie) {
    tokens.set("{Movie Title}", move |m| {
        Some(truncate(language_title(movie, m), m))
    });
    tokens.set("{Movie CleanTitle}", move |m| {
        Some(truncate(
            &title_forms::clean_title(language_title(movie, m)),
            m,
        ))
    });
    tokens.set("{Movie TitleThe}", move |m| {
        Some(truncate(&title_forms::title_the(&movie.title), m))
    });
    tokens.set("{Movie CleanTitleThe}", move |m| {
        Some(truncate(&title_forms::clean_title_the(&movie.title), m))
    });
    tokens.set("{Movie TitleFirstCharacter}", move |m| {
        Some(title_forms::title_first_character(&title_forms::title_the(
            language_title(movie, m),
        )))
    });
    let original = movie.original_title.as_deref().unwrap_or_default();
    tokens.set("{Movie OriginalTitle}", move |m| {
        Some(truncate(original, m))
    });
    tokens.set("{Movie CleanOriginalTitle}", move |m| {
        Some(truncate(&title_forms::clean_title(original), m))
    });
    tokens.text(
        "{Movie Certification}",
        movie.certification.clone().unwrap_or_default(),
    );
    let collection = movie.collection_title.as_deref().unwrap_or_default();
    tokens.set("{Movie Collection}", move |m| Some(truncate(collection, m)));
    tokens.set("{Movie CollectionThe}", move |m| {
        Some(truncate(&title_forms::title_the(collection), m))
    });
    tokens.set("{Movie CleanCollectionThe}", move |m| {
        Some(truncate(&title_forms::clean_title_the(collection), m))
    });
}

/// Radarr's `GetLanguageTitle`: `{Movie Title:DE}` (ISO codes, `|`
/// between) is the first known code's translation, else the title.
fn language_title<'a>(movie: &'a NamingMovie, matched: &TokenMatch) -> &'a str {
    if let Some(codes) = matched.custom_format.as_deref() {
        for code in codes.split('|') {
            let Some(language) = MovieIsoLanguage::find(&code.to_lowercase()) else {
                continue;
            };
            return movie
                .translations
                .iter()
                .find(|(id, _)| *id == language.language.id)
                .map_or(movie.title.as_str(), |(_, title)| title.as_str());
        }
    }
    &movie.title
}

fn add_release_year_tokens(tokens: &mut Tokens<'_>, year: i32) {
    tokens.text(
        "{Release Year}",
        if year == 0 {
            String::new()
        } else {
            year.to_string()
        },
    );
}

fn add_id_tokens(tokens: &mut Tokens<'_>, movie: &NamingMovie) {
    tokens.text("{ImdbId}", movie.imdb_id.clone().unwrap_or_default());
    tokens.text("{TmdbId}", movie.tmdb_id.to_string());
}

fn add_quality_tokens(tokens: &mut Tokens<'_>, file: &NamingMovieFile) {
    if file.quality_title.is_empty() {
        for token in [
            "{Quality Full}",
            "{Quality Title}",
            "{Quality Proper}",
            "{Quality Real}",
        ] {
            tokens.text(token, String::new());
        }
        return;
    }
    let proper = if file.revision_version > 1 {
        "Proper"
    } else {
        ""
    };
    let real = if file.revision_real > 0 { "REAL" } else { "" };
    tokens.text(
        "{Quality Full}",
        format!("{} {proper} {real}", file.quality_title),
    );
    tokens.text("{Quality Title}", file.quality_title.clone());
    tokens.text("{Quality Proper}", proper.to_owned());
    tokens.text("{Quality Real}", real.to_owned());
}

fn add_file_tokens(tokens: &mut Tokens<'_>, file: &NamingMovieFile, multiple_tokens: bool) {
    tokens.text("{Original Title}", original_title(file, multiple_tokens));
    tokens.text(
        "{Original Filename}",
        original_file_name(file, multiple_tokens),
    );
    let group = file.release_group.clone().filter(|g| !g.trim().is_empty());
    tokens.set("{Release Group}", move |m| {
        Some(match &group {
            Some(group) => truncate(group, m),
            None => m.default_value("Radarr"),
        })
    });
}

fn add_edition_tokens(tokens: &mut Tokens<'_>, file: &NamingMovieFile) {
    if let Some(edition) = file.edition.as_deref().filter(|e| !e.trim().is_empty()) {
        let edition = edition_token(edition);
        tokens.set("{Edition Tags}", move |m| Some(truncate(&edition, m)));
    }
}

/// Radarr's `GetEditionToken`: title case, ordinals lower case, IMAX, 3D,
/// SDR, HDR and DV upper case.
fn edition_token(edition: &str) -> String {
    let edition = title_case(&edition.to_lowercase());
    let edition = ORDINAL.replace_with(&edition, |found| {
        found.number(1).map_or("", |c| c.as_str()).to_lowercase()
    });
    UPPER_EDITION.replace_with(&edition, |found| {
        found.number(1).map_or("", |c| c.as_str()).to_uppercase()
    })
}

/// .NET's `TextInfo.ToTitleCase` on lower-case text: each word's first
/// letter upper case.
fn title_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start = true;
    for character in text.chars() {
        if character.is_alphanumeric() || character == '\'' {
            if start {
                out.extend(character.to_uppercase());
            } else {
                out.push(character);
            }
            start = false;
        } else {
            out.push(character);
            start = true;
        }
    }
    out
}

fn add_custom_format_tokens<'a>(tokens: &mut Tokens<'a>, formats: &'a [NamingFormat]) {
    tokens.set("{Custom Formats}", move |m| {
        let included = formats.iter().filter(|f| f.include_when_renaming);
        let names: Vec<&str> = match m.custom_format.as_deref() {
            Some(filter) => match filter.strip_prefix('-') {
                Some(excluded) => {
                    let excluded: Vec<&str> = excluded.split(',').collect();
                    included
                        .filter(|f| !excluded.contains(&f.name.as_str()))
                        .map(|f| f.name.as_str())
                        .collect()
                }
                None => {
                    let wanted: Vec<&str> = filter.split(',').collect();
                    included
                        .filter(|f| wanted.contains(&f.name.as_str()))
                        .map(|f| f.name.as_str())
                        .collect()
                }
            },
            None => included.map(|f| f.name.as_str()).collect(),
        };
        Some(names.join(" "))
    });
    tokens.set("{Custom Format}", move |m| {
        Some(m.custom_format.as_deref().map_or_else(String::new, |name| {
            formats
                .iter()
                .find(|f| f.include_when_renaming && f.name == name)
                .map_or_else(String::new, |f| f.name.clone())
        }))
    });
}

/// Radarr's `GetOriginalTitle`: the scene name, else the file's name.
fn original_title(file: &NamingMovieFile, multiple_tokens: bool) -> String {
    let defaults = NamingConfig::default();
    match file.scene_name.as_deref().filter(|n| !n.trim().is_empty()) {
        Some(scene) => title_forms::clean_file_name(scene, &defaults),
        None => title_forms::clean_file_name(&original_file_name(file, multiple_tokens), &defaults),
    }
}

/// Radarr's `GetOriginalFileName`: empty beside other tokens.
fn original_file_name(file: &NamingMovieFile, multiple_tokens: bool) -> String {
    if multiple_tokens {
        return String::new();
    }
    let path = file
        .relative_path
        .as_deref()
        .filter(|p| !p.trim().is_empty())
        .or(file.path.as_deref())
        .unwrap_or_default();
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    match name.rfind('.') {
        Some(dot) if dot > 0 => name[..dot].to_owned(),
        _ => name.to_owned(),
    }
}

fn replace_tokens(pattern: &str, tokens: &Tokens<'_>, config: &NamingConfig) -> String {
    TITLE.replace_with(pattern, |found| replace_token(found, tokens, config))
}

/// Radarr's `ReplaceToken`: unknown tokens are empty; the token's case
/// sets the value's; the tag (`{imdb-`, `{edition-`) and the prefix and
/// suffix only around a value.
fn replace_token(found: &Captures<'_>, tokens: &Tokens<'_>, config: &NamingConfig) -> String {
    let matched = TokenMatch {
        prefix: found.value("prefix").to_owned(),
        separator: found.value("separator").to_owned(),
        suffix: found.value("suffix").to_owned(),
        token: found.value("token").to_owned(),
        custom_format: Some(found.value("customFormat"))
            .filter(|format| !format.trim().is_empty())
            .map(str::to_owned),
    };
    let mut text = tokens.value(&matched).unwrap_or_default().trim().to_owned();
    let letters = || matched.token.chars().filter(|c| c.is_alphabetic());
    if letters().all(char::is_lowercase) {
        text = text.to_lowercase();
    } else if letters().all(char::is_uppercase) {
        text = text.to_uppercase();
    }
    if !matched.separator.trim().is_empty() {
        text = text.replace(' ', &matched.separator);
    }
    let text = title_forms::clean_file_name(&text, config);
    if text.trim().is_empty() {
        return text;
    }
    format!(
        "{}{}{text}{}",
        found.value("tag"),
        matched.prefix,
        matched.suffix
    )
}

/// Radarr's `FileNameSampleService` movie: "The Movie: Title" (2010),
/// Bluray-1080p Proper by EVOLVE, an "Ultimate extended edition", formats
/// "Surround Sound" and "x264". Without media info.
fn sample() -> (NamingMovie, NamingMovieFile, Vec<NamingFormat>) {
    (
        NamingMovie {
            title: "The Movie: Title".to_owned(),
            original_title: Some("The Original Movie Title".to_owned()),
            year: 2010,
            imdb_id: Some("tt0066921".to_owned()),
            tmdb_id: 345_691,
            certification: Some("R".to_owned()),
            collection_title: Some("The Movie Collection".to_owned()),
            translations: Vec::new(),
        },
        NamingMovieFile {
            scene_name: Some("The.Movie.Title.2010.1080p.BluRay.DTS.x264-EVOLVE".to_owned()),
            relative_path: Some("The.Movie.Title.2010.1080p.BluRay.DTS.x264-EVOLVE.mkv".to_owned()),
            path: None,
            release_group: Some("EVOLVE".to_owned()),
            edition: Some("Ultimate extended edition".to_owned()),
            quality_title: "Bluray-1080p".to_owned(),
            revision_version: 2,
            revision_real: 0,
        },
        vec![
            NamingFormat {
                name: "Surround Sound".to_owned(),
                include_when_renaming: true,
            },
            NamingFormat {
                name: "x264".to_owned(),
                include_when_renaming: true,
            },
        ],
    )
}

/// Radarr's `GetMovieSample`: the sample's file name; empty for an empty
/// format.
#[must_use]
pub fn movie_file_sample(config: &MovieNamingConfig) -> String {
    let (movie, file, formats) = sample();
    build_movie_file_name(config, &movie, &file, &formats).unwrap_or_default()
}

/// Radarr's `GetMovieFolderSample`.
#[must_use]
pub fn movie_folder_sample(config: &MovieNamingConfig) -> String {
    movie_folder(config, &sample().0)
}

/// Radarr's `ValidMovieFormatValidator`: the movie's title and year, or an
/// original title or file name.
#[must_use]
pub fn is_valid_movie_format(format: &str) -> bool {
    let original = ORIGINAL_TOKEN.is_match(format);
    original || (MOVIE_TITLE.is_match(format) && RELEASE_YEAR.is_match(format))
}

/// Radarr's `ValidMovieFolderFormatValidator`: a movie title token.
#[must_use]
pub fn is_valid_movie_folder_format(format: &str) -> bool {
    MOVIE_TITLE.is_match(format)
}

/// Radarr's `IllegalMovieFolderTokensValidator`: the file tokens a folder
/// format may not hold, `, ` between; `None` when there are none.
#[must_use]
pub fn deprecated_folder_tokens(format: &str) -> Option<String> {
    let found: Vec<String> = DEPRECATED_FOLDER_TOKENS
        .captures_all(format)
        .into_iter()
        .map(|found| found.whole().as_str().to_owned())
        .collect();
    (!found.is_empty()).then(|| found.join(", "))
}

/// Radarr's `ValidateMovieFilename`: the sample's name must parse as a
/// movie release.
#[must_use]
pub fn sample_parses(config: &MovieNamingConfig) -> bool {
    parse_movie_title(&movie_file_sample(config), false).is_some()
}
