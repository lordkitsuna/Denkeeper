//! Which series a release is for: upstream's `ParsingService.FindSeries` and
//! `SeriesService.FindAllByTitle`, with the alternate titles table standing in
//! for upstream's scene mappings and TMDB ids added to the id fallbacks.
//! Ported from Sonarr (GPLv3, Copyright Team Sonarr).

use sonarr_parser::parsed_episode_info::ParsedEpisodeInfo;
use sonarr_parser::title_parser::clean_series_title;

use crate::library::SeriesIdentity;

/// Ids an indexer gave with a release; 0 or empty when it gave none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexerIds {
    pub tvdb_id: i32,
    pub tmdb_id: i32,
    pub tvrage_id: i32,
    pub imdb_id: Option<String>,
}

/// Upstream's `SeriesMatchType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeriesMatchType {
    /// The series' title, original title or one of a release's titles.
    Title,
    /// An alternate title (upstream: a scene mapping).
    Alias,
    /// An indexer id; an alias may be worth adding.
    Id,
}

/// Upstream's `FindSeriesResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeriesMatch {
    Found {
        series_id: i32,
        by: SeriesMatchType,
    },
    /// Several series fit and nothing told them apart.
    Ambiguous {
        series_ids: Vec<i32>,
    },
    NotFound,
}

/// Finds the series a parsed release is for. `target` is the series a
/// search is for, checked first as upstream's search criteria are.
#[must_use]
pub fn find_series(
    series: &[SeriesIdentity],
    parsed: &ParsedEpisodeInfo,
    ids: &IndexerIds,
    target: Option<&SeriesIdentity>,
) -> SeriesMatch {
    let clean = clean_series_title(&parsed.series_title);

    // Upstream checks scene mappings first; alternate titles play that part.
    if let Some(alias) = by_alternate_title(series, &clean, target) {
        return alias;
    }

    if let Some(target) = target {
        if target
            .clean_original_title
            .as_deref()
            .is_some_and(|original| !original.is_empty() && original == clean)
            || target.clean_title == clean
        {
            return SeriesMatch::Found {
                series_id: target.id,
                by: SeriesMatchType::Title,
            };
        }
        let id_match = (ids.tvdb_id > 0 && Some(ids.tvdb_id) == target.tvdb_id)
            || (ids.tmdb_id > 0 && Some(ids.tmdb_id) == target.tmdb_id)
            || (ids.tvrage_id > 0 && Some(ids.tvrage_id) == target.tvrage_id && ids.tvdb_id <= 0)
            || (ids.imdb_id.as_deref().is_some_and(|imdb| !imdb.is_empty())
                && ids.imdb_id == target.imdb_id
                && ids.tvdb_id <= 0);
        if id_match {
            tracing::debug!(series_id = target.id, title = %parsed.series_title, "series found by id; an alias may be needed");
            return SeriesMatch::Found {
                series_id: target.id,
                by: SeriesMatchType::Id,
            };
        }
    }

    let mut ambiguous: Vec<i32> = Vec::new();
    if let Some(found) = select(by_title(series, &clean, None), &mut ambiguous) {
        return SeriesMatch::Found {
            series_id: found,
            by: SeriesMatchType::Title,
        };
    }
    if let Some(titles) = &parsed.series_title_info.all_titles {
        if let Some(found) = by_all_titles(
            series,
            titles,
            parsed.series_title_info.year,
            &mut ambiguous,
        ) {
            return SeriesMatch::Found {
                series_id: found,
                by: SeriesMatchType::Title,
            };
        }
    }
    let year = parsed.series_title_info.year;
    if year > 0 {
        let without_year = clean_series_title(&parsed.series_title_info.title_without_year);
        if let Some(found) = select(by_title(series, &without_year, Some(year)), &mut ambiguous) {
            return SeriesMatch::Found {
                series_id: found,
                by: SeriesMatchType::Title,
            };
        }
        // An alias of the title without its year, for a series of that year.
        let aliased: Vec<i32> = series
            .iter()
            .filter(|s| s.year == Some(year) && s.alternate_titles.contains(&without_year))
            .map(|s| s.id)
            .collect();
        if let [only] = aliased.as_slice() {
            return SeriesMatch::Found {
                series_id: *only,
                by: SeriesMatchType::Alias,
            };
        }
    }

    for kind in [IdKind::Tvdb, IdKind::Tmdb, IdKind::TvRage, IdKind::Imdb] {
        if !kind.applies(ids) {
            continue;
        }
        let found: Vec<&SeriesIdentity> = series.iter().filter(|s| kind.matches(s, ids)).collect();
        if let Some(found) = select_by_id(&found, &clean, &mut ambiguous) {
            tracing::debug!(series_id = found, title = %parsed.series_title, "series found by id; an alias may be needed");
            return SeriesMatch::Found {
                series_id: found,
                by: SeriesMatchType::Id,
            };
        }
    }

    if ambiguous.is_empty() {
        SeriesMatch::NotFound
    } else {
        SeriesMatch::Ambiguous {
            series_ids: ambiguous,
        }
    }
}

