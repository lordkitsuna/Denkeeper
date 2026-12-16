//! Upstream's static title and name helpers in `FileNameBuilder`: the
//! title forms tokens use, and the cleaning applied to every name.

use std::sync::LazyLock;

use denkeeper_parser::upstream_regex::{Options, UpstreamRegex};

use crate::naming_config::{ColonReplacement, NamingConfig};

static SCENIFY_REMOVE_CHARS: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r#"(?<=\s)(,|<|>|\/|\\|;|:|'|"|\||`|’|~|!|\?|@|$|%|^|\*|-|_|=){1}(?=\s)|('|`|’|:|\?|,)(?=(?:(?:s|m|t|ve|ll|d|re)\s)|\s|$)|(\(|\)|\[|\]|\{|\})"#,
        Options::IGNORE_CASE,
    )
});
static SCENIFY_REPLACE_CHARS: LazyLock<UpstreamRegex> =
    LazyLock::new(|| UpstreamRegex::fixed(r"[\/]", Options::IGNORE_CASE));
static TITLE_PREFIX: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"^(The|An|A) (.*?)((?: *\([^)]+\))*)$",
        Options::IGNORE_CASE,
    )
});
static YEAR: LazyLock<UpstreamRegex> =
    LazyLock::new(|| UpstreamRegex::fixed(r"\(\d{4}\)$", Options::IGNORE_CASE));
static RESERVED_DEVICE_NAMES: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"^(?:aux|com[1-9]|con|lpt[1-9]|nul|prn)\.",
        Options::IGNORE_CASE,
    )
});
/// A run of the same separator.
pub(crate) static FILE_NAME_CLEANUP: LazyLock<UpstreamRegex> =
    LazyLock::new(|| UpstreamRegex::fixed(r"([- ._])(\1)+", Options::NONE));

/// Upstream's `BadCharacters` and what replaces each.
const BAD_CHARACTERS: [(&str, &str); 8] = [
    ("\\", "+"),
    ("/", "+"),
    ("<", ""),
    (">", ""),
    ("?", "!"),
    ("*", "-"),
    ("|", ""),
    ("\"", ""),
];

/// The characters a name may not hold, colon included (upstream's
/// `IllegalColonCharactersValidator`).
pub(crate) const ILLEGAL_COLON_CHARACTERS: [&str; 9] =
    ["\\", "/", "<", ">", "?", "*", "|", "\"", ":"];

/// `CleanTitle`: `&` as "and", punctuation dropped, no diacritics.
pub(crate) fn clean_title(title: &str) -> String {
    let title = title.replace('&', "and");
    let title = SCENIFY_REPLACE_CHARS.replace_all(&title, " ");
    let title = SCENIFY_REMOVE_CHARS.replace_all(&title, "");
    denkeeper_parser::remove_diacritics(&title)
}

/// `TitleThe`: "The Series" as "Series, The".
pub(crate) fn title_the(title: &str) -> String {
    TITLE_PREFIX.replace_all(title, "$2, $1$3")
}

pub(crate) fn clean_title_the(title: &str) -> String {
    match TITLE_PREFIX.captures(title) {
        Some(found) => {
            let article = found.number(1).map_or("", |capture| capture.as_str());
            let rest = found.number(2).map_or("", |capture| capture.as_str());
            let year = found.number(3).map_or("", |capture| capture.as_str());
            format!(
                "{}, {article}{}",
                clean_title(rest).trim(),
                clean_title(year)
            )
        }
        None => clean_title(title),
    }
}

/// `TitleYear`: the year added unless the title ends with one.
pub(crate) fn title_year(title: &str, year: i32) -> String {
    if year == 0 || YEAR.is_match(title) {
        return title.to_owned();
    }
    format!("{title} ({year})")
}

pub(crate) fn clean_title_the_year(title: &str, year: i32) -> String {
    if year == 0 {
        return clean_title_the(title);
    }
    if let Some(found) = YEAR.captures(title) {
        let whole = found.whole();
        let before = &title[..whole.start];
        let digits = whole.as_str().trim_matches(['(', ')']);
        return format!("{} {digits}", clean_title_the(before.trim()));
    }
    format!("{} {year}", clean_title_the(title))
}

