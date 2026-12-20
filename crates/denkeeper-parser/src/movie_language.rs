//! Movie languages as upstream Radarr defines them
//! (`NzbDrone.Core/Languages/Language.cs`, D126) and its ISO 639 table
//! (`Parser/IsoLanguages.cs`). Their ids differ from the shows' (Radarr's
//! Hindi is 26, Sonarr's 27) and Radarr has languages Sonarr lacks
//! (Telugu, Kannada, Mongolian, ...), so they are a table of their own, as
//! the movie qualities are (D100). Ids and names are part of the API v3 and
//! stored data, so they are copied exactly (generated from upstream's
//! source). Ported from Radarr (GPLv3, Copyright Team Radarr).

use serde::Serialize;

/// One of Radarr's languages. Equal when the ids are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct MovieLanguage {
    pub id: i32,
    pub name: &'static str,
}

impl MovieLanguage {
    pub const UNKNOWN: Self = Self {
        id: 0,
        name: "Unknown",
    };
    pub const ENGLISH: Self = Self {
        id: 1,
        name: "English",
    };
    pub const FRENCH: Self = Self {
        id: 2,
        name: "French",
    };
    pub const SPANISH: Self = Self {
        id: 3,
        name: "Spanish",
    };
    pub const GERMAN: Self = Self {
        id: 4,
        name: "German",
    };
    pub const ITALIAN: Self = Self {
        id: 5,
        name: "Italian",
    };
    pub const DANISH: Self = Self {
        id: 6,
        name: "Danish",
    };
    pub const DUTCH: Self = Self {
        id: 7,
        name: "Dutch",
    };
    pub const JAPANESE: Self = Self {
        id: 8,
        name: "Japanese",
    };
    pub const ICELANDIC: Self = Self {
        id: 9,
        name: "Icelandic",
    };
    pub const CHINESE: Self = Self {
        id: 10,
        name: "Chinese",
    };
    pub const RUSSIAN: Self = Self {
        id: 11,
        name: "Russian",
    };
    pub const POLISH: Self = Self {
        id: 12,
        name: "Polish",
    };
    pub const VIETNAMESE: Self = Self {
        id: 13,
        name: "Vietnamese",
    };
    pub const SWEDISH: Self = Self {
        id: 14,
        name: "Swedish",
    };
    pub const NORWEGIAN: Self = Self {
        id: 15,
        name: "Norwegian",
    };
    pub const FINNISH: Self = Self {
        id: 16,
        name: "Finnish",
    };
    pub const TURKISH: Self = Self {
        id: 17,
        name: "Turkish",
    };
    pub const PORTUGUESE: Self = Self {
        id: 18,
        name: "Portuguese",
    };
    pub const FLEMISH: Self = Self {
        id: 19,
        name: "Flemish",
    };
    pub const GREEK: Self = Self {
        id: 20,
        name: "Greek",
    };
    pub const KOREAN: Self = Self {
        id: 21,
        name: "Korean",
    };
    pub const HUNGARIAN: Self = Self {
        id: 22,
        name: "Hungarian",
    };
    pub const HEBREW: Self = Self {
        id: 23,
        name: "Hebrew",
    };
    pub const LITHUANIAN: Self = Self {
        id: 24,
        name: "Lithuanian",
    };
    pub const CZECH: Self = Self {
        id: 25,
        name: "Czech",
    };
    pub const HINDI: Self = Self {
        id: 26,
        name: "Hindi",
    };
    pub const ROMANIAN: Self = Self {
        id: 27,
        name: "Romanian",
    };
    pub const THAI: Self = Self {
        id: 28,
        name: "Thai",
    };
    pub const BULGARIAN: Self = Self {
        id: 29,
        name: "Bulgarian",
    };
    pub const PORTUGUESE_BRAZIL: Self = Self {
        id: 30,
        name: "Portuguese (Brazil)",
    };
    pub const ARABIC: Self = Self {
        id: 31,
        name: "Arabic",
    };
    pub const UKRAINIAN: Self = Self {
        id: 32,
        name: "Ukrainian",
    };
    pub const PERSIAN: Self = Self {
        id: 33,
        name: "Persian",
    };
    pub const BENGALI: Self = Self {
        id: 34,
        name: "Bengali",
    };
    pub const SLOVAK: Self = Self {
        id: 35,
        name: "Slovak",
    };
    pub const LATVIAN: Self = Self {
        id: 36,
        name: "Latvian",
    };
    pub const SPANISH_LATINO: Self = Self {
        id: 37,
        name: "Spanish (Latino)",
    };
    pub const CATALAN: Self = Self {
        id: 38,
        name: "Catalan",
    };
    pub const CROATIAN: Self = Self {
        id: 39,
        name: "Croatian",
    };
    pub const SERBIAN: Self = Self {
        id: 40,
        name: "Serbian",
    };
    pub const BOSNIAN: Self = Self {
        id: 41,
        name: "Bosnian",
    };
    pub const ESTONIAN: Self = Self {
        id: 42,
        name: "Estonian",
    };
    pub const TAMIL: Self = Self {
        id: 43,
        name: "Tamil",
    };
    pub const INDONESIAN: Self = Self {
        id: 44,
        name: "Indonesian",
    };
    pub const TELUGU: Self = Self {
        id: 45,
        name: "Telugu",
    };
    pub const MACEDONIAN: Self = Self {
        id: 46,
        name: "Macedonian",
    };
    pub const SLOVENIAN: Self = Self {
        id: 47,
        name: "Slovenian",
    };
    pub const MALAYALAM: Self = Self {
        id: 48,
        name: "Malayalam",
    };
    pub const KANNADA: Self = Self {
        id: 49,
        name: "Kannada",
    };
    pub const ALBANIAN: Self = Self {
        id: 50,
        name: "Albanian",
    };
    pub const AFRIKAANS: Self = Self {
        id: 51,
        name: "Afrikaans",
    };
    pub const MARATHI: Self = Self {
        id: 52,
        name: "Marathi",
    };
    pub const TAGALOG: Self = Self {
        id: 53,
        name: "Tagalog",
    };
    pub const URDU: Self = Self {
        id: 54,
        name: "Urdu",
    };
    pub const ROMANSH: Self = Self {
        id: 55,
        name: "Romansh",
    };
    pub const MONGOLIAN: Self = Self {
        id: 56,
        name: "Mongolian",
    };
    pub const GEORGIAN: Self = Self {
        id: 57,
        name: "Georgian",
    };
    pub const IRISH: Self = Self {
        id: 58,
        name: "Irish",
    };
    pub const ANY: Self = Self {
        id: -1,
        name: "Any",
    };
    pub const ORIGINAL: Self = Self {
        id: -2,
        name: "Original",
    };

