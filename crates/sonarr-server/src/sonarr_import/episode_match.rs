//! Sonarr's episodes to sonarr-rs's (D35). Sonarr numbers by TVDB,
//! sonarr-rs takes its episodes from TMDB; most shows number the same.
//!
//! In order, each Sonarr episode matches:
//! 1. the episode TMDB's aired ordering gives the same season and episode,
//!    when the air dates agree (within a day) or one is unknown;
//! 2. by absolute number in an absolute ordering (anime);
//! 3. the one episode of the series with the same air date.
//!
//! Each of ours is matched once. The rest stay unmatched: they keep the
//! season's monitoring, and files holding them are left for a disk scan.

use std::collections::{HashMap, HashSet};

use sonarr_matching::library::SeriesLibrary;

use super::sonarr_model::SonarrEpisode;

/// How each matched, keyed by Sonarr's episode id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EpisodeMatches {
    pub matched: HashMap<i32, i32>,
    pub by_number: usize,
    pub by_absolute: usize,
    pub by_air_date: usize,
    pub unmatched: Vec<i32>,
}

/// Matches `episodes` (one series') to `library`.
#[must_use]
pub fn match_episodes(episodes: &[&SonarrEpisode], library: &SeriesLibrary) -> EpisodeMatches {
    let mut matches = EpisodeMatches::default();
    let mut used = HashSet::new();
    let air_date = |id: i32| library.episode(id).and_then(|episode| episode.air_date);
    let aired = library
        .orderings
        .iter()
        .find(|ordering| ordering.kind == "official" && ordering.provider == "tmdb")
        .or_else(|| {
            library
                .orderings
                .iter()
                .find(|ordering| ordering.is_display)
        });
    let absolute = library
        .orderings
        .iter()
        .find(|ordering| ordering.kind == "absolute");

    let mut pending = Vec::new();
    for episode in episodes {
        let by_number = aired.and_then(|ordering| {
            ordering
                .entries
                .iter()
                .filter(|entry| {
                    entry.season == episode.season_number && entry.episode == episode.episode_number
                })
                .min_by_key(|entry| entry.part)
                .map(|entry| entry.episode_id)
        });
        let dates_agree = |id: i32| match (episode.air_date, air_date(id)) {
            (Some(theirs), Some(ours)) => (theirs - ours).num_days().abs() <= 1,
            _ => true,
        };
        match by_number.filter(|id| dates_agree(*id) && !used.contains(id)) {
            Some(id) => {
                used.insert(id);
                matches.matched.insert(episode.id, id);
                matches.by_number += 1;
            }
            None => pending.push(*episode),
        }
    }

    let mut still = Vec::new();
    for episode in pending {
        let by_absolute = episode.absolute_number.and_then(|number| {
            absolute?
                .entries
                .iter()
                .filter(|entry| entry.absolute == Some(number))
                .min_by_key(|entry| entry.part)
                .map(|entry| entry.episode_id)
        });
        match by_absolute.filter(|id| !used.contains(id)) {
            Some(id) => {
                used.insert(id);
                matches.matched.insert(episode.id, id);
                matches.by_absolute += 1;
            }
            None => still.push(episode),
        }
    }

    for episode in still {
        let same_day: Vec<i32> = match episode.air_date {
            Some(date) => library
                .episodes
                .iter()
                .filter(|ours| ours.air_date == Some(date) && !used.contains(&ours.id))
                .map(|ours| ours.id)
                .collect(),
            None => Vec::new(),
        };
        if let [id] = same_day[..] {
            used.insert(id);
            matches.matched.insert(episode.id, id);
            matches.by_air_date += 1;
        } else {
            matches.unmatched.push(episode.id);
        }
    }
    matches
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use sonarr_matching::library::{Entry, EpisodeContent, OrderingData, SeriesKind};

    fn date(day: u32) -> Option<NaiveDate> {
        NaiveDate::from_ymd_opt(2002, 6, day)
    }

    fn theirs(id: i32, season: i32, episode: i32, day: Option<u32>) -> SonarrEpisode {
        SonarrEpisode {
            id,
            series_id: 1,
            season_number: season,
            episode_number: episode,
            absolute_number: None,
            title: None,
            air_date: day.and_then(date),
            monitored: true,
            episode_file_id: None,
            tvdb_id: None,
        }
    }

    fn entry(episode_id: i32, season: i32, episode: i32, absolute: Option<i32>) -> Entry {
        Entry {
            episode_id,
            part: 0,
            season,
            episode,
            absolute,
        }
    }

    fn library(entries: Vec<Entry>, absolute: Vec<Entry>, days: &[(i32, u32)]) -> SeriesLibrary {
        let ordering = |id, kind: &str, entries| OrderingData {
            id,
            kind: kind.to_owned(),
            provider: "tmdb".to_owned(),
            name: kind.to_owned(),
            is_display: kind == "official",
            seasons: Vec::new(),
            entries,
        };
        SeriesLibrary {
            series_id: 1,
            kind: SeriesKind::Standard,
            episodes: days
                .iter()
                .map(|(id, day)| EpisodeContent {
                    id: *id,
                    title: None,
                    air_date: date(*day),
                })
                .collect(),
            orderings: vec![
                ordering(1, "official", entries),
                ordering(2, "absolute", absolute),
            ],
        }
    }

    #[test]
    fn numbers_match_when_air_dates_agree() {
        let ours = library(
            vec![
                entry(10, 1, 1, None),
                entry(11, 1, 2, None),
                entry(12, 1, 3, None),
            ],
            Vec::new(),
            &[(10, 7), (11, 14), (12, 21)],
        );
        let episodes = [
            theirs(1, 1, 1, Some(8)),
            theirs(2, 1, 2, None),
            // TVDB calls the 21st's episode 1x4: found by its date.
            theirs(3, 1, 4, Some(21)),
            // TMDB's 1x3 aired on the 21st, not the 1st: no match.
            theirs(4, 1, 3, Some(1)),
        ];
        let refs: Vec<&SonarrEpisode> = episodes.iter().collect();
        let matches = match_episodes(&refs, &ours);
        assert_eq!(matches.matched, HashMap::from([(1, 10), (2, 11), (3, 12)]));
        assert_eq!(
            (matches.by_number, matches.by_absolute, matches.by_air_date),
            (2, 0, 1)
        );
        assert_eq!(matches.unmatched, [4]);
    }

    #[test]
    fn anime_falls_back_to_absolute_numbers() {
        let ours = library(
            vec![entry(10, 1, 1, None), entry(11, 1, 2, None)],
            vec![entry(10, 1, 1, Some(1)), entry(11, 1, 2, Some(2))],
            &[],
        );
        let mut episode = theirs(1, 2, 1, None);
        episode.absolute_number = Some(2);
        let matches = match_episodes(&[&episode], &ours);
        assert_eq!(matches.matched, HashMap::from([(1, 11)]));
        assert_eq!(matches.by_absolute, 1);
    }

    #[test]
    fn an_air_date_shared_by_two_episodes_matches_neither() {
        let ours = library(Vec::new(), Vec::new(), &[(10, 7), (11, 7)]);
        let matches = match_episodes(&[&theirs(1, 5, 5, Some(7))], &ours);
        assert!(matches.matched.is_empty());
        assert_eq!(matches.unmatched, [1]);
    }
}
