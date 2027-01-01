//! Which episodes a release is, read in every ordering of the series (D14,
//! D21). The per-number rules follow upstream's `ParsingService.GetEpisodes`
//! (GPLv3, Copyright Team Sonarr); choosing between orderings is ours.

use chrono::NaiveDate;
use denkeeper_parser::parsed_episode_info::ParsedEpisodeInfo;
use denkeeper_parser::title_parser::{clean_series_title, normalize_episode_title};

use crate::file_match::title_key;

use crate::library::{Entry, OrderingData, SeriesKind, SeriesLibrary};
use crate::season_parts::{part_entries, season_entries};
use crate::title_season::title_season;

/// An episode a release holds; `part` > 0 when it holds a piece of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct MatchedEpisode {
    pub episode_id: i32,
    pub part: i16,
}

/// What settled the choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Nothing in the library fits the release.
    NoMatch,
    /// A daily release for a standard series (upstream's
    /// `ValidateParsedEpisodeInfo`).
    WrongSeriesType,
    /// By air date, which is the same in every ordering.
    AirDate,
    /// A special named by its episode title.
    SpecialTitle,
    /// Every ordering that reads the release reads it the same way.
    Agreement,
    /// The release names an episode title only one reading holds.
    EpisodeTitle,
    /// Readings differ; the display ordering's was taken. It is TMDB's
    /// aired order, the default, so this is only a default's choice.
    DisplayOrdering,
    /// Readings differ; the display ordering's was taken, and it is one
    /// the user chose (any but TMDB's aired order, D239, or that one once
    /// picked, D246).
    ChosenOrdering,
    /// Readings differ; TMDB's aired order was taken.
    AiredOrder,
    /// Readings differ, neither default ordering reads it, and more
    /// orderings read it this way than any other (D255).
    MostOrderings,
    /// Readings differ, neither default ordering reads it, and no reading
    /// is shared by more orderings than the others.
    FirstOrdering,
    /// A file's number reads one episode and its title names another of
    /// the season, the alternative (D254).
    TitleDisagrees,
    /// Readings differ, no ordering the user chose reads it, and the
    /// scene numbering (XEM) reads it as the display ordering does, no
    /// other reading being XEM's: the display's default is confirmed
    /// (D268).
    SceneNumbering,
}

/// One ordering's reading of the release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    pub ordering_id: i32,
    pub episodes: Vec<MatchedEpisode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeMatch {
    pub episodes: Vec<MatchedEpisode>,
    /// The ordering read, when one was.
    pub ordering_id: Option<i32>,
    pub decided_by: Decision,
    /// Readings that differ from the chosen one.
    pub alternatives: Vec<Reading>,
}

impl EpisodeMatch {
    fn none(decided_by: Decision) -> Self {
        Self {
            episodes: Vec::new(),
            ordering_id: None,
            decided_by,
            alternatives: Vec::new(),
        }
    }

    /// Chosen by a default while other readings exist: grabbing may go
    /// ahead, importing a file must not (D14). A display ordering the user
    /// chose is not a default (D239).
    #[must_use]
    pub fn is_ambiguous(&self) -> bool {
        !self.alternatives.is_empty()
            && matches!(
                self.decided_by,
                Decision::DisplayOrdering
                    | Decision::AiredOrder
                    | Decision::MostOrderings
                    | Decision::FirstOrdering
                    | Decision::TitleDisagrees
            )
    }

    #[must_use]
    pub fn episode_ids(&self) -> Vec<i32> {
        let mut ids: Vec<i32> = self.episodes.iter().map(|e| e.episode_id).collect();
        ids.dedup();
        ids
    }
}

