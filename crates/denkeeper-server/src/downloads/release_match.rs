//! [`ReleaseMatch`]: a release title matched to the library (D21), for
//! downloads; `/api/v5/parse` shows the same matching in full.

use denkeeper_db::library;
use denkeeper_db::sqlx::PgPool;
use denkeeper_matching::episode_match::match_episodes;
use denkeeper_matching::find_series::{IndexerIds, SeriesMatch, find_series};
use denkeeper_matching::library::SeriesIdentity;
use denkeeper_parser::title_parser::parse_title;

/// What a title matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseMatch {
    pub series: SeriesFound,
    /// In release order; empty when no series or no episodes matched.
    pub episode_ids: Vec<i32>,
    /// The orderings disagreed and only a default chose (D21).
    pub episodes_ambiguous: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeriesFound {
    Found(i32),
    /// Several series fit; their titles.
    Ambiguous(Vec<String>),
    NotFound,
    /// The title didn't parse as a release.
    Unparsed,
}

impl ReleaseMatch {
    fn without_series(series: SeriesFound) -> Self {
        Self {
            series,
            episode_ids: Vec::new(),
            episodes_ambiguous: false,
        }
    }

    pub fn series_id(&self) -> Option<i32> {
        match self.series {
            SeriesFound::Found(id) => Some(id),
            _ => None,
        }
    }
}

/// Parses `title` as upstream's `TrackDownload` does (`ParseTitle`) and
/// matches it against `identities`.
pub async fn match_release(
    pool: &PgPool,
    identities: &[SeriesIdentity],
    title: &str,
) -> Result<ReleaseMatch, denkeeper_db::sqlx::Error> {
    let Some(parsed) = parse_title(title) else {
        return Ok(ReleaseMatch::without_series(SeriesFound::Unparsed));
    };
    let series_id = match find_series(identities, &parsed, &IndexerIds::default(), None) {
        SeriesMatch::Found { series_id, .. } => series_id,
        SeriesMatch::Ambiguous { series_ids } => {
            let mut titles = Vec::new();
            for id in &series_ids {
                if let Some(identity) = identities.iter().find(|identity| identity.id == *id) {
                    titles.push(identity.title.clone());
                }
            }
            return Ok(ReleaseMatch::without_series(SeriesFound::Ambiguous(titles)));
        }
        SeriesMatch::NotFound => return Ok(ReleaseMatch::without_series(SeriesFound::NotFound)),
    };
    let Some(series_library) = library::series_library(pool, series_id).await? else {
        return Ok(ReleaseMatch::without_series(SeriesFound::NotFound));
    };
    let matched = match_episodes(&series_library, &parsed);
    Ok(ReleaseMatch {
        series: SeriesFound::Found(series_id),
        episode_ids: matched.episode_ids(),
        episodes_ambiguous: matched.is_ambiguous(),
    })
}
