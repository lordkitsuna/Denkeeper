//! Series folder names, as upstream's `FileNameBuilder.GetSeriesFolder` makes
//! them with its default settings: format `{Series Title}`, illegal characters
//! replaced, smart colon replacement.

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

/// The folder a series gets inside a root folder.
#[must_use]
pub fn series_folder_name(title: &str) -> String {
    clean_folder_name(&clean_file_name(title))
}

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

/// `CleanFolderName`: runs of the same separator (`-`, ` `, `.`, `_`) become one,
/// then leading and trailing spaces and dots go.
fn clean_folder_name(name: &str) -> String {
    let mut result = String::with_capacity(name.len());
    let mut previous = None;
    for character in name.chars() {
        let separator = matches!(character, '-' | ' ' | '.' | '_');
        if separator && previous == Some(character) {
            continue;
        }
        result.push(character);
        previous = Some(character);
    }
    result.trim_matches([' ', '.']).to_owned()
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
    #[allow(clippy::cast_precision_loss, reason = "folder names are short")]
    let threshold = (length as f64 * 0.2).max(1.0);
    #[allow(clippy::cast_precision_loss, reason = "folder names are short")]
    let distance = levenshtein(series_folder, root_folder_name) as f64;
    distance < threshold
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_follow_upstream_defaults() {
        assert_eq!(
            series_folder_name("Star Trek: Picard"),
            "Star Trek - Picard"
        );
        assert_eq!(series_folder_name("CSI: NY"), "CSI - NY");
        assert_eq!(
            series_folder_name("Who? What/Why *Now*"),
            "Who! What+Why -Now-"
        );
        assert_eq!(
            series_folder_name("  ...Dots  and  spaces.  "),
            "Dots and spaces"
        );
        assert_eq!(series_folder_name("A -- B"), "A - B");
    }

    #[test]
    fn root_folder_named_like_the_series() {
        assert_eq!(levenshtein("kitten", "sitting"), 3);
        assert!(root_folder_is_series_folder("Breaking Bad", "Breaking Bad"));
        assert!(root_folder_is_series_folder("Breaking Bed", "Breaking Bad"));
        assert!(!root_folder_is_series_folder(
            "Breaking Bad (1)",
            "Breaking Bad"
        ));
        assert!(!root_folder_is_series_folder("TV", "Breaking Bad"));
    }
}
