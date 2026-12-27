//! Name helpers outside the naming settings (D42): upstream's static
//! `CleanFileName` with its defaults (torrent and NZB file names) and the
//! series-folder-as-root-folder check.

/// Upstream's `BadCharacters` and their `GoodCharacters`.
const REPLACEMENTS: &[(char, &str)] = &[
    ('\\', "+"),
    ('/', "+"),
    ('<', ""),
    ('>', ""),
    ('?', "!"),
    ('*', "-"),
    ('|', ""),
    ('"', ""),
];

/// `CleanFileName` with upstream's defaults.
#[must_use]
pub fn clean_file_name(name: &str) -> String {
    let smart = name.replace(": ", " - ").replace(':', "-");
    let mut result = String::with_capacity(smart.len());
    for character in smart.chars() {
        match REPLACEMENTS.iter().find(|(bad, _)| *bad == character) {
            Some((_, good)) => result.push_str(good),
            None => result.push(character),
        }
    }
    result
        .trim_start_matches([' ', '.'])
        .trim_end_matches(' ')
        .to_owned()
}

/// Edits between two strings, by characters.
#[must_use]
pub fn levenshtein(left: &str, right: &str) -> usize {
    let right: Vec<char> = right.chars().collect();
    let mut row: Vec<usize> = (0..=right.len()).collect();
    for (i, left_char) in left.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, right_char) in right.iter().enumerate() {
            let above = row[j + 1];
            let cost = usize::from(left_char != *right_char);
            row[j + 1] = (above + 1).min(row[j] + 1).min(diagonal + cost);
            diagonal = above;
        }
    }
    row[right.len()]
}

/// Upstream's `SeriesFolderAsRootFolderValidator`: the root folder's own name
/// is the series folder, or nearly (fewer edits than a fifth of its length).
#[must_use]
pub fn root_folder_is_series_folder(root_folder_name: &str, series_folder: &str) -> bool {
    if root_folder_name == series_folder {
        return true;
    }
    let length = series_folder.chars().count();
    let threshold = (length as f64 * 0.2).max(1.0);
    let distance = levenshtein(series_folder, root_folder_name) as f64;
    distance < threshold
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_folder_named_like_the_series() {
        assert_eq!(levenshtein("kitten", "sitting"), 3);
        assert!(
            root_folder_is_series_folder("Breaking Bad", "Breaking Bad"),
            "a root folder named as the series is its folder"
        );
        assert!(
            root_folder_is_series_folder("Breaking Bed", "Breaking Bad"),
            "a name one letter off is the series' folder"
        );
        assert!(
            !root_folder_is_series_folder("Breaking Bad (1)", "Breaking Bad"),
            "a name four letters off is another folder"
        );
        assert!(
            !root_folder_is_series_folder("TV", "Breaking Bad"),
            "a name nothing like the series is another folder"
        );
    }
}
