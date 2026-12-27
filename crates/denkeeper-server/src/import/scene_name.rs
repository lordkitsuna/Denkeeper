//! A file's scene name: upstream's `SceneNameCalculator` and
//! `SceneChecker` (D43). Naming falls back to it when renaming is off, and
//! `{Original Title}` names it.

use std::path::Path;

use denkeeper_parser::parsed_episode_info::ParsedEpisodeInfo;
use denkeeper_parser::quality::Quality;
use denkeeper_parser::release_group_parser::remove_file_extension;
use denkeeper_parser::title_parser::parse_title;

/// Upstream's `IsSceneTitle`, which prefers missing a scene title to taking
/// one that isn't: dots, no spaces, and it parses with a series title, a
/// release group and a known quality.
#[must_use]
pub fn is_scene_title(title: &str) -> bool {
    if !title.contains('.') || title.contains(' ') {
        return false;
    }
    parse_title(title).is_some_and(|parsed| {
        parsed.release_group.is_some()
            && parsed.quality.quality != Quality::UNKNOWN
            && !parsed.series_title.trim().is_empty()
    })
}

/// Upstream's `GetSceneName`: the download's title when the file is its only
/// video and it isn't a season pack; else the file's own name, or its
/// folder's, when that is a scene title.
#[must_use]
pub fn scene_name(
    path: &Path,
    download: Option<&ParsedEpisodeInfo>,
    single_file: bool,
) -> Option<String> {
    if single_file && let Some(download) = download.filter(|parsed| !parsed.full_season) {
        return Some(remove_file_extension(&download.release_title));
    }
    let file_name = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())?;
    if is_scene_title(&file_name) {
        return Some(file_name);
    }
    let folder = path.parent()?.file_name()?.to_string_lossy().into_owned();
    let folder_info = parse_title(&folder)?;
    (single_file && !folder_info.full_season && is_scene_title(&folder)).then_some(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_names_follow_upstream() {
        assert!(
            is_scene_title("Show.S01E01.1080p.WEB-DL-GRP"),
            "a dotted name with a group is a scene name"
        );
        assert!(!is_scene_title("Show S01E01 1080p WEB-DL-GRP"), "spaces");
        assert!(!is_scene_title("Show.S01E01.1080p.WEB-DL"), "no group");
        let download = parse_title("Show.S01E01.1080p.WEB-DL-GRP.mkv");
        assert_eq!(
            scene_name(Path::new("/dl/x.mkv"), download.as_ref(), true).as_deref(),
            Some("Show.S01E01.1080p.WEB-DL-GRP"),
            "the download's title, its extension gone"
        );
        let pack = parse_title("Show.S01.1080p.WEB-DL-GRP");
        assert_eq!(
            scene_name(
                Path::new("/dl/Show.S01.1080p.WEB-DL-GRP/Show.S01E02.1080p.WEB-DL-GRP.mkv"),
                pack.as_ref(),
                false
            )
            .as_deref(),
            Some("Show.S01E02.1080p.WEB-DL-GRP"),
            "a pack's file names itself"
        );
        assert_eq!(
            scene_name(Path::new("/dl/Show/episode 2.mkv"), pack.as_ref(), false),
            None
        );
        assert_eq!(
            scene_name(
                Path::new("/dl/Show.S01E03.720p.HDTV-GRP/abc.mkv"),
                None,
                true
            )
            .as_deref(),
            Some("Show.S01E03.720p.HDTV-GRP"),
            "the folder's"
        );
    }
}
