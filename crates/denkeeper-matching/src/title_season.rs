//! The season a fansub title names after the series' name (D226, D228).

/// The season a series title ends by naming, as fansub groups name a
/// later season numbered from 1: `Show S2`, `Show Season 2`, `Show 2nd
/// Season`. `None` when it names none.
pub fn title_season(series_title: &str) -> Option<i32> {
    let words: Vec<String> = series_title
        .split(|c: char| c.is_whitespace() || matches!(c, '.' | '_' | '-'))
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    let last = words.last()?;
    if let Some(number) = last
        .strip_prefix("season")
        .or_else(|| last.strip_prefix('s'))
        .and_then(season_number)
    {
        return Some(number);
    }
    let before = words
        .len()
        .checked_sub(2)
        .and_then(|index| words.get(index))?;
    if last == "season" {
        return ["st", "nd", "rd", "th"]
            .iter()
            .find_map(|suffix| before.strip_suffix(*suffix))
            .and_then(season_number);
    }
    if before == "season" {
        return season_number(last);
    }
    None
}

/// `text` as a season number: digits alone, one to four of them.
fn season_number(text: &str) -> Option<i32> {
    if text.is_empty() || text.len() > 4 || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse::<i32>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_season_a_series_title_names() {
        assert_eq!(title_season("Show S2"), Some(2));
        assert_eq!(title_season("Show s02"), Some(2));
        assert_eq!(title_season("Show Season 3"), Some(3));
        assert_eq!(title_season("Show.Season.3"), Some(3));
        assert_eq!(title_season("Show Season3"), Some(3));
        assert_eq!(title_season("Show 2nd Season"), Some(2));
        assert_eq!(title_season("Show 3rd season"), Some(3));
        assert_eq!(title_season("Show"), None);
        assert_eq!(title_season("Shows"), None);
        assert_eq!(title_season("Show 2"), None);
        assert_eq!(title_season("Show Season"), None);
        assert_eq!(title_season("Show Seasons"), None);
        assert_eq!(title_season(""), None);
    }
}
