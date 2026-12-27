//! What processing decisions does the same way for shows, movies and
//! music (upstream's `ProcessDownloadDecisions` and `PendingReleaseService`;
//! D38, D137, D177, D200): which decisions are tried and which are
//! rejected for good, the reason a release is held with (a `fallback`
//! behind another for the same episodes, movie or albums), what each grab
//! failure does to the run, and which held releases match a rejected one.
//! The order, the skip rules, the grab and each library's pending table
//! stay with each library.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use denkeeper_db::sqlx;
use denkeeper_indexers::{DownloadProtocol, ReleaseInfo};
use serde_json::Value;

use crate::search::grab::GrabError;
use crate::search::pending;

/// Held for the delay: only temporarily rejected.
const DELAY: &str = "delay";
/// Held as no client of its protocol took a release in this run.
pub(crate) const CLIENT_UNAVAILABLE: &str = "downloadClientUnavailable";
/// Held behind a release of the run grabbed or held for the same
/// episodes, movie or albums (upstream's `PreparePending`).
const FALLBACK: &str = "fallback";

/// A run's decisions, split as upstream's `ProcessDecisions` does.
#[derive(Debug)]
pub(crate) struct Split<D> {
    /// Approved or only temporarily rejected, with something to grab for:
    /// grabbed or held once sorted in the library's order.
    pub qualified: Vec<D>,
    /// Rejected for good: after an RSS sync, their held copies go
    /// (upstream's `RemoveRejected`).
    pub rejected: Vec<D>,
}

/// Splits `decisions`: one that `stands` (approved, or only temporarily
/// rejected) is qualified when it `has_target` (episodes; a movie; an
/// artist and albums) and left out otherwise; one that doesn't stand is
/// rejected. The order within each is kept.
#[must_use]
pub(crate) fn split_decisions<D>(
    decisions: Vec<D>,
    stands: impl Fn(&D) -> bool,
    has_target: impl Fn(&D) -> bool,
) -> Split<D> {
    let mut split = Split {
        qualified: Vec::new(),
        rejected: Vec::new(),
    };
    for decision in decisions {
        if !stands(&decision) {
            split.rejected.push(decision);
        } else if has_target(&decision) {
            split.qualified.push(decision);
        }
    }
    split
}

/// The releases a run holds, each with its reason in the order held, and
/// the protocols a client of failed in it.
pub(crate) struct Holds<D> {
    held: Vec<(D, &'static str)>,
    failed_protocols: Vec<DownloadProtocol>,
    /// What a decision is for, by id: its episodes, its movie or its
    /// albums.
    targets: fn(&D) -> &[i32],
}

impl<D> Holds<D> {
    pub(crate) fn new(targets: fn(&D) -> &[i32]) -> Self {
        Self {
            held: Vec::new(),
            failed_protocols: Vec::new(),
            targets,
        }
    }

    /// Why a release is held instead of grabbed: `delay` when it is only
    /// `temporarily_rejected`, `downloadClientUnavailable` once a client of
    /// its `protocol` failed in this run; `None` when it is grabbed.
    #[must_use]
    pub(crate) fn hold_reason(
        &self,
        temporarily_rejected: bool,
        protocol: DownloadProtocol,
    ) -> Option<&'static str> {
        if temporarily_rejected {
            Some(DELAY)
        } else if self.failed_protocols.contains(&protocol) {
            Some(CLIENT_UNAVAILABLE)
        } else {
            None
        }
    }

    /// A client of `protocol` failed: the run's later releases of it are
    /// held.
    pub(crate) fn protocol_failed(&mut self, protocol: DownloadProtocol) {
        self.failed_protocols.push(protocol);
    }

    /// Holds `decision` for `reason`, or as a `fallback` when one of its
    /// targets was taken in this run (`taken`: grabbed, or planned in a
    /// dry run) or is a target of a release held before it (upstream's
    /// `PreparePending`).
    pub(crate) fn hold(&mut self, decision: D, reason: &'static str, taken: &HashSet<i32>) {
        let targets_of = self.targets;
        let targets = targets_of(&decision);
        let in_taken = targets.iter().any(|id| taken.contains(id));
        let in_held = self
            .held
            .iter()
            .any(|(other, _)| targets_of(other).iter().any(|id| targets.contains(id)));
        let reason = if in_taken || in_held {
            FALLBACK
        } else {
            reason
        };
        self.held.push((decision, reason));
    }