/// Matches a parsed release to episodes of `library`'s series.
#[must_use]
pub fn match_episodes(library: &SeriesLibrary, parsed: &ParsedEpisodeInfo) -> EpisodeMatch {
    if parsed.is_daily() {
        if library.kind == SeriesKind::Standard {
            tracing::debug!(
                series_id = library.series_id,
                "daily-style release for a standard series"
            );
            return EpisodeMatch::none(Decision::WrongSeriesType);
        }
        return by_air_date(library, parsed);
    }
    // Upstream needs a season (absolute-only releases carry season 0).
    let Some(&season) = parsed.season_numbers.first() else {
        return EpisodeMatch::none(Decision::NoMatch);
    };
    if !parsed.full_season && !parsed.is_partial_season && !parsed.is_absolute_numbering() {
        if parsed.is_possible_scene_season_special()
            && let Some(found) = special_by_title(library, &parsed.release_title)
        {
            return found;
        }
        if parsed.special && season != 0 {
            return EpisodeMatch::none(Decision::NoMatch);
        }
    }

    let readings: Vec<Reading> = library
        .orderings
        .iter()
        .filter(|ordering| ordering.is_display || !specials_only(library, ordering))
        .filter_map(|ordering| {
            read(library, ordering, parsed, season).map(|episodes| Reading {
                ordering_id: ordering.id,
                episodes,
            })
        })
        .collect();
    choose(library, parsed, readings)
}

/// Whether every episode `ordering` holds is a special in TMDB's aired
/// order: an episode group of OADs (D249), numbered as its own season 1.
/// Such a group doesn't read releases unless displayed: its `S01E01` is an
/// OAD only by its layout. `false` without an aired order to tell.
fn specials_only(library: &SeriesLibrary, ordering: &OrderingData) -> bool {
    let Some(aired) = library.orderings.iter().find(|o| o.is_aired_order()) else {
        return false;
    };
    !ordering.is_aired_order()
        && !ordering.entries.is_empty()
        && ordering.entries.iter().all(|entry| {
            aired
                .entries
                .iter()
                .any(|held| held.episode_id == entry.episode_id && held.season == 0)
        })
}

/// One ordering's reading, `None` unless every number the release names is
/// in it.
fn read(
    library: &SeriesLibrary,
    ordering: &OrderingData,
    parsed: &ParsedEpisodeInfo,
    season: i32,
) -> Option<Vec<MatchedEpisode>> {
    let entries: Vec<Entry> = if parsed.full_season {
        let seasons = if parsed.is_multi_season() {
            parsed.season_numbers.clone()
        } else {
            vec![season]
        };
        seasons
            .iter()
            .flat_map(|s| season_entries(ordering, *s))
            .collect()
    } else if parsed.is_partial_season {
        part_entries(library, ordering, season, parsed.season_part)?
    } else if parsed.is_absolute_numbering() {
        let named_season = title_season(&parsed.series_title).filter(|named| *named > 0);
        let mut entries = Vec::new();
        for number in &parsed.absolute_episode_numbers {
            let found = if parsed.special {
                // Upstream: an absolute special is episode N of season 0.
                at_number(ordering, 0, *number)
            } else if let Some(named) = named_season {
                in_named_season(ordering, named, *number)
            } else {
                at_absolute(ordering, *number)
            };
            if found.is_empty() {
                return None;
            }
            entries.extend(found);
        }
        entries
    } else {
        let mut entries = Vec::new();
        for number in &parsed.episode_numbers {
            let found = at_number(ordering, season, *number);
            if found.is_empty() {
                return None;
            }
            entries.extend(found);
        }
        entries
    };
    if entries.is_empty() {
        return None;
    }
    let mut episodes: Vec<MatchedEpisode> = Vec::new();
    for entry in entries {
        let matched = MatchedEpisode {
            episode_id: entry.episode_id,
            part: entry.part,
        };
        if !episodes.contains(&matched) {
            episodes.push(matched);
        }
    }
    Some(episodes)
}

/// The entries numbered `season`x`number` (several when the ordering merges
/// episodes into one number).
fn at_number(ordering: &OrderingData, season: i32, number: i32) -> Vec<Entry> {
    let mut found: Vec<Entry> = ordering
        .entries
        .iter()
        .copied()
        .filter(|entry| entry.season == season && entry.episode == number)
        .collect();
    found.sort_by_key(|entry| (entry.episode_id, entry.part));
    found
}

