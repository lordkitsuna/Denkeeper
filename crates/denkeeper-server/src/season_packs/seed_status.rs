//! How far a season's downloads have seeded (D257), read from their
//! clients now: each download's seed time against its indexer's seed
//! goal plus the margin (`seedMarginDays`). Private trackers punish a
//! torrent removed before its seed time, and their count can lag the
//! client's, so only the seed time counts, never the ratio alone, and a
//! download whose goal or seed time isn't known never counts as seeded.

use std::collections::BTreeMap;
use std::time::Duration;

use denkeeper_db::downloads::{self, SeasonDownload};
use denkeeper_db::indexers;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_download::DownloadClientItem;
use denkeeper_profiles::Library;

use crate::search::grab::connect;

/// Where a download stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seeding {
    /// Seeded its goal and the margin.
    Met,
    /// This much seed time still to go.
    Left(Duration),
    /// Its indexer sets no seed time (or is gone): the user decides.
    NoGoal,
    /// Its client doesn't report seed time, or couldn't be read.
    NotReported,
    /// No longer in its client.
    Gone,
    /// Usenet: nothing to seed.
    NotTorrent,
}

impl Seeding {
    /// Nothing stands in the way of replacing or removing it.
    #[must_use]
    pub fn done(self) -> bool {
        matches!(self, Self::Met | Self::Gone | Self::NotTorrent)
    }
}

/// `seeded` against `goal` and `margin`.
#[must_use]
pub fn seeding(seeded: Option<Duration>, goal: Option<Duration>, margin: Duration) -> Seeding {
    let Some(seeded) = seeded else {
        return Seeding::NotReported;
    };
    let Some(goal) = goal else {
        return Seeding::NoGoal;
    };
    match (goal + margin).checked_sub(seeded) {
        Some(left) if !left.is_zero() => Seeding::Left(left),
        _ => Seeding::Met,
    }
}

/// One download of the season, as its client reports it now.
#[derive(Debug, Clone, PartialEq)]
pub struct SeedRow {
    pub tracked_download_id: i32,
    pub download_client_id: i32,
    pub client_name: String,
    pub download_id: String,
    pub title: String,
    /// The season's episodes its files are, displayed numbering.
    pub episodes: Vec<i32>,
    pub indexer: Option<String>,
    pub seeded: Option<Duration>,
    pub ratio: Option<f64>,
    /// The indexer's seed time.
    pub goal: Option<Duration>,
    pub seeding: Seeding,
}

/// A season's downloads and what reading their clients ran into.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SeasonSeeds {
    pub rows: Vec<SeedRow>,
    /// A client that couldn't be read, with why.
    pub problems: Vec<String>,
}

impl SeasonSeeds {
    /// Every download is [`Seeding::done`].
    #[must_use]
    pub fn all_done(&self) -> bool {
        self.rows.iter().all(|row| row.seeding.done())
    }

    /// The least seed time among the downloads still seeding, for the
    /// user to judge when no goal is set.
    #[must_use]
    pub fn shortest_seeded(&self) -> Option<Duration> {
        self.rows
            .iter()
            .filter(|row| row.seeding != Seeding::Gone)
            .filter_map(|row| row.seeded)
            .min()
    }
}

/// The seed status of the downloads `series_id`'s season `season` was
/// imported from, each client read once.
///
/// # Errors
/// The database's. A client that can't be read is a problem, its
/// downloads [`Seeding::NotReported`].
pub async fn season_seeds(
    pool: &PgPool,
    series_id: i32,
    season: i32,
    margin: Duration,
) -> Result<SeasonSeeds, sqlx::Error> {
    let found = downloads::season_file_downloads(pool, series_id, season).await?;
    let mut by_download: BTreeMap<i32, (SeasonDownload, Vec<i32>)> = BTreeMap::new();
    for download in found {
        let entry = by_download
            .entry(download.tracked_download_id)
            .or_insert_with(|| (download.clone(), Vec::new()));
        if !entry.1.contains(&download.episode_number) {
            entry.1.push(download.episode_number);
        }
    }
    let clients = downloads::download_clients(pool, Library::Series).await?;
    let goals = seed_goals(pool).await?;
    let mut seeds = SeasonSeeds::default();
    let mut listed: BTreeMap<i32, Option<Vec<DownloadClientItem>>> = BTreeMap::new();
    for (download, episodes) in by_download.into_values() {
        let client = clients
            .iter()
            .find(|client| client.id == download.download_client_id);
        let client_name = client.map_or_else(String::new, |client| client.definition.name.clone());
        let goal = goals.of(download.indexer.as_deref(), &download.title);
        let mut row = SeedRow {
            tracked_download_id: download.tracked_download_id,
            download_client_id: download.download_client_id,
            client_name,
            download_id: download.download_id.clone(),
            title: download.title.clone(),
            episodes,
            indexer: download.indexer.clone(),
            seeded: None,
            ratio: None,
            goal,
            seeding: Seeding::Gone,
        };
        if download.protocol != "torrent" {
            row.seeding = Seeding::NotTorrent;
        } else if download.gone || client.is_none() {
            row.seeding = Seeding::Gone;
        } else if let Some(client) = client {
            if let std::collections::btree_map::Entry::Vacant(entry) = listed.entry(client.id) {
                let items = match connect(client, client.library) {
                    Ok(connection) => connection.items().await.map_err(|error| error.to_string()),
                    Err(error) => Err(error.to_string()),
                };
                let items = items
                    .map_err(|error| {
                        seeds
                            .problems
                            .push(format!("{}: {error}", client.definition.name));
                    })
                    .ok();
                entry.insert(items);
            }
            row.seeding = match listed.get(&client.id).and_then(Option::as_ref) {
                None => Seeding::NotReported,
                Some(items) => match items
                    .iter()
                    .find(|item| item.download_id.eq_ignore_ascii_case(&download.download_id))
                {
                    None => Seeding::Gone,
                    Some(item) => {
                        row.seeded = item.seeding_time;
                        row.ratio = item.seed_ratio;
                        seeding(item.seeding_time, goal, margin)
                    }
                },
            };
        }
        seeds.rows.push(row);
    }
    Ok(seeds)
}

