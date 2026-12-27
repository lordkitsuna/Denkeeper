//! Names of an item's extra versions in its files (D186): the main
//! file's name with ` - {version}` before the extension, as Plex and
//! Jellyfin group a movie's versions.

use crate::file_name_builder::MAX_FILE_NAME_BYTES;
use crate::title_forms;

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

/// `path` (a file's path, `/`-separated) with ` - {version}` before its
/// extension. The file name stays within [`MAX_FILE_NAME_BYTES`]: the
/// main name, which the builder already trimmed to it, loses bytes at its
/// end (at a character boundary) to make room for the ending (D192).
#[must_use]
pub fn versioned_path(path: &str, version: &str) -> String {
    let name_start = path.rfind('/').map_or(0, |slash| slash + 1);
    let (folder, name) = path.split_at(name_start);
    let (stem, extension) = match name.rfind('.') {
        Some(dot) => name.split_at(dot),
        None => (name, ""),
    };
    let ending = versioned_stem("", version).len();
    let room = MAX_FILE_NAME_BYTES.saturating_sub(ending + extension.len());
    let stem = if stem.len() > room {
        title_forms::truncate_bytes(stem, room).trim_end()
    } else {
        stem
    };
    format!("{folder}{}{extension}", versioned_stem(stem, version))
}

/// A version's file `path` with its ending ` - {old}` (any letter case)
/// changed to ` - {new}`, the version having been renamed (D192);
/// `None` when its name doesn't end with the old ending.
#[must_use]
pub fn renamed_version_path(path: &str, old: &str, new: &str) -> Option<String> {
    let name_start = path.rfind('/').map_or(0, |slash| slash + 1);
    let name = path.get(name_start..)?;
    let stem_end = name_start + name.rfind('.').unwrap_or(name.len());
    let (stem, extension) = path.split_at(stem_end);
    let ending = versioned_stem("", old);
    let cut = stem.len().checked_sub(ending.len())?;
    let main = stem.get(..cut)?;
    if !stem.get(cut..)?.eq_ignore_ascii_case(&ending) {
        return None;
    }
    Some(versioned_path(&format!("{main}{extension}"), new))
}

/// Whether `name` is one of `endings` (a main file's name can end with
/// ` - {ending}`: a naming format ending in ` - {Quality Title}` gives
/// ` - WEBDL-1080p`), ignoring case: a version named so would take the
/// main version's files for its own (D192).
#[must_use]
pub fn clashes_with(name: &str, endings: &[&str]) -> bool {
    let name = name.trim();
    endings
        .iter()
        .any(|ending| ending.trim().eq_ignore_ascii_case(name))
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
        assert!(
            valid_version_name(&"x".repeat(32)),
            "32 characters is the longest name allowed"
        );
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

    #[test]
    fn a_versions_ending_goes_before_the_extension() {
        assert_eq!(
            versioned_path("Season 1/Show - S01E01.mkv", "2160p"),
            "Season 1/Show - S01E01 - 2160p.mkv"
        );
        assert_eq!(
            versioned_path("Extras.v2/Possible Heist", "Cut"),
            "Extras.v2/Possible Heist - Cut"
        );
    }

    #[test]
    fn a_long_name_makes_room_for_the_ending() {
        // The builder's longest main name: 255 bytes with its extension.
        let stem = format!("Season 1/{}é", "a".repeat(255 - ".mkv".len() - 2));
        let main = format!("{stem}.mkv");
        assert_eq!(main.len() - "Season 1/".len(), 255);
        let versioned = versioned_path(&main, "Remux (Director_Cut)");
        let name = versioned.rsplit('/').next().unwrap();
        assert!(name.len() <= MAX_FILE_NAME_BYTES, "{} bytes", name.len());
        assert!(
            name.ends_with("a - Remux (Director_Cut).mkv"),
            "the ending kept, the main name cut: {name}"
        );
        // A cut inside a character stops before it.
        let wide = format!("{}.mkv", "é".repeat(125));
        let versioned = versioned_path(&wide, "HDR");
        assert_eq!(versioned, format!("{} - HDR.mkv", "é".repeat(122)));
        assert_eq!(versioned_path("short.mkv", "4K"), "short - 4K.mkv");
    }

    #[test]
    fn a_renamed_versions_files_take_its_new_ending() {
        assert_eq!(
            renamed_version_path("Season 1/Show - S01E01 - 2160P.mkv", "2160p", "UHD"),
            Some("Season 1/Show - S01E01 - UHD.mkv".to_owned())
        );
        assert_eq!(
            renamed_version_path("Show - S01E01 - x265.10bit.mkv", "x265.10bit", "HEVC"),
            Some("Show - S01E01 - HEVC.mkv".to_owned())
        );
        assert_eq!(
            renamed_version_path("Season 1/odd name.mkv", "2160p", "UHD"),
            None,
            "not named for the version"
        );
    }

    #[test]
    fn a_name_a_main_file_can_end_with_clashes() {
        let titles = ["WEBDL-1080p", "Bluray-2160p", "Unknown"];
        assert!(
            clashes_with("webdl-1080p", &titles),
            "a name equal to a quality title clashes, case ignored"
        );
        assert!(
            clashes_with("Unknown", &titles),
            "Unknown is a quality title too"
        );
        assert!(
            !clashes_with("2160p", &titles),
            "part of a quality title does not clash"
        );
        assert!(
            !clashes_with("4K HDR", &[]),
            "with no quality titles nothing clashes"
        );
    }
}