    /// Upstream's `Language.All`, in its order (not the ids': Romanian
    /// comes before Hindi).
    pub const ALL: [Self; 61] = [
        Self::UNKNOWN,
        Self::ENGLISH,
        Self::FRENCH,
        Self::SPANISH,
        Self::GERMAN,
        Self::ITALIAN,
        Self::DANISH,
        Self::DUTCH,
        Self::JAPANESE,
        Self::ICELANDIC,
        Self::CHINESE,
        Self::RUSSIAN,
        Self::POLISH,
        Self::VIETNAMESE,
        Self::SWEDISH,
        Self::NORWEGIAN,
        Self::FINNISH,
        Self::TURKISH,
        Self::PORTUGUESE,
        Self::FLEMISH,
        Self::GREEK,
        Self::KOREAN,
        Self::HUNGARIAN,
        Self::HEBREW,
        Self::LITHUANIAN,
        Self::CZECH,
        Self::ROMANIAN,
        Self::HINDI,
        Self::THAI,
        Self::BULGARIAN,
        Self::PORTUGUESE_BRAZIL,
        Self::ARABIC,
        Self::UKRAINIAN,
        Self::PERSIAN,
        Self::BENGALI,
        Self::SLOVAK,
        Self::LATVIAN,
        Self::SPANISH_LATINO,
        Self::CATALAN,
        Self::CROATIAN,
        Self::SERBIAN,
        Self::BOSNIAN,
        Self::ESTONIAN,
        Self::TAMIL,
        Self::INDONESIAN,
        Self::TELUGU,
        Self::MACEDONIAN,
        Self::SLOVENIAN,
        Self::MALAYALAM,
        Self::KANNADA,
        Self::ALBANIAN,
        Self::AFRIKAANS,
        Self::MARATHI,
        Self::TAGALOG,
        Self::URDU,
        Self::ROMANSH,
        Self::MONGOLIAN,
        Self::GEORGIAN,
        Self::IRISH,
        Self::ANY,
        Self::ORIGINAL,
    ];

    #[must_use]
    pub fn by_id(id: i32) -> Option<Self> {
        Self::ALL.into_iter().find(|language| language.id == id)
    }

    /// By name, ignoring case (upstream's cast from a string).
    #[must_use]
    pub fn by_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|language| language.name.eq_ignore_ascii_case(name))
    }
}

impl std::fmt::Display for MovieLanguage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.name)
    }
}

/// An ISO 639 entry of Radarr's: two-letter code, country (empty for
/// none), three-letter (639-2/T) code (empty for Portuguese (Brazil)),
/// English name and the language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovieIsoLanguage {
    pub two_letter_code: &'static str,
    pub country_code: &'static str,
    pub three_letter_code: &'static str,
    pub english_name: &'static str,
    pub language: MovieLanguage,
}