    /// The releases held, with their reasons, in the order held.
    #[must_use]
    pub(crate) fn into_held(self) -> Vec<(D, &'static str)> {
        self.held
    }
}

/// What a grab's result means for the run (upstream's `ProcessDecisions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GrabOutcome {
    /// Sent to a client: its targets are taken.
    Grabbed,
    /// Dry run (D178): taken for this pass but not counted; held releases
    /// stay.
    Planned,
    /// The indexer no longer has it (404 or 410): failed, and rejected for
    /// good, so after an RSS sync its held copy goes.
    Gone,
    /// Upstream's `Skipped`: fetching it failed otherwise. Failed, neither
    /// held nor rejected, so a held copy stays for the next pass.
    Skipped,
    /// No client took it: failed and held as `downloadClientUnavailable`,
    /// and the run's later releases of its protocol are held too.
    ClientFailed,
}

/// The warning for a release the indexer no longer has, as the shows and
/// the movies word it.
pub(crate) const RELEASE_GONE: &str = "release not available";

/// Reads a grab's `result` for the run, and warns of a failure with the
/// release's `title`. `gone` is the warning for a release the indexer no
/// longer has: [`RELEASE_GONE`] for shows and movies, music its own
/// words (they differ, D200 keeps each library's).
///
/// # Errors
/// The database error the grab ended with.
pub(crate) fn grab_outcome<T>(
    result: Result<T, GrabError>,
    title: &str,
    gone: &str,
) -> Result<GrabOutcome, sqlx::Error> {
    match result {
        Ok(_) => Ok(GrabOutcome::Grabbed),
        Err(GrabError::Gone(message)) => {
            tracing::warn!(%title, %message, "{gone}");
            Ok(GrabOutcome::Gone)
        }
        Err(GrabError::Release(message)) => {
            tracing::warn!(%title, %message, "couldn't get the release from the indexer");
            Ok(GrabOutcome::Skipped)
        }
        Err(GrabError::Client(message)) => {
            tracing::warn!(%title, %message, "no download client took the release");
            Ok(GrabOutcome::ClientFailed)
        }
        Err(GrabError::Planned) => Ok(GrabOutcome::Planned),
        Err(GrabError::Database(error)) => Err(error),
    }
}

/// The release stored with a held row: [`pending::release_json`], with the
/// indexer's name kept for a pushed release of no known indexer (D76).
#[must_use]
pub(crate) fn stored_release(release: &ReleaseInfo, indexer: &str) -> Value {
    let mut stored = pending::release_json(release);
    stored["indexer"] = Value::from(indexer);
    stored
}

/// The indexer a release is held with: none for a pushed release of no
/// known indexer (id 0), which [`HeldKey::from_held`] reads back as 0.
#[must_use]
pub(crate) fn held_indexer_id(indexer_id: i32) -> Option<i32> {
    (indexer_id > 0).then_some(indexer_id)
}

/// What upstream's `MatchingReleasePredicate` compares a held release and
/// a judged one by: title, publish date and indexer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HeldKey<'a> {
    pub title: &'a str,
    pub publish_date: DateTime<Utc>,
    /// 0 for a pushed release of no known indexer.
    pub indexer_id: i32,
}

impl<'a> HeldKey<'a> {
    /// A held row's key; one held with no indexer is of indexer 0.
    #[must_use]
    pub(crate) fn from_held(
        title: &'a str,
        publish_date: DateTime<Utc>,
        indexer_id: Option<i32>,
    ) -> Self {
        Self {
            title,
            publish_date,
            indexer_id: indexer_id.unwrap_or(0),
        }
    }

    /// A judged release's key, of the indexer it came from.
    #[must_use]
    pub(crate) fn from_release(release: &'a ReleaseInfo, indexer_id: i32) -> Self {
        Self {
            title: &release.title,
            publish_date: release.publish_date,
            indexer_id,
        }
    }

    /// Whether both name the same release; the dates compare to the
    /// microsecond ([`pending::same_publish_date`]).
    #[must_use]
    pub(crate) fn matches(&self, other: &HeldKey<'_>) -> bool {
        self.title == other.title
            && pending::same_publish_date(self.publish_date, other.publish_date)
            && self.indexer_id == other.indexer_id
    }
}