/// Number `number` of a title that names season `named` (`Show S2 - 03`),
/// as upstream reads a scene season's title (`GetAnimeEpisodes`): episode
/// `number` of that season, else the absolute `number` when it falls in
/// that season (a group counting on from season 1), else nothing. Never an
/// episode of another season (D228).
fn in_named_season(ordering: &OrderingData, named: i32, number: i32) -> Vec<Entry> {
    let in_season = at_number(ordering, named, number);
    if !in_season.is_empty() {
        return in_season;
    }
    let absolute = at_absolute(ordering, number);
    if absolute.iter().all(|entry| entry.season == named) {
        absolute
    } else {
        Vec::new()
    }
}

/// Absolute `number`: the ordering's own absolute numbers when it has any,
/// else the position in aired order across regular seasons. An own number
/// held by more than one episode reads nothing (upstream's "Don't allow
/// multiple results without a scene name mapping" in `GetAnimeEpisodes`):
/// XEM's scene numbers may start again each season (D248).
fn at_absolute(ordering: &OrderingData, number: i32) -> Vec<Entry> {
    if ordering
        .entries
        .iter()
        .any(|entry| entry.absolute.is_some())
    {
        let found: Vec<Entry> = ordering
            .entries
            .iter()
            .copied()
            .filter(|entry| entry.absolute == Some(number))
            .collect();
        let first = found.first().map(|entry| entry.episode_id);
        if found.iter().any(|entry| Some(entry.episode_id) != first) {
            return Vec::new();
        }
        return found;
    }
    let mut regular: Vec<Entry> = ordering
        .entries
        .iter()
        .copied()
        .filter(|entry| entry.season > 0)
        .collect();
    regular.sort_by_key(|entry| (entry.season, entry.episode, entry.part));
    let mut position = 0;
    let mut last_episode = None;
    let mut found = Vec::new();
    for entry in regular {
        if last_episode != Some(entry.episode_id) {
            position += 1;
            last_episode = Some(entry.episode_id);
        }
        if position == number {
            found.push(entry);
        } else if position > number {
            break;
        }
    }
    found
}

/// Upstream's daily lookup: the episode that aired that day; among
/// several, the only one not a special, or `daily_part`'s (1-based) in
/// season and episode order, as upstream's `FindEpisode(date, part)`.
fn by_air_date(library: &SeriesLibrary, parsed: &ParsedEpisodeInfo) -> EpisodeMatch {
    let Some(date) = parsed
        .air_date
        .as_deref()
        .and_then(|text| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok())
    else {
        return EpisodeMatch::none(Decision::NoMatch);
    };
    let mut on_date: Vec<i32> = library
        .episodes
        .iter()
        .filter(|e| e.air_date == Some(date))
        .map(|e| e.id)
        .collect();
    on_date.sort_unstable();
    // Several that day: upstream's `FindOneByAirDate` leaves out the
    // specials, then takes the only one left, or the part's place in
    // season and episode order (the aired order's, D262).
    let aired = library.orderings.iter().find(|o| o.is_aired_order());
    let place = |id: i32| {
        aired.and_then(|ordering| {
            ordering
                .entries
                .iter()
                .find(|entry| entry.episode_id == id)
                .map(|entry| (entry.season, entry.episode))
        })
    };
    let mut regular: Vec<i32> = on_date
        .iter()
        .copied()
        .filter(|id| place(*id).is_none_or(|(season, _)| season > 0))
        .collect();
    regular.sort_by_key(|id| (place(*id).unwrap_or((i32::MAX, i32::MAX)), *id));
    let chosen = match (on_date.as_slice(), parsed.daily_part) {
        ([only], _) => Some(*only),
        (_, None) => match regular.as_slice() {
            [only] => Some(*only),
            _ => None,
        },
        (_, Some(part)) => usize::try_from(part - 1)
            .ok()
            .and_then(|index| regular.get(index).copied()),
    };
    match chosen {
        Some(episode_id) => EpisodeMatch {
            episodes: vec![MatchedEpisode {
                episode_id,
                part: 0,
            }],
            ordering_id: None,
            decided_by: Decision::AirDate,
            alternatives: Vec::new(),
        },
        None => EpisodeMatch::none(Decision::NoMatch),
    }
}

