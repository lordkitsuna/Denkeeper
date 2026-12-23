//! Names of an item's extra versions in its files (D186): the main
//! file's name with ` - {version}` before the extension, as Plex and
//! Jellyfin group a movie's versions.

/// Whether `name` may name a version: 1 to 32 letters, digits, spaces
/// and `+ - . _ ( )`, not starting or ending with a space (the
/// `movie_versions` table's rule).
#[must_use]
pub fn valid_version_name(name: &str) -> bool {
    let allowed = |c: char| c.is_ascii_alphanumeric() || " +-._()".contains(c);
    (1..=32).contains(&name.len())
        && name.chars().all(allowed)
        && !name.starts_with(' ')
        && !name.ends_with(' ')
}

/// The file name (without its extension) of a version's file whose main
/// file would be named `stem`.
#[must_use]
pub fn versioned_stem(stem: &str, version: &str) -> String {
    format!("{stem} - {version}")
}

/// Which of `versions` a file named `stem` (without its extension)
/// belongs to by its ending, ignoring case; the longest name wins when
/// several end it.
#[must_use]
pub fn version_in_stem<'a>(stem: &str, versions: &[&'a str]) -> Option<&'a str> {
    let stem = stem.to_lowercase();
    versions
        .iter()
        .filter(|version| stem.ends_with(&format!(" - {}", version.to_lowercase())))
        .max_by_key(|version| version.len())
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_tables_rule() {
        for good in [
            "2160p",
            "4K HDR",
            "Remux (Director_Cut)",
            "x265.10bit+Atmos",
        ] {
            assert!(valid_version_name(good), "{good}");
        }
        for bad in [
            "",
            " 4K",
            "4K ",
            "a/b",
            "Director's",
            &"x".repeat(33),
            "Ünï",
        ] {
            assert!(!valid_version_name(bad), "{bad:?}");
        }
        assert!(valid_version_name(&"x".repeat(32)));
    }

    #[test]
    fn a_files_version_is_read_from_its_ending() {
        let versions = ["2160p", "HDR 2160p", "Remux"];
        assert_eq!(
            versioned_stem("Possible Heist (2021)", "2160p"),
            "Possible Heist (2021) - 2160p"
        );
        assert_eq!(
            version_in_stem("Possible Heist (2021) - hdr 2160p", &versions),
            Some("HDR 2160p")
        );
        assert_eq!(
            version_in_stem("Possible Heist (2021) - 2160p", &versions),
            Some("2160p")
        );
        assert_eq!(
            version_in_stem("Possible Heist (2021) 2160p", &versions),
            None
        );
        assert_eq!(version_in_stem("Possible Heist (2021)", &[]), None);
    }
}