/// Upstream's `RemoveRejected` test: the ids (`id`) of the `held` releases
/// whose `key` matches one of `rejected`, in `held`'s order.
#[must_use]
pub(crate) fn rejected_ids<P>(
    held: &[P],
    rejected: &[HeldKey<'_>],
    id: impl Fn(&P) -> i32,
    key: impl Fn(&P) -> HeldKey<'_>,
) -> Vec<i32> {
    held.iter()
        .filter(|&row| {
            let held_key = key(row);
            rejected.iter().any(|judged| held_key.matches(judged))
        })
        .map(id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_indexers::IndexerFlags;

    /// A decision for these targets, standing or not.
    #[derive(Debug)]
    struct Toy {
        name: &'static str,
        stands: bool,
        targets: Vec<i32>,
    }

    fn toy(name: &'static str, stands: bool, targets: &[i32]) -> Toy {
        Toy {
            name,
            stands,
            targets: targets.to_vec(),
        }
    }

    fn toy_targets(toy: &Toy) -> &[i32] {
        &toy.targets
    }

    fn names(held: &[(Toy, &'static str)]) -> Vec<(&'static str, &'static str)> {
        held.iter()
            .map(|(toy, reason)| (toy.name, *reason))
            .collect()
    }

    #[test]
    fn standing_decisions_with_targets_are_tried_and_the_rest_rejected() {
        let split = split_decisions(
            vec![
                toy("a", true, &[1]),
                toy("b", false, &[2]),
                toy("c", true, &[]),
                toy("d", false, &[]),
                toy("e", true, &[3]),
            ],
            |toy| toy.stands,
            |toy| !toy.targets.is_empty(),
        );
        let qualified: Vec<&str> = split.qualified.iter().map(|toy| toy.name).collect();
        let rejected: Vec<&str> = split.rejected.iter().map(|toy| toy.name).collect();
        assert_eq!(qualified, ["a", "e"], "standing, with targets, in order");
        assert_eq!(
            rejected,
            ["b", "d"],
            "rejected for good, targets or not; a standing one without is left out"
        );
    }

    #[test]
    fn the_delay_comes_before_a_failed_protocol() {
        let mut holds: Holds<Toy> = Holds::new(toy_targets);
        assert_eq!(
            holds.hold_reason(false, DownloadProtocol::Usenet),
            None,
            "nothing failed: grabbed"
        );
        assert_eq!(
            holds.hold_reason(true, DownloadProtocol::Usenet),
            Some("delay"),
            "temporarily rejected: held for the delay"
        );
        holds.protocol_failed(DownloadProtocol::Usenet);
        assert_eq!(
            holds.hold_reason(false, DownloadProtocol::Usenet),
            Some("downloadClientUnavailable"),
            "its protocol's client failed"
        );
        assert_eq!(
            holds.hold_reason(false, DownloadProtocol::Torrent),
            None,
            "another protocol still goes"
        );
        assert_eq!(
            holds.hold_reason(true, DownloadProtocol::Usenet),
            Some("delay"),
            "the delay is read first"
        );
    }

    #[test]
    fn a_later_hold_for_the_same_targets_is_a_fallback() {
        let mut holds: Holds<Toy> = Holds::new(toy_targets);
        let taken = HashSet::from([9]);
        holds.hold(toy("first", true, &[1, 2]), DELAY, &taken);
        holds.hold(toy("overlaps", true, &[2, 3]), DELAY, &taken);
        holds.hold(toy("apart", true, &[4]), CLIENT_UNAVAILABLE, &taken);
        holds.hold(toy("grabbed", true, &[9]), CLIENT_UNAVAILABLE, &taken);
        assert_eq!(
            names(&holds.into_held()),
            [
                ("first", "delay"),
                ("overlaps", "fallback"),
                ("apart", "downloadClientUnavailable"),
                ("grabbed", "fallback"),
            ],
            "upstream's PreparePending"
        );
    }

    #[test]
    fn grab_results_map_to_what_the_run_does() {
        let outcome = |result: Result<(), GrabError>| {
            grab_outcome(result, "Show.S01E01", RELEASE_GONE).expect("not a database error")
        };
        assert_eq!(outcome(Ok(())), GrabOutcome::Grabbed, "sent");
        assert_eq!(
            outcome(Err(GrabError::Gone("410".to_owned()))),
            GrabOutcome::Gone,
            "the indexer no longer has it"
        );
        assert_eq!(
            outcome(Err(GrabError::Release("timeout".to_owned()))),
            GrabOutcome::Skipped,
            "fetching it failed otherwise"
        );
        assert_eq!(
            outcome(Err(GrabError::Client("refused".to_owned()))),
            GrabOutcome::ClientFailed,
            "no client took it"
        );
        assert_eq!(
            outcome(Err(GrabError::Planned)),
            GrabOutcome::Planned,
            "dry run"
        );
        assert!(
            grab_outcome::<()>(
                Err(GrabError::Database(sqlx::Error::RowNotFound)),
                "Show.S01E01",
                RELEASE_GONE,
            )
            .is_err(),
            "a database error ends the run"
        );
    }

    fn release(title: &str, publish_date: &str) -> ReleaseInfo {
        ReleaseInfo {
            guid: "g".to_owned(),
            title: title.to_owned(),
            size: 1 << 30,
            download_url: None,
            info_url: None,
            comment_url: None,
            publish_date: publish_date.parse().unwrap(),
            languages: Vec::new(),
            tvdb_id: 0,
            tvrage_id: 0,
            tmdb_id: 0,
            movie_languages: Vec::new(),
            imdb_id: None,
            indexer_flags: IndexerFlags(0),
            protocol: DownloadProtocol::Usenet,
            info_hash: None,
            magnet_url: None,
            seeders: None,
            peers: None,
        }
    }

    #[test]
    fn held_and_judged_releases_match_by_title_date_and_indexer() {
        let stored: DateTime<Utc> = "2026-12-27T07:36:09.825400Z".parse().unwrap();
        let judged = release("Show.S01E01.1080p-GRP", "2026-12-27T07:36:09.825400020Z");
        let held = HeldKey::from_held("Show.S01E01.1080p-GRP", stored, Some(3));
        assert!(
            held.matches(&HeldKey::from_release(&judged, 3)),
            "the same release, to the microsecond"
        );
        assert!(
            !held.matches(&HeldKey::from_release(&judged, 4)),
            "another indexer's"
        );
        let other = release("Show.S01E02.1080p-GRP", "2026-12-27T07:36:09.825400Z");
        assert!(
            !held.matches(&HeldKey::from_release(&other, 3)),
            "another title"
        );
        let pushed = HeldKey::from_held("Show.S01E01.1080p-GRP", stored, None);
        assert!(
            pushed.matches(&HeldKey::from_release(&judged, 0)),
            "held with no indexer: a push of no known indexer"
        );
        assert!(
            held_indexer_id(0).is_none(),
            "a push is held with no indexer"
        );
        assert_eq!(held_indexer_id(3), Some(3), "an indexer's is held with it");
    }

    #[test]
    fn only_held_releases_matching_a_rejection_are_dropped() {
        let at: DateTime<Utc> = "2026-12-08T10:00:00Z".parse().unwrap();
        let held = [(1, "A", Some(1)), (2, "B", Some(1)), (3, "A", None)];
        let rejected_release = release("A", "2026-12-08T10:00:00Z");
        let rejected = [HeldKey::from_release(&rejected_release, 1)];
        let ids = rejected_ids(
            &held,
            &rejected,
            |row| row.0,
            |row| HeldKey::from_held(row.1, at, row.2),
        );
        assert_eq!(ids, [1], "title and indexer both match only the first");
        assert!(
            rejected_ids(
                &held,
                &[],
                |row| row.0,
                |row| HeldKey::from_held(row.1, at, row.2)
            )
            .is_empty(),
            "nothing rejected, nothing dropped"
        );
    }

    #[test]
    fn a_stored_release_keeps_its_indexers_name() {
        let stored = stored_release(&release("A", "2026-12-08T10:00:00Z"), "Pushed");
        assert_eq!(stored["indexer"], "Pushed", "kept for a push");
        assert_eq!(stored["title"], "A", "the release itself");
    }
}