pub(crate) fn title_without_year(title: &str) -> String {
    YEAR.replace_all(title, "")
}

/// `TitleFirstCharacter`: the first letter or digit of the first two
/// characters, upper case without diacritics; `_` otherwise.
pub(crate) fn title_first_character(title: &str) -> String {
    for character in title.chars().take(2) {
        if character.is_alphanumeric() {
            let upper: String = character.to_uppercase().collect();
            return denkeeper_parser::remove_diacritics(&upper)
                .chars()
                .next()
                .map_or_else(|| "_".to_owned(), String::from);
        }
    }
    "_".to_owned()
}

/// `CleanFileName`: colons as configured, upstream's bad characters
/// replaced (or dropped), leading spaces and dots and trailing spaces gone.
pub(crate) fn clean_file_name(name: &str, config: &NamingConfig) -> String {
    let mut result = if config.replace_illegal_characters {
        match config.colon_replacement {
            ColonReplacement::Smart => name.replace(": ", " - ").replace(':', "-"),
            ColonReplacement::Delete => name.replace(':', ""),
            ColonReplacement::Dash => name.replace(':', "-"),
            ColonReplacement::SpaceDash => name.replace(':', " -"),
            ColonReplacement::SpaceDashSpace => name.replace(':', " - "),
            ColonReplacement::Custom => name.replace(':', &config.custom_colon_replacement),
        }
    } else {
        name.replace(':', "")
    };
    for (bad, good) in BAD_CHARACTERS {
        result = result.replace(
            bad,
            if config.replace_illegal_characters {
                good
            } else {
                ""
            },
        );
    }
    result
        .trim_start_matches([' ', '.'])
        .trim_end_matches(' ')
        .to_owned()
}

/// `CleanFolderName`: separator runs collapsed, spaces and dots trimmed.
pub(crate) fn clean_folder_name(name: &str) -> String {
    collapse_separators(name)
        .trim_matches([' ', '.'])
        .to_owned()
}

pub(crate) fn collapse_separators(name: &str) -> String {
    FILE_NAME_CLEANUP.replace_all(name, "$1")
}

/// `ReplaceReservedDeviceNames`: `con.` and friends as `con_`.
pub(crate) fn replace_reserved_device_names(name: &str) -> String {
    RESERVED_DEVICE_NAMES.replace_with(name, |found| found.whole().as_str().replace('.', "_"))
}

/// .NET's `Truncate` extension: at most `max_bytes` of UTF-8, whole
/// characters only.
pub(crate) fn truncate_bytes(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_forms_follow_upstream() {
        assert_eq!(clean_title("The Series Title's!"), "The Series Title's!");
        assert_eq!(title_the("The Series Title's!"), "Series Title's!, The");
        assert_eq!(
            clean_title_the("The Series Title's!"),
            "Series Title's!, The"
        );
        assert_eq!(title_year("Show", 2010), "Show (2010)");
        assert_eq!(title_year("Show (2009)", 2010), "Show (2009)");
        assert_eq!(
            clean_title_the_year("The Show (2009)", 2010),
            "Show, The 2009"
        );
        assert_eq!(title_without_year("Show (2009)"), "Show ");
        assert_eq!(title_first_character("Éclair"), "E");
        assert_eq!(title_first_character("'71"), "7");
        assert_eq!(clean_title("Law & Order: SVU"), "Law and Order SVU");
    }

    #[test]
    fn names_are_cleaned_as_configured() {
        let mut config = NamingConfig::default();
        assert_eq!(clean_file_name("Show: Part 2?", &config), "Show - Part 2!");
        config.colon_replacement = ColonReplacement::Delete;
        assert_eq!(clean_file_name("Show: Part 2", &config), "Show Part 2");
        config.replace_illegal_characters = false;
        assert_eq!(clean_file_name(" .A/B*C?", &config), "ABC");
        assert_eq!(clean_folder_name("Show..Name. "), "Show.Name");
        assert_eq!(replace_reserved_device_names("con.mkv"), "con_mkv");
        assert_eq!(truncate_bytes("héllo", 2), "h");
    }
}
