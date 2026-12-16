//! Languages as upstream defines them (`NzbDrone.Core/Languages/Language.cs`)
//! and its ISO 639 table (`Parser/IsoLanguages.cs`). Ids and names are part of
//! the API and stored data, so they are copied exactly (generated from
//! upstream's source). Ported from Sonarr (GPLv3, Copyright Team Sonarr).

use serde::Serialize;

/// One of upstream's languages. Equal when the ids are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct Language {
    pub id: i32,
    pub name: &'static str,
}

impl Language {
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
    pub const ARABIC: Self = Self {
        id: 26,
        name: "Arabic",
    };
    pub const HINDI: Self = Self {
        id: 27,
        name: "Hindi",
    };
    pub const BULGARIAN: Self = Self {
        id: 28,
        name: "Bulgarian",
    };
    pub const MALAYALAM: Self = Self {
        id: 29,
        name: "Malayalam",
    };
    pub const UKRAINIAN: Self = Self {
        id: 30,
        name: "Ukrainian",
    };
    pub const SLOVAK: Self = Self {
        id: 31,
        name: "Slovak",
    };
    pub const THAI: Self = Self {
        id: 32,
        name: "Thai",
    };
    pub const PORTUGUESE_BRAZIL: Self = Self {
        id: 33,
        name: "Portuguese (Brazil)",
    };
    pub const SPANISH_LATINO: Self = Self {
        id: 34,
        name: "Spanish (Latino)",
    };
    pub const ROMANIAN: Self = Self {
        id: 35,
        name: "Romanian",
    };
    pub const LATVIAN: Self = Self {
        id: 36,
        name: "Latvian",
    };
    pub const PERSIAN: Self = Self {
        id: 37,
        name: "Persian",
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
    pub const MACEDONIAN: Self = Self {
        id: 45,
        name: "Macedonian",
    };
    pub const SLOVENIAN: Self = Self {
        id: 46,
        name: "Slovenian",
    };
    pub const AZERBAIJANI: Self = Self {
        id: 47,
        name: "Azerbaijani",
    };
    pub const UZBEK: Self = Self {
        id: 48,
        name: "Uzbek",
    };
    pub const MALAY: Self = Self {
        id: 49,
        name: "Malay",
    };
    pub const URDU: Self = Self {
        id: 50,
        name: "Urdu",
    };
    pub const ROMANSH: Self = Self {
        id: 51,
        name: "Romansh",
    };
    pub const GEORGIAN: Self = Self {
        id: 52,
        name: "Georgian",
    };
    pub const IRISH: Self = Self {
        id: 53,
        name: "Irish",
    };
    pub const ORIGINAL: Self = Self {
        id: -2,
        name: "Original",
    };

    /// Upstream's `Language.All`, in its order.
    pub const ALL: [Self; 55] = [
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
        Self::ARABIC,
        Self::HINDI,
        Self::BULGARIAN,
        Self::MALAYALAM,
        Self::UKRAINIAN,
        Self::SLOVAK,
        Self::THAI,
        Self::PORTUGUESE_BRAZIL,
        Self::SPANISH_LATINO,
        Self::ROMANIAN,
        Self::LATVIAN,
        Self::PERSIAN,
        Self::CATALAN,
        Self::CROATIAN,
        Self::SERBIAN,
        Self::BOSNIAN,
        Self::ESTONIAN,
        Self::TAMIL,
        Self::INDONESIAN,
        Self::MACEDONIAN,
        Self::SLOVENIAN,
        Self::AZERBAIJANI,
        Self::UZBEK,
        Self::MALAY,
        Self::URDU,
        Self::ROMANSH,
        Self::GEORGIAN,
        Self::IRISH,
        Self::ORIGINAL,
    ];

    #[must_use]
    pub fn by_id(id: i32) -> Option<Self> {
        Self::ALL.into_iter().find(|language| language.id == id)
    }

    /// By name, ignoring case (upstream's `FindByName`).
    #[must_use]
    pub fn by_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|language| language.name.eq_ignore_ascii_case(name))
    }
}

impl std::fmt::Display for Language {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.name)
    }
}

/// An ISO 639 entry: two-letter code, country (empty for none), three-letter
/// (639-2/T) code and the language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IsoLanguage {
    pub two_letter_code: &'static str,
    pub country_code: &'static str,
    pub three_letter_code: &'static str,
    pub language: Language,
}

const fn iso(
    two: &'static str,
    country: &'static str,
    three: &'static str,
    language: Language,
) -> IsoLanguage {
    IsoLanguage {
        two_letter_code: two,
        country_code: country,
        three_letter_code: three,
        language,
    }
}