/// Upstream's `FindEpisodeByTitle` in season 0 of any ordering: the special
/// whose title appears earliest (then longest) in the release title.
fn special_by_title(library: &SeriesLibrary, release_title: &str) -> Option<EpisodeMatch> {
    let normalized = normalize_episode_title(release_title);
    let clean = clean_series_title(&normalized);
    let mut specials: Vec<i32> = library
        .orderings
        .iter()
        .flat_map(|o| {
            o.entries
                .iter()
                .filter(|e| e.season == 0)
                .map(|e| e.episode_id)
        })
        .collect();
    specials.sort_unstable();
    specials.dedup();
    let mut best: Option<(usize, usize, i32)> = None;
    for id in specials {
        let Some(title) = library
            .episode(id)
            .and_then(|e| e.title.as_deref())
            .filter(|t| !t.is_empty())
        else {
            continue;
        };
        let episode_title = normalize_episode_title(title);
        let clean_title = clean_series_title(&episode_title);
        let positions = [
            (!episode_title.is_empty())
                .then(|| normalized.find(&episode_title))
                .flatten(),
            (!clean_title.is_empty())
                .then(|| clean.find(&clean_title))
                .flatten(),
        ];
        for position in positions.into_iter().flatten() {
            let candidate = (position, usize::MAX - episode_title.len(), id);
            if best.is_none_or(|current| candidate < current) {
                best = Some(candidate);
            }
        }
    }
    best.map(|(_, _, episode_id)| EpisodeMatch {
        episodes: vec![MatchedEpisode {
            episode_id,
            part: 0,
        }],
        ordering_id: None,
        decided_by: Decision::SpecialTitle,
        alternatives: Vec::new(),
    })
}

/// The fewest characters of an episode title found without ending a
/// word (D259).
const RUN_ON_TITLE: usize = 6;