/// Indexer ids in upstream's order; TVRage and IMDb only count without a
/// TVDB id, as upstream.
#[derive(Clone, Copy)]
enum IdKind {
    Tvdb,
    Tmdb,
    TvRage,
    Imdb,
}

impl IdKind {
    fn applies(self, ids: &IndexerIds) -> bool {
        match self {
            Self::Tvdb => ids.tvdb_id > 0,
            Self::Tmdb => ids.tmdb_id > 0,
            Self::TvRage => ids.tvrage_id > 0 && ids.tvdb_id <= 0,
            Self::Imdb => {
                ids.imdb_id.as_deref().is_some_and(|imdb| !imdb.is_empty()) && ids.tvdb_id <= 0
            }
        }
    }

    fn matches(self, series: &SeriesIdentity, ids: &IndexerIds) -> bool {
        match self {
            Self::Tvdb => series.tvdb_id == Some(ids.tvdb_id),
            Self::Tmdb => series.tmdb_id == Some(ids.tmdb_id),
            Self::TvRage => series.tvrage_id == Some(ids.tvrage_id),
            Self::Imdb => series.imdb_id.is_some() && series.imdb_id == ids.imdb_id,
        }
    }
}

/// Series whose clean title or clean original title is `clean` (upstream's
/// `FindAllByTitle`), of `year` when given.
fn by_title(series: &[SeriesIdentity], clean: &str, year: Option<i32>) -> Vec<i32> {
    if clean.is_empty() {
        return Vec::new();
    }
    series
        .iter()
        .filter(|s| s.clean_title == clean || s.clean_original_title.as_deref() == Some(clean))
        .filter(|s| year.is_none() || s.year == year)
        .map(|s| s.id)
        .collect()
}

fn by_alternate_title(
    series: &[SeriesIdentity],
    clean: &str,
    target: Option<&SeriesIdentity>,
) -> Option<SeriesMatch> {
    if clean.is_empty() {
        return None;
    }
    let found: Vec<i32> = series
        .iter()
        .filter(|s| s.alternate_titles.iter().any(|t| t == clean))
        .map(|s| s.id)
        .collect();
    match found.as_slice() {
        [] => None,
        [only] => Some(SeriesMatch::Found {
            series_id: *only,
            by: SeriesMatchType::Alias,
        }),
        // The searched series wins a shared alias.
        many if target.is_some_and(|t| many.contains(&t.id)) => {
            target.map(|t| SeriesMatch::Found {
                series_id: t.id,
                by: SeriesMatchType::Alias,
            })
        }
        many => Some(SeriesMatch::Ambiguous {
            series_ids: many.to_vec(),
        }),
    }
}

/// Upstream's `SelectTitleMatch`: one match wins; several are ambiguous.
fn select(found: Vec<i32>, ambiguous: &mut Vec<i32>) -> Option<i32> {
    if let [only] = found.as_slice() {
        return Some(*only);
    }
    for id in found {
        if !ambiguous.contains(&id) {
            ambiguous.push(id);
        }
    }
    None
}

/// Upstream's `SelectSeries`: an id shared by several series is settled by
/// the release's title.
fn select_by_id(found: &[&SeriesIdentity], clean: &str, ambiguous: &mut Vec<i32>) -> Option<i32> {
    match found {
        [] => None,
        [only] => Some(only.id),
        many => {
            let titled: Vec<i32> = many
                .iter()
                .filter(|s| {
                    !clean.is_empty()
                        && (s.clean_title == clean
                            || s.clean_original_title.as_deref() == Some(clean))
                })
                .map(|s| s.id)
                .collect();
            if let [only] = titled.as_slice() {
                return Some(*only);
            }
            select(many.iter().map(|s| s.id).collect(), ambiguous)
        }
    }
}