/// Upstream's table, in its order (first match wins, so `nl` is Dutch).
pub const ISO_LANGUAGES: &[IsoLanguage] = &[
    iso("en", "", "eng", Language::ENGLISH),
    iso("fr", "fr", "fra", Language::FRENCH),
    iso("es", "", "spa", Language::SPANISH),
    iso("de", "de", "deu", Language::GERMAN),
    iso("it", "", "ita", Language::ITALIAN),
    iso("da", "", "dan", Language::DANISH),
    iso("nl", "", "nld", Language::DUTCH),
    iso("ja", "", "jpn", Language::JAPANESE),
    iso("is", "", "isl", Language::ICELANDIC),
    iso("zh", "cn", "zho", Language::CHINESE),
    iso("ru", "", "rus", Language::RUSSIAN),
    iso("pl", "", "pol", Language::POLISH),
    iso("vi", "", "vie", Language::VIETNAMESE),
    iso("sv", "", "swe", Language::SWEDISH),
    iso("no", "", "nor", Language::NORWEGIAN),
    iso("nb", "", "nob", Language::NORWEGIAN),
    iso("fi", "", "fin", Language::FINNISH),
    iso("tr", "", "tur", Language::TURKISH),
    iso("pt", "pt", "por", Language::PORTUGUESE),
    iso("nl", "", "nld", Language::FLEMISH),
    iso("el", "", "ell", Language::GREEK),
    iso("ko", "", "kor", Language::KOREAN),
    iso("hu", "", "hun", Language::HUNGARIAN),
    iso("he", "", "heb", Language::HEBREW),
    iso("lt", "", "lit", Language::LITHUANIAN),
    iso("cs", "", "ces", Language::CZECH),
    iso("ar", "", "ara", Language::ARABIC),
    iso("hi", "", "hin", Language::HINDI),
    iso("bg", "", "bul", Language::BULGARIAN),
    iso("ml", "", "mal", Language::MALAYALAM),
    iso("uk", "", "ukr", Language::UKRAINIAN),
    iso("sk", "", "slk", Language::SLOVAK),
    iso("th", "th", "tha", Language::THAI),
    iso("pt", "br", "por", Language::PORTUGUESE_BRAZIL),
    iso("es", "mx", "spa", Language::SPANISH_LATINO),
    iso("ro", "", "ron", Language::ROMANIAN),
    iso("lv", "", "lav", Language::LATVIAN),
    iso("fa", "", "fas", Language::PERSIAN),
    iso("ca", "", "cat", Language::CATALAN),
    iso("hr", "", "hrv", Language::CROATIAN),
    iso("sr", "", "srp", Language::SERBIAN),
    iso("bs", "", "bos", Language::BOSNIAN),
    iso("et", "", "est", Language::ESTONIAN),
    iso("ta", "", "tam", Language::TAMIL),
    iso("id", "", "ind", Language::INDONESIAN),
    iso("mk", "", "mkd", Language::MACEDONIAN),
    iso("sl", "", "slv", Language::SLOVENIAN),
    iso("az", "", "aze", Language::AZERBAIJANI),
    iso("uz", "", "uzb", Language::UZBEK),
    iso("ms", "", "msa", Language::MALAY),
    iso("ur", "", "urd", Language::URDU),
    iso("rm", "", "roh", Language::ROMANSH),
    iso("ka", "", "kat", Language::GEORGIAN),
    iso("ga", "", "gle", Language::IRISH),
];

/// Codes upstream maps straight to a language.
const ALTERNATE_CODES: &[(&str, Language)] = &[
    ("cze", Language::CZECH),
    ("dut", Language::DUTCH),
    ("mac", Language::MACEDONIAN),
    ("rum", Language::ROMANIAN),
    ("yue", Language::CHINESE),
    ("zhtw", Language::CHINESE),
];

/// ISO 639-2/B codes and their /T equivalents (upstream's `Iso639BTMap`).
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
];

impl IsoLanguage {
    /// Upstream's `IsoLanguages.Find`: `en`, `pt-br`, `fra`, `ger` (639-2/B)
    /// and upstream's alternate codes.
    #[must_use]
    pub fn find(iso_code: &str) -> Option<Self> {
        let mut parts = iso_code.split('-');
        let code = parts.next().unwrap_or_default().to_lowercase();
        let country = parts.next().map(str::to_lowercase);
        if code.chars().count() == 2 {
            let candidates = ISO_LANGUAGES
                .iter()
                .filter(|entry| entry.two_letter_code == code);
            return match country {
                None => candidates.copied().next(),
                Some(country) => {
                    let candidates: Vec<Self> = candidates.copied().collect();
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
            };
        }
        if let Some((_, language)) = ALTERNATE_CODES
            .iter()
            .find(|(alternate, _)| *alternate == iso_code)
        {
            return Self::get(*language);
        }
        if code.chars().count() == 3 {
            let code = ISO_639_B_TO_T
                .iter()
                .find(|(b, _)| *b == code)
                .map_or(code.as_str(), |(_, t)| t);
            return ISO_LANGUAGES
                .iter()
                .copied()
                .find(|entry| entry.three_letter_code == code);
        }
        None
    }

    /// The first entry for `language`.
    #[must_use]
    pub fn get(language: Language) -> Option<Self> {
        ISO_LANGUAGES
            .iter()
            .copied()
            .find(|entry| entry.language == language)
    }

    /// By language name, ignoring case.
    #[must_use]
    pub fn find_by_name(name: &str) -> Option<Self> {
        ISO_LANGUAGES
            .iter()
            .copied()
            .find(|entry| entry.language.name.eq_ignore_ascii_case(name))
    }
}