/// Chooses among readings by D21's evidence.
fn choose(
    library: &SeriesLibrary,
    parsed: &ParsedEpisodeInfo,
    readings: Vec<Reading>,
) -> EpisodeMatch {
    if readings.is_empty() {
        return EpisodeMatch::none(Decision::NoMatch);
    }
    // Group orderings that read the release the same way.
    let mut groups: Vec<(Vec<MatchedEpisode>, Vec<i32>)> = Vec::new();
    for reading in &readings {
        let mut key = reading.episodes.clone();
        key.sort_unstable();
        match groups.iter_mut().find(|(episodes, _)| *episodes == key) {
            Some((_, orderings)) => orderings.push(reading.ordering_id),
            None => groups.push((key, vec![reading.ordering_id])),
        }
    }
    let ordering = |id: i32| library.orderings.iter().find(|o| o.id == id);
    let preferred = |orderings: &[i32]| -> i32 {
        orderings
            .iter()
            .copied()
            .find(|id| ordering(*id).is_some_and(|o| o.is_display))
            .or_else(|| {
                orderings
                    .iter()
                    .copied()
                    .find(|id| ordering(*id).is_some_and(OrderingData::is_aired_order))
            })
            .unwrap_or(orderings[0])
    };
    let reading_of = |id: i32| {
        readings
            .iter()
            .find(|r| r.ordering_id == id)
            .map(|r| r.episodes.clone())
            .unwrap_or_default()
    };
    let finish = |chosen_group: usize, decided_by: Decision| {
        let chosen = preferred(&groups[chosen_group].1);
        let alternatives = groups
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != chosen_group)
            .map(|(_, (_, orderings))| {
                let id = preferred(orderings);
                Reading {
                    ordering_id: id,
                    episodes: reading_of(id),
                }
            })
            .collect();
        EpisodeMatch {
            episodes: reading_of(chosen),
            ordering_id: Some(chosen),
            decided_by,
            alternatives,
        }
    };

    if groups.len() == 1 {
        return finish(0, Decision::Agreement);
    }

    // An episode title in the text after the numbers held by only one
    // reading (D262). None when nothing follows the numbers (the parser
    // then gives the whole name, the series' included). A one-word title
    // counts only right after the numbers, where a name puts it: further
    // on, a tag or the group ("Hybrid", "-FLUX") would pass for it. Titles
    // are compared as the file check compares them, apostrophes dropped
    // (D254), `_` joining a multi-episode file's titles; a short one is a
    // whole word ("Rem" isn't "Remux"), a longer one may run on ("Mirror"
    // in "Mirrors", a title glued to the quality, D259).
    let after = parsed
        .release_tokens
        .as_deref()
        .filter(|tokens| *tokens != parsed.release_title)
        .map(|tokens| format!(" {} ", title_key(&tokens.replace('_', " "))));
    let holds = |title: &str| {
        after.as_deref().is_some_and(|after| {
            let found_at = |text: &str| {
                text.starts_with(&format!(" {title} "))
                    || (title.len() >= RUN_ON_TITLE && text.starts_with(&format!(" {title}")))
            };
            found_at(after)
                || (title.contains(' ')
                    && after
                        .match_indices(' ')
                        .any(|(at, _)| found_at(&after[at..])))
        })
    };
    let titled: Vec<usize> = groups
        .iter()
        .enumerate()
        .filter(|(_, (episodes, _))| {
            episodes.iter().any(|e| {
                library
                    .episode(e.episode_id)
                    .and_then(|e| e.title.as_deref())
                    .is_some_and(|title| {
                        let title = title_key(title);
                        title.len() >= 3 && holds(&title)
                    })
            })
        })
        .map(|(index, _)| index)
        .collect();
    if let [only] = titled.as_slice() {
        return finish(*only, Decision::EpisodeTitle);
    }

    // XEM as a tie-break only (D268): never over an ordering the user
    // chose, and only confirming the display ordering's reading, when one
    // reading alone is the scene numbering's. Against the display it
    // decides nothing: on the owner's names every such file was wrong
    // both ways (a season's later parts), and is better held.
    let chosen_reads = groups.iter().any(|(_, orderings)| {
        orderings
            .iter()
            .any(|id| ordering(*id).is_some_and(|o| o.is_display && o.is_chosen))
    });
    if !chosen_reads {
        let scene: Vec<usize> = groups
            .iter()
            .enumerate()
            .filter(|(_, (_, orderings))| {
                orderings
                    .iter()
                    .any(|id| ordering(*id).is_some_and(|o| o.provider == "scene"))
            })
            .map(|(index, _)| index)
            .collect();
        let display = groups.iter().position(|(_, orderings)| {
            orderings
                .iter()
                .any(|id| ordering(*id).is_some_and(|o| o.is_display))
        });
        if let [only] = scene.as_slice()
            && Some(*only) == display
        {
            return finish(*only, Decision::SceneNumbering);
        }
    }

    let with = |test: fn(&OrderingData) -> bool| {
        groups
            .iter()
            .position(|(_, orderings)| orderings.iter().any(|id| ordering(*id).is_some_and(test)))
    };
    if let Some(index) = with(|o| o.is_display) {
        // Only TMDB's aired order is displayed without being chosen, until
        // the user picks it (D246).
        let chosen = groups[index]
            .1
            .iter()
            .any(|id| ordering(*id).is_some_and(|o| o.is_display && o.is_chosen));
        let decided_by = if chosen {
            Decision::ChosenOrdering
        } else {
            Decision::DisplayOrdering
        };
        return finish(index, decided_by);
    }
    if let Some(index) = with(OrderingData::is_aired_order) {
        return finish(index, Decision::AiredOrder);
    }
    // Neither default reads it: the reading more orderings share than any
    // other (D255), else the first.
    let most = groups.iter().map(|(_, orderings)| orderings.len()).max();
    let widest: Vec<usize> = groups
        .iter()
        .enumerate()
        .filter(|(_, (_, orderings))| Some(orderings.len()) == most)
        .map(|(index, _)| index)
        .collect();
    if let [only] = widest.as_slice() {
        return finish(*only, Decision::MostOrderings);
    }
    finish(0, Decision::FirstOrdering)
}