const fn iso(
    two: &'static str,
    country: &'static str,
    three: &'static str,
    english_name: &'static str,
    language: MovieLanguage,
) -> MovieIsoLanguage {
    MovieIsoLanguage {
        two_letter_code: two,
        country_code: country,
        three_letter_code: three,
        english_name,
        language,
    }
}

/// Upstream's table, in its order (first match wins).
pub const MOVIE_ISO_LANGUAGES: &[MovieIsoLanguage] = &[
    iso("en", "", "eng", "English", MovieLanguage::ENGLISH),
    iso("fr", "fr", "fra", "French", MovieLanguage::FRENCH),
    iso("es", "", "spa", "Spanish", MovieLanguage::SPANISH),
    iso("de", "de", "deu", "German", MovieLanguage::GERMAN),
    iso("it", "", "ita", "Italian", MovieLanguage::ITALIAN),
    iso("da", "", "dan", "Danish", MovieLanguage::DANISH),
    iso("nl", "", "nld", "Dutch", MovieLanguage::DUTCH),
    iso("ja", "", "jpn", "Japanese", MovieLanguage::JAPANESE),
    iso("is", "", "isl", "Icelandic", MovieLanguage::ICELANDIC),
    iso("zh", "cn", "zho", "Chinese", MovieLanguage::CHINESE),
    iso("ru", "", "rus", "Russian", MovieLanguage::RUSSIAN),
    iso("pl", "", "pol", "Polish", MovieLanguage::POLISH),
    iso("vi", "", "vie", "Vietnamese", MovieLanguage::VIETNAMESE),
    iso("sv", "", "swe", "Swedish", MovieLanguage::SWEDISH),
    iso("no", "", "nor", "Norwegian", MovieLanguage::NORWEGIAN),
    iso(
        "nb",
        "",
        "nob",
        "Norwegian Bokmal",
        MovieLanguage::NORWEGIAN,
    ),
    iso(
        "nn",
        "",
        "nno",
        "Norwegian Nynorsk",
        MovieLanguage::NORWEGIAN,
    ),
    iso("fi", "", "fin", "Finnish", MovieLanguage::FINNISH),
    iso("tr", "", "tur", "Turkish", MovieLanguage::TURKISH),
    iso("pt", "pt", "por", "Portuguese", MovieLanguage::PORTUGUESE),
    iso("el", "", "ell", "Greek", MovieLanguage::GREEK),
    iso("ko", "", "kor", "Korean", MovieLanguage::KOREAN),
    iso("hu", "", "hun", "Hungarian", MovieLanguage::HUNGARIAN),
    iso("he", "", "heb", "Hebrew", MovieLanguage::HEBREW),
    iso("cs", "", "ces", "Czech", MovieLanguage::CZECH),
    iso("hi", "", "hin", "Hindi", MovieLanguage::HINDI),
    iso("th", "", "tha", "Thai", MovieLanguage::THAI),
    iso("bg", "", "bul", "Bulgarian", MovieLanguage::BULGARIAN),
    iso("ro", "", "ron", "Romanian", MovieLanguage::ROMANIAN),
    iso(
        "pt",
        "br",
        "",
        "Portuguese (Brazil)",
        MovieLanguage::PORTUGUESE_BRAZIL,
    ),
    iso("ar", "", "ara", "Arabic", MovieLanguage::ARABIC),
    iso("uk", "", "ukr", "Ukrainian", MovieLanguage::UKRAINIAN),
    iso("fa", "", "fas", "Persian", MovieLanguage::PERSIAN),
    iso("bn", "", "ben", "Bengali", MovieLanguage::BENGALI),
    iso("lt", "", "lit", "Lithuanian", MovieLanguage::LITHUANIAN),
    iso("sk", "", "slk", "Slovak", MovieLanguage::SLOVAK),
    iso("lv", "", "lav", "Latvian", MovieLanguage::LATVIAN),
    iso(
        "es",
        "mx",
        "spa",
        "Spanish (Latino)",
        MovieLanguage::SPANISH_LATINO,
    ),
    iso("ca", "", "cat", "Catalan", MovieLanguage::CATALAN),
    iso("hr", "", "hrv", "Croatian", MovieLanguage::CROATIAN),
    iso("sr", "", "srp", "Serbian", MovieLanguage::SERBIAN),
    iso("bs", "", "bos", "Bosnian", MovieLanguage::BOSNIAN),
    iso("et", "", "est", "Estonian", MovieLanguage::ESTONIAN),
    iso("ta", "", "tam", "Tamil", MovieLanguage::TAMIL),
    iso("id", "", "ind", "Indonesian", MovieLanguage::INDONESIAN),
    iso("te", "", "tel", "Telugu", MovieLanguage::TELUGU),
    iso("mk", "", "mkd", "Macedonian", MovieLanguage::MACEDONIAN),
    iso("sl", "", "slv", "Slovenian", MovieLanguage::SLOVENIAN),
    iso("ml", "", "mal", "Malayalam", MovieLanguage::MALAYALAM),
    iso("kn", "", "kan", "Kannada", MovieLanguage::KANNADA),
    iso("sq", "", "sqi", "Albanian", MovieLanguage::ALBANIAN),
    iso("af", "", "afr", "Afrikaans", MovieLanguage::AFRIKAANS),
    iso("mr", "", "mar", "Marathi", MovieLanguage::MARATHI),
    iso("tl", "", "tgl", "Tagalog", MovieLanguage::TAGALOG),
    iso("ur", "", "urd", "Urdu", MovieLanguage::URDU),
    iso("rm", "", "roh", "Romansh", MovieLanguage::ROMANSH),
    iso("mn", "", "mon", "Mongolian", MovieLanguage::MONGOLIAN),
    iso("ka", "", "kat", "Georgian", MovieLanguage::GEORGIAN),
    iso("ga", "", "gle", "Irish", MovieLanguage::IRISH),
];