/// An indexer's seed times: an episode's and a season pack's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct IndexerGoal {
    single: Option<Duration>,
    /// Set only when the indexer sets one for packs.
    pack: Option<Duration>,
}

/// The series indexers' seed times, by indexer name.
#[derive(Debug, Default)]
pub(crate) struct SeedGoals(BTreeMap<String, IndexerGoal>);

impl SeedGoals {
    /// The seed time the download `title` grabbed from `indexer` must
    /// reach. A season pack's is the longer of the indexer's pack and
    /// episode seed times (D260): the tracker's rule for packs may be the
    /// longer one whichever the grab told the client. `None` when its
    /// indexer is unknown or sets none.
    pub(crate) fn of(&self, indexer: Option<&str>, title: &str) -> Option<Duration> {
        let goal = self.0.get(indexer?)?;
        let full_season = denkeeper_parser::title_parser::parse_title(title)
            .is_some_and(|parsed| parsed.full_season);
        if full_season {
            goal.single.max(goal.pack)
        } else {
            goal.single
        }
    }
}

/// Minutes as set on an indexer: `None` for none or zero.
fn minutes(value: Option<i32>) -> Option<Duration> {
    value
        .and_then(|minutes| u64::try_from(minutes).ok())
        .filter(|minutes| *minutes > 0)
        .map(|minutes| Duration::from_secs(minutes * 60))
}

/// Each series indexer's seed times by name.
pub(crate) async fn seed_goals(pool: &PgPool) -> Result<SeedGoals, sqlx::Error> {
    let mut goals = BTreeMap::new();
    for row in indexers::indexers(pool, Library::Series).await? {
        let goal = crate::client_cache::indexer(
            row.id,
            &row.definition.implementation,
            &row.definition.settings,
        )
        .ok()
        .map(|indexer| {
            let settings = indexer.settings();
            IndexerGoal {
                single: minutes(settings.seed_time),
                pack: minutes(settings.season_pack_seed_time),
            }
        })
        .unwrap_or_default();
        goals.insert(row.definition.name, goal);
    }
    Ok(SeedGoals(goals))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: Duration = Duration::from_secs(3600);
    const DAY: Duration = Duration::from_secs(86_400);

    #[test]
    fn a_pack_waits_for_the_longer_of_its_indexers_seed_times() {
        let goals = SeedGoals(BTreeMap::from([(
            "Tracker".to_owned(),
            IndexerGoal {
                single: Some(DAY),
                pack: Some(14 * DAY),
            },
        )]));
        assert_eq!(
            goals.of(Some("Tracker"), "Possible.Agents.S01.720p.HDTV.x264-GRP"),
            Some(14 * DAY),
            "a season pack"
        );
        assert_eq!(
            goals.of(Some("Tracker"), "Possible.Agents.S01E02.720p.HDTV.x264-GRP"),
            Some(DAY),
            "an episode"
        );
        assert_eq!(
            goals.of(Some("Other"), "Possible.Agents.S01.720p-GRP"),
            None
        );
        assert_eq!(goals.of(None, "Possible.Agents.S01.720p-GRP"), None);
    }

    #[test]
    fn only_seed_time_past_the_goal_and_margin_counts() {
        let goal = Some(5 * DAY);
        assert_eq!(
            seeding(Some(12 * DAY), goal, 7 * DAY),
            Seeding::Met,
            "goal and margin seeded"
        );
        assert_eq!(
            seeding(Some(6 * DAY), goal, 7 * DAY),
            Seeding::Left(6 * DAY),
            "the goal met, not the margin"
        );
        assert_eq!(
            seeding(Some(5 * DAY), goal, Duration::ZERO),
            Seeding::Met,
            "exactly the goal with no margin"
        );
        assert_eq!(
            seeding(Some(HOUR), None, DAY),
            Seeding::NoGoal,
            "no goal set"
        );
        assert_eq!(
            seeding(None, goal, DAY),
            Seeding::NotReported,
            "no seed time"
        );
        assert!(
            Seeding::Met.done() && Seeding::Gone.done() && Seeding::NotTorrent.done(),
            "nothing left to seed"
        );
        assert!(
            !Seeding::NoGoal.done() && !Seeding::NotReported.done() && !Seeding::Left(HOUR).done(),
            "an unknown or short seed time waits"
        );
    }

    #[test]
    fn the_shortest_seed_time_leaves_out_gone_downloads() {
        let row = |seeded: Option<Duration>, seeding: Seeding| SeedRow {
            tracked_download_id: 1,
            download_client_id: 1,
            client_name: String::new(),
            download_id: String::new(),
            title: String::new(),
            episodes: Vec::new(),
            indexer: None,
            seeded,
            ratio: None,
            goal: None,
            seeding,
        };
        let seeds = SeasonSeeds {
            rows: vec![
                row(Some(9 * DAY), Seeding::NoGoal),
                row(Some(2 * DAY), Seeding::NoGoal),
                row(Some(HOUR), Seeding::Gone),
                row(None, Seeding::NotReported),
            ],
            problems: Vec::new(),
        };
        assert_eq!(seeds.shortest_seeded(), Some(2 * DAY), "{seeds:?}");
        assert!(!seeds.all_done(), "a download without a goal waits");
    }
}