/// Upstream's `GetSeriesByAllTitles`: every title of `A (B)` must point to
/// the same series.
fn by_all_titles(
    series: &[SeriesIdentity],
    titles: &[String],
    year: i32,
    ambiguous: &mut Vec<i32>,
) -> Option<i32> {
    let mut found: Option<i32> = None;
    for title in titles {
        let clean = clean_series_title(title);
        let candidate = if year > 0 {
            select(by_title(series, &clean, Some(year)), ambiguous).or_else(|| {
                select(
                    by_title(
                        series,
                        &clean_series_title(&format!("{title} {year}")),
                        None,
                    ),
                    ambiguous,
                )
            })
        } else {
            select(by_title(series, &clean, None), ambiguous)
        };
        let candidate = candidate.or_else(|| {
            let aliased: Vec<i32> = series
                .iter()
                .filter(|s| s.alternate_titles.contains(&clean))
                .map(|s| s.id)
                .collect();
            if let [only] = aliased.as_slice() {
                Some(*only)
            } else {
                None
            }
        });
        let Some(candidate) = candidate else { continue };
        match found {
            Some(previous) if previous != candidate => return None,
            _ => found = Some(candidate),
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::SeriesKind;
    use sonarr_parser::title_parser::parse_title;

    fn identity(id: i32, title: &str, year: i32) -> SeriesIdentity {
        SeriesIdentity {
            id,
            title: title.to_owned(),
            clean_title: clean_series_title(title),
            clean_original_title: None,
            year: Some(year),
            kind: SeriesKind::Standard,
            tvdb_id: Some(1000 + id),
            tmdb_id: Some(2000 + id),
            tvrage_id: None,
            imdb_id: None,
            alternate_titles: Vec::new(),
        }
    }

    fn find(series: &[SeriesIdentity], title: &str, ids: &IndexerIds) -> SeriesMatch {
        find_series(series, &parse_title(title).unwrap(), ids, None)
    }

    #[test]
    fn by_title_year_alias_and_ids() {
        let mut library = vec![
            identity(1, "Possible Agents", 2002),
            identity(2, "The Office (US)", 2005),
            identity(3, "Remake", 1990),
            identity(4, "Remake", 2020),
        ];
        library[0]
            .alternate_titles
            .push(clean_series_title("Agents Possible"));
        let none = IndexerIds::default();
        assert_eq!(
            find(&library, "Possible.Agents.S01E01.720p", &none),
            SeriesMatch::Found {
                series_id: 1,
                by: SeriesMatchType::Title
            }
        );
        assert_eq!(
            find(&library, "Agents.Possible.S01E01.720p", &none),
            SeriesMatch::Found {
                series_id: 1,
                by: SeriesMatchType::Alias
            }
        );
        assert_eq!(
            find(&library, "The.Office.US.S01E01.720p", &none),
            SeriesMatch::Found {
                series_id: 2,
                by: SeriesMatchType::Title
            }
        );
        assert_eq!(
            find(&library, "Remake.2020.S01E01.720p", &none),
            SeriesMatch::Found {
                series_id: 4,
                by: SeriesMatchType::Title
            }
        );
        assert_eq!(
            find(&library, "Remake.S01E01.720p", &none),
            SeriesMatch::Ambiguous {
                series_ids: vec![3, 4]
            }
        );
        let by_tmdb = IndexerIds {
            tmdb_id: 2003,
            ..IndexerIds::default()
        };
        assert_eq!(
            find(&library, "Some.Other.Name.S01E01.720p", &by_tmdb),
            SeriesMatch::Found {
                series_id: 3,
                by: SeriesMatchType::Id
            }
        );
        assert_eq!(
            find(&library, "Unknown.Show.S01E01.720p", &none),
            SeriesMatch::NotFound
        );
    }

    #[test]
    fn a_search_target_is_checked_first() {
        let library = vec![identity(3, "Remake", 1990), identity(4, "Remake", 2020)];
        let parsed = parse_title("Remake.S01E01.720p").unwrap();
        assert_eq!(
            find_series(&library, &parsed, &IndexerIds::default(), Some(&library[1])),
            SeriesMatch::Found {
                series_id: 4,
                by: SeriesMatchType::Title
            }
        );
    }

    #[test]
    fn all_titles_must_agree() {
        let library = vec![
            identity(1, "Possible Agents", 2002),
            identity(5, "Kanojo", 2010),
        ];
        let parsed = parse_title("Kanojo (Possible Agents) S01E01 720p").unwrap();
        assert!(parsed.series_title_info.all_titles.is_some(), "{parsed:?}");
        assert_eq!(
            find_series(&library, &parsed, &IndexerIds::default(), None),
            SeriesMatch::NotFound
        );
    }
}
