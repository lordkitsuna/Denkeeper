//! [`scene_entries`]: upstream's `XemService.PerformUpdate` and
//! `ExtrapolateMappings` as a pure function, building the scene ordering
//! (D77).
// Ported from Sonarr's XemService.cs (Copyright (c) Team Sonarr, GPLv3).

use std::collections::{HashMap, HashSet};

use denkeeper_db::library::{OrderingNumber, SceneEntry, SceneSource};

use super::xem_client::XemMapping;

/// An episode's number in TMDB's aired order, standing in for TVDB's,
/// which XEM's `tvdb` side numbers.
pub type OfficialNumber = OrderingNumber;

/// Scene numbers found for an episode, and whether extrapolated.
#[derive(Debug, Clone, Copy)]
struct Scene {
    season: i32,
    episode: i32,
    absolute: Option<i32>,
    extrapolated: bool,
}

fn absolute(number: i32) -> Option<i32> {
    (number > 0).then_some(number)
}

/// The scene ordering: XEM's numbers for the episodes it maps, upstream's
/// extrapolation after them, and TMDB's aired number for the rest (so the
/// ordering reads every release; one a scene number already took is left
/// out). Empty when XEM maps nothing.
#[must_use]
pub fn scene_entries(official: &[OfficialNumber], mappings: &[XemMapping]) -> Vec<SceneEntry> {
    if mappings.is_empty() {
        return Vec::new();
    }
    let mut scene: HashMap<i32, Scene> = HashMap::new();
    for mapping in mappings {
        let mut matching = official.iter().filter(|number| {
            number.season_number == mapping.tvdb.season
                && number.episode_number == mapping.tvdb.episode
        });
        // Upstream's `SingleOrDefault`: none, or more than one, is no episode.
        let (Some(episode), None) = (matching.next(), matching.next()) else {
            continue;
        };
        let to = mapping.scene;
        if to.absolute == 0 && to.season == 0 && to.episode == 0 {
            continue;
        }
        scene.insert(
            episode.episode_id,
            Scene {
                season: to.season,
                episode: to.episode,
                absolute: absolute(to.absolute),
                extrapolated: false,
            },
        );
    }
    if scene.values().any(|scene| scene.season != 0) {
        extrapolate(official, mappings, &mut scene);
    }

    let mut entries = Vec::with_capacity(official.len());
    let mut taken: HashSet<(i32, i32)> = HashSet::new();
    for number in official {
        if let Some(found) = scene.get(&number.episode_id) {
            taken.insert((found.season, found.episode));
            entries.push(SceneEntry {
                number: OrderingNumber {
                    episode_id: number.episode_id,
                    season_number: found.season,
                    episode_number: found.episode,
                    absolute_number: found.absolute,
                },
                source: if found.extrapolated {
                    SceneSource::Extrapolated
                } else {
                    SceneSource::Mapped
                },
            });
        }
    }
    for number in official {
        if scene.contains_key(&number.episode_id)
            || taken.contains(&(number.season_number, number.episode_number))
        {
            continue;
        }
        entries.push(SceneEntry {
            number: *number,
            source: SceneSource::Fallback,
        });
    }
    entries
}

