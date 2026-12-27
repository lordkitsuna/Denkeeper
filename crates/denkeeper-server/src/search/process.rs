//! Upstream's `ProcessDownloadDecisions`: grab the approved releases, best
//! first, one per episode; hold the ones a delay profile keeps back, and
//! those no client took, as pending releases (D38). A season search ranks
//! the releases covering the season first (D195).

use std::collections::{HashMap, HashSet};

use chrono::Utc;
use denkeeper_db::sqlx::PgPool;

use crate::search::grab::{GrabRequest, RECENT_EPISODE_WINDOW, ReleaseSource, grab};
use crate::search::held_common::{self, GrabOutcome, Holds, Split};
use crate::search::pending;
use crate::search::release_search::{DecisionOrder, ReleaseDecision, prioritize};
use crate::search::series_judge::SeriesJudge;

/// What a run grabbed.
#[derive(Debug, Default)]
pub struct Processed {
    /// Episode ids grabbed, all releases together.
    pub grabbed_episodes: HashSet<i32>,
    pub grabbed: usize,
    /// Approved but not grabbed: a client failed, or the release was gone
    /// or couldn't be fetched.
    pub failed: usize,
    /// Held as pending releases (delayed, or no client took them).
    pub pending: usize,
    /// The releases grabbed (guids), which the series' versions then
    /// leave alone (D186).
    pub grabbed_guids: HashSet<String>,
    /// Episodes a season-covering release held for the delay covers: a
    /// later step of the same season search leaves them to it (D195).
    pub held_pack_episodes: HashSet<i32>,
}

/// What the loop does with a decision before any grab is tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// An episode is already taken in this run or an earlier step of the
    /// search; in a season search, also a single whose episodes a held
    /// pack covers (D195).
    Skip,
    /// Held for this reason: temporarily rejected (the delay), or a client
    /// of its protocol already failed in this run.
    Hold(&'static str),
    Grab,
}

/// What a run has taken and held so far.
struct Run<'a> {
    order: DecisionOrder,
    /// Episodes an earlier step of the same search took or holds a pack
    /// for.
    already_grabbed: &'a HashSet<i32>,
    grabbed_episodes: HashSet<i32>,
    holds: Holds<ReleaseDecision>,
    /// Episodes of season-covering releases held for the delay (D195).
    held_pack_episodes: HashSet<i32>,
}

/// A decision's targets for the `fallback` rule: its episodes.
fn episodes_of(decision: &ReleaseDecision) -> &[i32] {
    &decision.episode_ids
}

impl<'a> Run<'a> {
    fn new(order: DecisionOrder, already_grabbed: &'a HashSet<i32>) -> Self {
        Self {
            order,
            already_grabbed,
            grabbed_episodes: HashSet::new(),
            holds: Holds::new(episodes_of),
            held_pack_episodes: HashSet::new(),
        }
    }

    fn step(&self, decision: &ReleaseDecision) -> Step {
        let taken = |ids: &HashSet<i32>| decision.episode_ids.iter().any(|id| ids.contains(id));
        if taken(&self.grabbed_episodes) || taken(self.already_grabbed) {
            return Step::Skip;
        }
        // D195: a pack the delay holds still covers its episodes in a
        // season search; the singles it covers wait with it, neither
        // grabbed nor held (held, they would win again once the delay
        // ends, as pending releases are judged in upstream's order).
        if self.order == DecisionOrder::SeasonPacksFirst
            && !decision.covers_season()
            && taken(&self.held_pack_episodes)
        {
            return Step::Skip;
        }
        match self
            .holds
            .hold_reason(decision.temporarily_rejected(), decision.release.protocol)
        {
            Some(reason) => Step::Hold(reason),
            None => Step::Grab,
        }
    }

    /// Holds `decision` for `reason`, or as a `fallback` when something
    /// in this run already took or holds one of its episodes (upstream's
    /// `PreparePending`).
    fn hold(&mut self, decision: ReleaseDecision, reason: &'static str) {
        if decision.temporarily_rejected() && decision.covers_season() {
            self.held_pack_episodes
                .extend(decision.episode_ids.iter().copied());
        }
        self.holds.hold(decision, reason, &self.grabbed_episodes);
    }