/// Codes upstream maps straight to a language, checked first.
const ALTERNATE_CODES: &[(&str, MovieLanguage)] = &[
    ("cn", MovieLanguage::CHINESE),
    ("mo", MovieLanguage::ROMANIAN),
];

/// ISO 639-2/B codes and their /T equivalents (Radarr's `Iso639BTMap`,
/// Sonarr's and three more).
const ISO_639_B_TO_T: &[(&str, &str)] = &[
    ("alb", "sqi"),
    ("arm", "hye"),
    ("baq", "eus"),
    ("bur", "mya"),
    ("chi", "zho"),
    ("cze", "ces"),
    ("dut", "nld"),
    ("fre", "fra"),
    ("geo", "kat"),
    ("ger", "deu"),
    ("gre", "ell"),
    ("gsw", "deu"),
    ("ice", "isl"),
    ("mac", "mkd"),
    ("mao", "mri"),
    ("may", "msa"),
    ("per", "fas"),
    ("rum", "ron"),
    ("slo", "slk"),
    ("tib", "bod"),
    ("wel", "cym"),
    ("khk", "mon"),
    ("mvf", "mon"),
    ("mol", "ron"),
];

impl MovieIsoLanguage {
    /// Upstream's `IsoLanguages.Find`: its alternate codes (`cn`, `mo`),
    /// then `en` and `pt-br`, then `fra` and `ger` (639-2/B).
    #[must_use]
    pub fn find(iso_code: &str) -> Option<Self> {
        if let Some((_, language)) = ALTERNATE_CODES
            .iter()
            .find(|(alternate, _)| *alternate == iso_code)
        {
            return Self::get(*language);
        }
        let mut parts = iso_code.split('-');
        let code = parts.next().unwrap_or_default().to_lowercase();
        let country = parts.next().map(str::to_lowercase);
        match code.chars().count() {
            2 => {
                let candidates: Vec<Self> = MOVIE_ISO_LANGUAGES
                    .iter()
                    .copied()
                    .filter(|entry| entry.two_letter_code == code)
                    .collect();
                match country {
                    None => candidates.into_iter().next(),
                    Some(country) => {
                        if candidates.iter().any(|entry| entry.country_code == country) {
                            candidates
                                .into_iter()
                                .find(|entry| entry.country_code == country)
                        } else {
                            candidates
                                .into_iter()
                                .find(|entry| entry.country_code.is_empty())
                        }
                    }
                }
            }
            3 => {
                let code = ISO_639_B_TO_T
                    .iter()
                    .find(|(b, _)| *b == code)
                    .map_or(code.as_str(), |(_, t)| t);
                MOVIE_ISO_LANGUAGES
                    .iter()
                    .copied()
                    .find(|entry| entry.three_letter_code == code)
            }
            _ => None,
        }
    }

    /// The first entry for `language`.
    #[must_use]
    pub fn get(language: MovieLanguage) -> Option<Self> {
        MOVIE_ISO_LANGUAGES
            .iter()
            .copied()
            .find(|entry| entry.language == language)
    }

    /// By English name, trimmed, ignoring case.
    #[must_use]
    pub fn find_by_name(name: &str) -> Option<Self> {
        let name = name.trim();
        MOVIE_ISO_LANGUAGES
            .iter()
            .copied()
            .find(|entry| entry.english_name.eq_ignore_ascii_case(name))
    }
}
