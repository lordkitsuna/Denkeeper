//! Files on disk matched by their episode title as well as their numbers
//! (D254): a file whose name reads as a whole season is the one episode
//! of that season its title names, and a file whose title names another
//! episode of its season than its number is left to be checked. Releases
//! (grabbing) are matched by [`match_episodes`] alone.

use denkeeper_parser::parsed_episode_info::ParsedEpisodeInfo;
use denkeeper_parser::title_parser::normalize_episode_title;

use crate::episode_match::{Decision, EpisodeMatch, MatchedEpisode, Reading, match_episodes};
use crate::library::SeriesLibrary;

/// Shorter titles ("Up", "It") name nothing reliably.
const SHORTEST_TITLE: usize = 4;

/// Matches a file of `library`'s series: [`match_episodes`] on `parsed`,
/// then the episode titles of its season against `file_name`, the file's
/// own name (not its folder's), whose numbers' reading stands unless
/// another episode's title starts the text after them.
#[must_use]
pub fn match_file(
    library: &SeriesLibrary,
    parsed: &ParsedEpisodeInfo,
    file_name: &str,
) -> EpisodeMatch {
    let matched = match_episodes(library, parsed);
    let [season] = parsed.season_numbers.as_slice() else {
        return matched;
    };
    let name = format!(" {} ", title_key(stem(file_name)));
    if parsed.full_season {
        if parsed.is_partial_season || parsed.is_season_extra {
            return matched;
        }
        // An episode titled as the series names nothing: download names
        // carry the series' name.
        let series = format!(" {} ", title_key(&parsed.series_title));
        let named: Vec<(i32, String)> = named_in_season(library, *season, &name)
            .into_iter()
            .filter(|(_, title)| !series.contains(&format!(" {title} ")))
            .collect();
        return match most_specific(&named).as_slice() {
            [(only, _)] => EpisodeMatch {
                episodes: vec![MatchedEpisode {
                    episode_id: *only,
                    part: 0,
                }],
                ordering_id: None,
                decided_by: Decision::EpisodeTitle,
                alternatives: Vec::new(),
            },
            _ => matched,
        };
    }
    if matched.episodes.is_empty() || matched.is_ambiguous() {
        return matched;
    }
    let own: Vec<String> = matched
        .episode_ids()
        .iter()
        .filter_map(|id| library.episode(*id)?.title.as_deref())
        .map(title_key)
        .collect();
    if own
        .iter()
        .any(|title| title.len() >= SHORTEST_TITLE && name.contains(&format!(" {title} ")))
    {
        return matched;
    }
    // Another episode's title starting the text after the numbers, where
    // a release puts its title: not the series' name before them, nor a
    // phrase inside a longer title ("Return" in "Feelings That Won't
    // Return"). Nor one that is part of the file's own ("Big Week" for
    // "Big Week (2)").
    let after = format!(
        " {} ",
        // The tokens come without the extension (upstream's parser drops
        // it first), so nothing is cut from them.
        title_key(parsed.release_tokens.as_deref().unwrap_or(stem(file_name)))
    );
    let others: Vec<(i32, String)> = most_specific(&named_in_season(library, *season, &after))
        .into_iter()
        .filter(|(_, title)| after.starts_with(&format!(" {title} ")))
        .filter(|(id, title)| {
            !matched.episode_ids().contains(id)
                && !own
                    .iter()
                    .any(|own| own.contains(title.as_str()) || title.contains(own.as_str()))
        })
        .collect();
    match others.as_slice() {
        [(other, _)] => EpisodeMatch {
            alternatives: vec![Reading {
                ordering_id: matched.ordering_id.unwrap_or_default(),
                episodes: vec![MatchedEpisode {
                    episode_id: *other,
                    part: 0,
                }],
            }],
            decided_by: Decision::TitleDisagrees,
            ..matched
        },
        _ => matched,
    }
}

/// The episodes held in `season` by any ordering whose title is in
/// `name` (a padded [`title_key`]), as (id, key).
fn named_in_season(library: &SeriesLibrary, season: i32, name: &str) -> Vec<(i32, String)> {
    let mut ids: Vec<i32> = library
        .orderings
        .iter()
        .flat_map(|ordering| ordering.entries.iter())
        .filter(|entry| entry.season == season)
        .map(|entry| entry.episode_id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.into_iter()
        .filter_map(|id| {
            let title = title_key(library.episode(id)?.title.as_deref()?);
            (title.len() >= SHORTEST_TITLE && name.contains(&format!(" {title} ")))
                .then_some((id, title))
        })
        .collect()
}

/// `found` without titles that are part of another found one, so "Big
/// Week Part 2" wins over "Big Week".
fn most_specific(found: &[(i32, String)]) -> Vec<(i32, String)> {
    found
        .iter()
        .filter(|(id, title)| {
            !found.iter().any(|(other, longer)| {
                other != id && longer.len() > title.len() && longer.contains(title.as_str())
            })
        })
        .cloned()
        .collect()
}

/// A title as compared: upstream's normalized episode title, apostrophes
/// dropped first, since file names drop them ("Well.Never.Have.Paris").
pub(crate) fn title_key(title: &str) -> String {
    normalize_episode_title(&title.replace(['\'', '\u{2019}'], ""))
}

/// The name without its extension.
fn stem(file_name: &str) -> &str {
    file_name
        .rsplit_once('.')
        .map_or(file_name, |(stem, _)| stem)
}
