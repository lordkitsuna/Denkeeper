//! Path comparisons on a client's paths, which may be another machine's
//! (upstream's `OsPath`): `/` and `\` both separate, case is kept.

/// The non-empty components of a path.
pub(crate) fn components(path: &str) -> Vec<&str> {
    path.split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect()
}

/// Whether `child` is `parent` or inside it.
pub(crate) fn contains(parent: &str, child: &str) -> bool {
    let parent = components(parent);
    let child = components(child);
    child.len() >= parent.len() && parent.iter().zip(&child).all(|(a, b)| a == b)
}

/// `parent` joined with `name`, using the separator `parent` uses.
pub(crate) fn join(parent: &str, name: &str) -> String {
    let separator = if parent.contains('\\') && !parent.contains('/') {
        '\\'
    } else {
        '/'
    };
    let trimmed = parent.trim_end_matches(['/', '\\']);
    format!("{trimmed}{separator}{name}")
}

/// Whether the path is absolute on its own system: `/…`, `\\server`, or
/// a drive (`C:\`, `C:/`).
pub(crate) fn is_rooted(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with('/')
        || path.starts_with("\\\\")
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contains_compares_whole_components() {
        assert!(
            contains("C:/Downloads/sonarr", "C:/Downloads/sonarr/subdir"),
            "inside"
        );
        assert!(contains("/data/tv/", "/data/tv"), "itself");
        assert!(
            !contains("/data/tv", "/data/tv-other"),
            "a sibling with a longer name"
        );
        assert!(!contains("/data/tv", "/data"), "the parent");
    }

    #[test]
    fn join_keeps_the_parent_separator() {
        assert_eq!(join("/data/tv/", "Show"), "/data/tv/Show", "unix");
        assert_eq!(join(r"C:\tv", "Show"), r"C:\tv\Show", "windows");
    }
}