/// Upstream's `ExtrapolateMappings`: episodes after the last mapped one of
/// a mapped season, or in seasons after the last mapped season, are
/// unverified and numbered on from the last mapping.
fn extrapolate(
    official: &[OfficialNumber],
    mappings: &[XemMapping],
    scene: &mut HashMap<i32, Scene>,
) {
    let mapped_seasons: HashSet<i32> = official
        .iter()
        .filter(|number| number.season_number != 0 && scene.contains_key(&number.episode_id))
        .map(|number| number.season_number)
        .collect();
    let mut scene_episodes: HashMap<i32, HashSet<i32>> = HashMap::new();
    let mut first_tvdb_episode: HashMap<i32, i32> = HashMap::new();
    for mapping in mappings {
        scene_episodes
            .entry(mapping.scene.season)
            .or_default()
            .insert(mapping.scene.episode);
        let first = first_tvdb_episode
            .entry(mapping.tvdb.season)
            .or_insert(mapping.tvdb.episode);
        *first = (*first).min(mapping.tvdb.episode);
    }
    let last_scene_season = mappings.iter().map(|m| m.scene.season).max().unwrap_or(0);
    let last_tvdb_season = mappings.iter().map(|m| m.tvdb.season).max().unwrap_or(0);

    let mut unverified: HashSet<i32> = HashSet::new();
    for number in official {
        if number.season_number == 0 || scene.contains_key(&number.episode_id) {
            continue;
        }
        if mapped_seasons.contains(&number.season_number) {
            if first_tvdb_episode
                .get(&number.season_number)
                .is_some_and(|first| *first <= number.episode_number)
                || scene_episodes
                    .get(&number.season_number)
                    .is_some_and(|episodes| episodes.contains(&number.episode_number))
            {
                unverified.insert(number.episode_id);
            }
        } else if last_scene_season != last_tvdb_season && number.season_number > last_tvdb_season {
            unverified.insert(number.episode_id);
        }
    }

    for number in official {
        if number.season_number == 0
            || scene.contains_key(&number.episode_id)
            || number.season_number < last_tvdb_season
            || !unverified.contains(&number.episode_id)
        {
            continue;
        }
        let season_mappings: Vec<&XemMapping> = mappings
            .iter()
            .filter(|m| m.tvdb.season == number.season_number)
            .collect();
        if season_mappings
            .iter()
            .any(|m| m.tvdb.episode >= number.episode_number)
        {
            continue;
        }
        // `OrderBy(..).Last()`: the last of the largest, in XEM's order.
        let last_of = |candidates: &mut dyn Iterator<Item = &XemMapping>,
                       key: fn(&XemMapping) -> i32| {
            let mut last: Option<&XemMapping> = None;
            for candidate in candidates {
                if last.is_none_or(|last| key(candidate) >= key(last)) {
                    last = Some(candidate);
                }
            }
            last.copied()
        };
        if let Some(last_episode) =
            last_of(&mut season_mappings.iter().copied(), |m| m.tvdb.episode)
        {
            let last_scene = last_of(
                &mut mappings
                    .iter()
                    .filter(|m| m.scene.season == last_episode.scene.season),
                |m| m.scene.episode,
            );
            if last_scene.is_some_and(|last| last.tvdb.season == 0) {
                continue;
            }
            let offset = number.episode_number - last_episode.tvdb.episode;
            scene.insert(
                number.episode_id,
                Scene {
                    season: last_episode.scene.season,
                    episode: last_episode.scene.episode + offset,
                    absolute: absolute(last_episode.scene.absolute + offset),
                    extrapolated: true,
                },
            );
        } else if last_tvdb_season != last_scene_season {
            let offset = number.season_number - last_tvdb_season;
            scene.insert(
                number.episode_id,
                Scene {
                    season: last_scene_season + offset,
                    episode: number.episode_number,
                    absolute: None,
                    extrapolated: true,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xem::XemNumbers;

    fn numbers(season: i32, episode: i32, absolute: i32) -> XemNumbers {
        XemNumbers {
            season,
            episode,
            absolute,
        }
    }

    fn map(tvdb: (i32, i32, i32), scene: (i32, i32, i32)) -> XemMapping {
        XemMapping {
            tvdb: numbers(tvdb.0, tvdb.1, tvdb.2),
            scene: numbers(scene.0, scene.1, scene.2),
        }
    }

    /// Ids are season * 100 + episode.
    fn official(seasons: &[(i32, i32)]) -> Vec<OfficialNumber> {
        let mut absolute = 0;
        let mut all = Vec::new();
        for (season, count) in seasons {
            for episode in 1..=*count {
                if *season > 0 {
                    absolute += 1;
                }
                all.push(OrderingNumber {
                    episode_id: season * 100 + episode,
                    season_number: *season,
                    episode_number: episode,
                    absolute_number: (*season > 0).then_some(absolute),
                });
            }
        }
        all
    }

    fn found(entries: &[SceneEntry], id: i32) -> (i32, i32, Option<i32>, SceneSource) {
        let entry = entries
            .iter()
            .find(|entry| entry.number.episode_id == id)
            .unwrap_or_else(|| panic!("{id} missing: {entries:?}"));
        (
            entry.number.season_number,
            entry.number.episode_number,
            entry.number.absolute_number,
            entry.source,
        )
    }

    #[test]
    fn nothing_mapped_is_no_ordering() {
        assert!(
            scene_entries(&official(&[(1, 3)]), &[]).is_empty(),
            "no XEM mapping gives no scene ordering"
        );
    }

    #[test]
    fn a_split_season_is_mapped_extrapolated_and_the_rest_kept() {
        // TVDB has one 4-episode season 1; the scene splits it after E02,
        // and XEM maps up to S01E03 only.
        let official = official(&[(0, 1), (1, 4), (2, 2)]);
        let mappings = [
            map((1, 1, 1), (1, 1, 1)),
            map((1, 2, 2), (1, 2, 2)),
            map((1, 3, 3), (2, 1, 3)),
        ];
        let entries = scene_entries(&official, &mappings);
        assert_eq!(found(&entries, 101), (1, 1, Some(1), SceneSource::Mapped));
        assert_eq!(found(&entries, 103), (2, 1, Some(3), SceneSource::Mapped));
        assert_eq!(
            found(&entries, 104),
            (2, 2, Some(4), SceneSource::Extrapolated),
            "numbered on from the last mapping"
        );
        // Season 2 comes after the last mapped TVDB season with the scene a
        // season ahead: S02E01 becomes S03E01.
        assert_eq!(
            found(&entries, 201),
            (3, 1, None, SceneSource::Extrapolated)
        );
        assert_eq!(found(&entries, 1), (0, 1, None, SceneSource::Fallback));
        assert_eq!(entries.len(), official.len());
    }

    #[test]
    fn empty_scene_numbers_and_unknown_episodes_are_skipped() {
        let official = official(&[(1, 2)]);
        let mappings = [map((1, 1, 1), (0, 0, 0)), map((1, 9, 9), (1, 9, 9))];
        let entries = scene_entries(&official, &mappings);
        assert_eq!(found(&entries, 101), (1, 1, Some(1), SceneSource::Fallback));
        assert_eq!(found(&entries, 102), (1, 2, Some(2), SceneSource::Fallback));
    }

    #[test]
    fn a_fallback_number_a_scene_number_took_is_left_out() {
        // The scene puts TVDB S01E03 at S01E02; TVDB's own S01E02 isn't on
        // XEM, but it's after the first mapped episode: unverified, and
        // not extrapolated (a mapping follows it), so no number of its own.
        let official = official(&[(1, 3)]);
        let mappings = [map((1, 1, 1), (1, 1, 1)), map((1, 3, 3), (1, 2, 2))];
        let entries = scene_entries(&official, &mappings);
        assert_eq!(found(&entries, 103), (1, 2, Some(2), SceneSource::Mapped));
        assert!(
            entries.iter().all(|entry| entry.number.episode_id != 102),
            "{entries:?}"
        );
    }
}
