//! Release groups: upstream's `ReleaseGroupParser` and
//! `FileExtensions.RemoveFileExtension`, ported from Sonarr (GPLv3,
//! Copyright Team Sonarr).

use crate::patterns;
use crate::quality_parser::is_media_extension;
use crate::text::parse_dotnet_int;
use crate::upstream_regex::UpstreamRegex;

/// The title without a trailing video, `.par2` or `.nzb` extension; other
/// extensions stay (upstream's `RemoveFileExtension`).
#[must_use]
pub fn remove_file_extension(title: &str) -> String {
    remove_extension_where(title, &patterns::FILE_EXTENSION, |extension| {
        let extension = extension.to_lowercase();
        is_media_extension(&extension) || extension == ".par2" || extension == ".nzb"
    })
}

/// Upstream's `RemoveFileExtension` over a library's own extension
/// pattern and list: each match of `pattern` (the extension, with its
/// dot, as written) is dropped when `remove` says so and kept otherwise.
pub(crate) fn remove_extension_where(
    title: &str,
    pattern: &UpstreamRegex,
    remove: impl Fn(&str) -> bool,
) -> String {
    pattern.replace_with(title, |found| {
        let extension = found.whole().as_str();
        if remove(extension) {
            String::new()
        } else {
            extension.to_owned()
        }
    })
}

/// The release group of a title (`-GROUP`, `[SubGroup]`, upstream's known
/// exceptions); `None` when there is none or it looks like a number, an
/// episode or a hash.
#[must_use]
pub fn parse_release_group(title: &str) -> Option<String> {
    let mut title = remove_file_extension(title.trim());
    for replace in patterns::PRE_SUBSTITUTION.iter() {
        let (matched, replaced) = replace.try_replace(&title);
        title = replaced;
        if matched {
            break;
        }
    }
    title = patterns::WEBSITE_PREFIX.replace(&title);
    title = patterns::CLEAN_TORRENT_SUFFIX.replace(&title);

    if let Some(anime) = patterns::ANIME_RELEASE_GROUP.captures(&title) {
        return Some(anime.value("subgroup").to_owned());
    }
    let title = patterns::CLEAN_RELEASE_GROUP.replace(&title);
    for exceptions in [
        &*patterns::EXCEPTION_RELEASE_GROUP,
        &*patterns::EXCEPTION_RELEASE_GROUP_REGEX_EXACT,
    ] {
        if let Some(last) = exceptions.captures_all(&title).pop() {
            return Some(last.value("releasegroup").to_owned());
        }
    }
    let last = patterns::RELEASE_GROUP.captures_all(&title).pop()?;
    let group = last.value("releasegroup");
    if parse_dotnet_int(group).is_some() || patterns::INVALID_RELEASE_GROUP.is_match(group) {
        return None;
    }
    Some(group.to_owned())
}
