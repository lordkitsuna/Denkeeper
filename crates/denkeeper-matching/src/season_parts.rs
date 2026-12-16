//! Partial season packs (`S01 Part 2`): which block of a season a part is
//! (D14, D21). Upstream parses the part and then refuses the pack.

use chrono::TimeDelta;

use crate::library::{Entry, OrderingData, SeriesLibrary};

/// A break between cours: air dates this far apart split a season.
const BLOCK_GAP: TimeDelta = TimeDelta::days(28);

/// Entries of part `part` of season `season` in `ordering`: the season of the
/// ordering titled as that part, else the season's `part`-th block between
/// air-date gaps. `None` without such a part.
pub(crate) fn part_entries(
    library: &SeriesLibrary,
    ordering: &OrderingData,
    season: i32,
    part: i32,
) -> Option<Vec<Entry>> {
    if part < 1 {
        return None;
    }
    if let Some(titled) = titled_part(ordering, season, part) {
        let entries = season_entries(ordering, titled);
        return (!entries.is_empty()).then_some(entries);
    }
    let entries = season_entries(ordering, season);
    let mut blocks: Vec<Vec<Entry>> = Vec::new();
    let mut previous = None;
    for entry in entries {
        let air_date = library
            .episode(entry.episode_id)
            .and_then(|episode| episode.air_date);
        let gap = match (previous, air_date) {
            (Some(previous), Some(current)) => current - previous >= BLOCK_GAP,
            _ => false,
        };
        if gap || blocks.is_empty() {
            blocks.push(Vec::new());
        }
        if let Some(block) = blocks.last_mut() {
            block.push(entry);
        }
        if air_date.is_some() {
            previous = air_date;
        }
    }
    usize::try_from(part - 1)
        .ok()
        .and_then(|index| blocks.into_iter().nth(index))
}

/// An ordering season whose title names part `part` (`Part 2`, `Cour 2`,
/// `2nd Cour`, `Vol. 2`) and, when it names a season too, `season`.
fn titled_part(ordering: &OrderingData, season: i32, part: i32) -> Option<i32> {
    let names_part = |title: &str| {
        let lower = title.to_lowercase();
        let words: Vec<&str> = lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        let ordinal = format!("{part}{}", ordinal_suffix(part));
        words.windows(2).any(|pair| match pair {
            [word, number] if matches!(*word, "part" | "cour" | "vol" | "volume") => {
                number.parse::<i32>().ok() == Some(part)
            }
            [number, "cour" | "part"] => *number == ordinal,
            _ => false,
        })
    };
    let names_other_season = |title: &str| {
        let lower = title.to_lowercase();
        let words: Vec<&str> = lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        words
            .windows(2)
            .any(|pair| pair[0] == "season" && pair[1].parse::<i32>().is_ok_and(|n| n != season))
    };
    ordering
        .seasons
        .iter()
        .find(|(_, title)| {
            title
                .as_deref()
                .is_some_and(|t| names_part(t) && !names_other_season(t))
        })
        .map(|(number, _)| *number)
}

fn ordinal_suffix(number: i32) -> &'static str {
    match (number % 10, number % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    }
}

/// A season's entries in episode order.
pub(crate) fn season_entries(ordering: &OrderingData, season: i32) -> Vec<Entry> {
    let mut entries: Vec<Entry> = ordering
        .entries
        .iter()
        .copied()
        .filter(|entry| entry.season == season)
        .collect();
    entries.sort_by_key(|entry| (entry.episode, entry.part));
    entries
}