    fn took(&mut self, decision: &ReleaseDecision) {
        self.grabbed_episodes
            .extend(decision.episode_ids.iter().copied());
    }
}

/// Grabs the approved decisions in upstream's order (a season search's
/// `order` puts the releases covering the season first, D195), skipping
/// a release whose episodes an earlier one in this run (or
/// `already_grabbed`, from an earlier step of the same search) took, and
/// holding the rest of a protocol once a client of it failed. Temporarily
/// rejected releases (the delay) are held; the first for its episodes as
/// `delay`, later ones as `fallback`. In a season search a single whose
/// episodes a held pack covers is neither grabbed nor held. After an RSS
/// sync, held releases now rejected go, as do those the indexer no longer
/// has (404 or 410); one that couldn't be fetched otherwise stays held.
/// `download_client_id` sends grabs to that client (a pushed release's
/// choice); `None` picks one as usual.
///
/// # Errors
/// A database error while recording a grab or holding a release.
pub async fn process_decisions(
    pool: &PgPool,
    decisions: Vec<ReleaseDecision>,
    judges: &HashMap<i32, &SeriesJudge>,
    source: ReleaseSource,
    order: DecisionOrder,
    already_grabbed: &HashSet<i32>,
    download_client_id: Option<i32>,
) -> Result<Processed, denkeeper_db::sqlx::Error> {
    let Split {
        mut qualified,
        mut rejected,
    } = held_common::split_decisions(
        decisions,
        |decision| decision.approved() || decision.temporarily_rejected(),
        |decision| !decision.episode_ids.is_empty(),
    );
    prioritize(&mut qualified, order);
    let mut processed = Processed::default();
    let mut run = Run::new(order, already_grabbed);
    for decision in qualified {
        let (Some(series_id), Some(judge)) = (
            decision.series_id,
            decision.series_id.and_then(|id| judges.get(&id)),
        ) else {
            continue;
        };
        match run.step(&decision) {
            Step::Skip => continue,
            Step::Hold(reason) => {
                run.hold(decision, reason);
                continue;
            }
            Step::Grab => {}
        }
        let protocol = decision.release.protocol;
        let two_weeks_ago = Utc::now() - RECENT_EPISODE_WINDOW;
        let recent = decision.episode_ids.iter().any(|id| {
            judge
                .episodes
                .get(id)
                .and_then(denkeeper_db::library::EpisodeView::aired_at)
                .is_some_and(|aired| aired >= two_weeks_ago)
        });
        let episode_ids = decision.episode_ids.clone();
        let title = decision.release.title.clone();
        let quality = decision.parsed.as_ref().map(|parsed| parsed.quality);
        let request = GrabRequest {
            decision: decision.clone(),
            series_id,
            episode_ids: episode_ids.clone(),
            declared: false,
            download_client_id,
            series_tags: judge.info.tags.clone(),
            recent,
            source,
            version_id: None,
        };
        let result = grab(pool, &request).await;
        match held_common::grab_outcome(result, &title, held_common::RELEASE_GONE)? {
            GrabOutcome::Grabbed => {
                processed.grabbed += 1;
                processed
                    .grabbed_guids
                    .insert(decision.release.guid.clone());
                if let Some(quality) = quality {
                    pending::drop_grabbed(pool, judge, &episode_ids, &quality).await?;
                }
                run.took(&decision);
            }
            GrabOutcome::Planned => run.took(&decision),
            GrabOutcome::Gone => {
                processed.failed += 1;
                rejected.push(decision);
            }
            GrabOutcome::Skipped => processed.failed += 1,
            GrabOutcome::ClientFailed => {
                run.holds.protocol_failed(protocol);
                processed.failed += 1;
                run.hold(decision, held_common::CLIENT_UNAVAILABLE);
            }
        }
    }
    processed.grabbed_episodes = run.grabbed_episodes;
    processed.held_pack_episodes = run.held_pack_episodes;
    let held = run.holds.into_held();
    for (decision, reason) in &held {
        pending::hold(pool, decision, reason).await?;
    }
    processed.pending = held.len();
    if source == ReleaseSource::Rss {
        pending::drop_rejected(pool, &rejected).await?;
    }
    Ok(processed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::release_search::Rejection;

    /// What `process_decisions` does with `decisions` when every grab
    /// succeeds: the guids grabbed, and those held with their reason.
    fn simulate(
        mut decisions: Vec<ReleaseDecision>,
        order: DecisionOrder,
        already_grabbed: &HashSet<i32>,
    ) -> (Vec<String>, Vec<(String, &'static str)>) {
        prioritize(&mut decisions, order);
        let mut run = Run::new(order, already_grabbed);
        let mut grabbed: Vec<String> = Vec::new();
        for decision in decisions {
            match run.step(&decision) {
                Step::Skip => {}
                Step::Hold(reason) => run.hold(decision, reason),
                Step::Grab => {
                    grabbed.push(guid(&decision));
                    run.took(&decision);
                }
            }
        }
        let mut held = Vec::new();
        for (decision, reason) in &run.holds.into_held() {
            held.push((guid(decision), *reason));
        }
        (grabbed, held)
    }

    fn guid(decision: &ReleaseDecision) -> String {
        decision.release.guid.clone()
    }

    /// Episode 1 alone, of a better quality and a higher score than the
    /// pack.
    fn single() -> ReleaseDecision {
        ReleaseDecision::for_test("single", "[Grp] Show - 01 [1080p]", &[1], 5, 100, false)
    }

    fn pack() -> ReleaseDecision {
        let season: Vec<i32> = (1..=12).collect();
        ReleaseDecision::for_test("pack", "[Grp] Show (01-12) [720p]", &season, 3, 0, true)
    }

    fn delayed(mut decision: ReleaseDecision) -> ReleaseDecision {
        decision.rejections.push(Rejection {
            reason: "minimumAgeDelay",
            message: "Waiting for better quality release".to_owned(),
            temporary: true,
        });
        decision
    }

    #[test]
    fn a_season_search_grabs_the_pack_and_not_the_better_lone_episode() {
        let (grabbed, held) = simulate(
            vec![single(), pack()],
            DecisionOrder::SeasonPacksFirst,
            &HashSet::new(),
        );
        assert_eq!(grabbed, ["pack"], "the pack covers the season (D195)");
        assert!(held.is_empty(), "the lone episode isn't held: {held:?}");
    }

    #[test]
    fn rss_and_episode_searches_keep_upstreams_order() {
        let (grabbed, held) = simulate(
            vec![pack(), single()],
            DecisionOrder::Upstream,
            &HashSet::new(),
        );
        assert_eq!(grabbed, ["single"], "upstream: quality and score first");
        assert!(
            held.is_empty(),
            "the pack overlaps the grab and is skipped: {held:?}"
        );
    }

    #[test]
    fn a_delayed_pack_keeps_the_singles_it_covers_back() {
        let thirteen =
            ReleaseDecision::for_test("thirteen", "[Grp] Show - 13 [1080p]", &[13], 5, 0, false);
        let (grabbed, held) = simulate(
            vec![single(), delayed(pack()), thirteen.clone()],
            DecisionOrder::SeasonPacksFirst,
            &HashSet::new(),
        );
        assert_eq!(
            grabbed,
            ["thirteen"],
            "only the episode the pack doesn't hold is grabbed"
        );
        assert_eq!(
            held,
            [("pack".to_owned(), "delay")],
            "the lone first episode is neither grabbed nor held"
        );
        let (grabbed, _) = simulate(
            vec![single(), delayed(pack()), thirteen],
            DecisionOrder::Upstream,
            &HashSet::new(),
        );
        assert_eq!(
            grabbed,
            ["single", "thirteen"],
            "upstream grabs what isn't held back"
        );
    }

    #[test]
    fn a_later_step_leaves_what_an_earlier_one_covers() {
        let covered: HashSet<i32> = (1..=12).collect();
        let (grabbed, held) = simulate(vec![single()], DecisionOrder::SeasonPacksFirst, &covered);
        assert!(
            grabbed.is_empty() && held.is_empty(),
            "a pack of the first step covers episode 1: {grabbed:?} {held:?}"
        );
    }
}
