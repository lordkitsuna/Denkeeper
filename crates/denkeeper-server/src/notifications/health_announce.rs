//! Telling connections about health issues as they start and end
//! (upstream's `HealthCheckFailedEvent` and `HealthCheckRestoredEvent`).
//! Health is computed on request (D36); what was last announced is stored
//! (migration 29) so a change can be seen.

use std::collections::HashSet;

use denkeeper_db::connections::{self, AnnouncedIssue};
use denkeeper_db::health_dismissals::HealthDismissal;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_notifications::{Event, Notice, NoticeHealth};
use denkeeper_profiles::Library;

use crate::health::health_checks::{self, HealthIssue, IssueKind};
use crate::notifications::notice_builder;

/// Upstream's startup grace: issues found in the first 15 minutes are
/// recorded but not announced (a client may still be starting).
pub const GRACE_MINUTES: i64 = 15;

fn announced(issue: &HealthIssue) -> AnnouncedIssue {
    let resource = issue.resource();
    AnnouncedIssue {
        source: issue.source.to_owned(),
        kind: match issue.kind {
            IssueKind::Warning => "warning",
            IssueKind::Error => "error",
        }
        .to_owned(),
        message: issue.message.clone(),
        wiki_url: Some(resource.wiki_url),
    }
}

/// What changed since `previous`: issues of sources that weren't failing,
/// and previous issues whose source passes now. As upstream, a source that
/// keeps failing isn't announced again, even with a new message.
#[must_use]
pub fn changes(
    previous: &[AnnouncedIssue],
    current: &[AnnouncedIssue],
) -> (Vec<AnnouncedIssue>, Vec<AnnouncedIssue>) {
    let started = current
        .iter()
        .filter(|issue| !previous.iter().any(|old| old.source == issue.source))
        .cloned()
        .collect();
    let ended = previous
        .iter()
        .filter(|old| !current.iter().any(|issue| issue.source == old.source))
        .cloned()
        .collect();
    (started, ended)
}

fn notice(event: Event, issue: AnnouncedIssue) -> Notice {
    let mut notice = Notice::new(event);
    notice.health = Some(NoticeHealth {
        source: issue.source,
        kind: issue.kind,
        message: issue.message,
        wiki_url: issue.wiki_url,
    });
    notice
}

/// What the dismissals mean for one health run (D192).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct QuietSources {
    /// The checks with a current issue the user dismissed or snoozed, in
    /// any library's report: their starts and ends aren't announced.
    pub sources: HashSet<String>,
    /// Dismissals for good that match no current issue: the issue is
    /// gone, so they are to be deleted (snoozes run out on their own).
    pub stale_dismissals: Vec<i32>,
}

/// [`QuietSources`] of `dismissals` against each library's current
/// issues. A dismissal quiets its check only while the issue it hides is
/// reported (same library, check and
/// [`health_checks::dismissal_message`]), not for good.
#[must_use]
pub fn quiet_sources(
    dismissals: &[HealthDismissal],
    reports: &[(Library, &[HealthIssue])],
) -> QuietSources {
    let mut quiet = QuietSources::default();
    let mut matched: HashSet<i32> = HashSet::new();
    for (library, issues) in reports {
        for issue in *issues {
            for dismissal in dismissals {
                if health_checks::is_dismissed(std::slice::from_ref(dismissal), *library, issue) {
                    quiet.sources.insert(issue.source.to_owned());
                    matched.insert(dismissal.id);
                }
            }
        }
    }
    quiet.stale_dismissals = dismissals
        .iter()
        .filter(|dismissal| dismissal.until.is_none() && !matched.contains(&dismissal.id))
        .map(|dismissal| dismissal.id)
        .collect();
    quiet
}

/// Records `issues` as the current ones and, outside the grace period,
/// queues a notice for each that started or ended, except those of
/// `quiet` sources ([`QuietSources::sources`]: a check whose current
/// issue the user dismissed or snoozed, D190, D192). Returns how many
/// started and ended.
pub async fn announce(
    pool: &PgPool,
    issues: &[HealthIssue],
    in_grace: bool,
    quiet: &std::collections::HashSet<String>,
) -> Result<(usize, usize), sqlx::Error> {
    let current: Vec<AnnouncedIssue> = issues.iter().map(announced).collect();
    let mut transaction = pool.begin().await?;
    let previous = connections::announced_issues(&mut transaction).await?;
    let (started, ended) = changes(&previous, &current);
    let loud = |issue: &AnnouncedIssue| !quiet.contains(&issue.source);
    let started: Vec<_> = started.into_iter().filter(loud).collect();
    let ended: Vec<_> = ended.into_iter().filter(loud).collect();
    let counts = (started.len(), ended.len());
    if !in_grace {
        for issue in started {
            notice_builder::queue(&mut transaction, &notice(Event::HealthIssue, issue)).await?;
        }
        for issue in ended {
            notice_builder::queue(&mut transaction, &notice(Event::HealthRestored, issue)).await?;
        }
    }
    connections::set_announced_issues(&mut transaction, &current).await?;
    transaction.commit().await?;
    Ok(counts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(source: &str, message: &str) -> AnnouncedIssue {
        AnnouncedIssue {
            source: source.to_owned(),
            kind: "error".to_owned(),
            message: message.to_owned(),
            wiki_url: None,
        }
    }

    #[test]
    fn only_new_and_resolved_sources_count() {
        let previous = [
            issue("RootFolderCheck", "Missing root folder: /tv"),
            issue("IndexerStatusCheck", "x"),
        ];
        let current = [
            issue(
                "RootFolderCheck",
                "Multiple root folders are missing: /tv | /anime",
            ),
            issue(
                "DownloadClientCheck",
                "Unable to communicate with Transmission.",
            ),
        ];
        let (started, ended) = changes(&previous, &current);
        assert_eq!(started, [current[1].clone()]);
        assert_eq!(ended, [previous[1].clone()]);
    }

    #[test]
    fn only_current_dismissed_issues_are_quiet() {
        let current = |source: &'static str, message: &str| HealthIssue {
            source,
            kind: IssueKind::Warning,
            reason: "indexerStatusUnavailable",
            message: message.to_owned(),
            wiki_fragment: "",
            wiki_app: "sonarr",
        };
        let dismissal = |id, library: &str, source: &str, message: &str, snoozed: bool| {
            let until = snoozed.then(|| chrono::Utc::now() + chrono::Duration::days(1));
            HealthDismissal {
                id,
                library: library.to_owned(),
                source: source.to_owned(),
                message: message.to_owned(),
                until,
            }
        };
        let dismissals = [
            dismissal(
                1,
                "series",
                "IndexerStatusCheck",
                "Indexers unavailable due to failures: Jackett",
                false,
            ),
            dismissal(
                2,
                "series",
                "RootFolderCheck",
                "Missing root folder: /tv",
                false,
            ),
            dismissal(
                3,
                "movies",
                "RootFolderCheck",
                "Missing root folder: /movies",
                true,
            ),
            dismissal(
                4,
                "music",
                "IndexerStatusCheck",
                "Indexers unavailable due to failures: Jackett",
                false,
            ),
        ];
        let shows = [current(
            "IndexerStatusCheck",
            "Indexers unavailable due to failures: Jackett (HTTP 503: Service Unavailable)",
        )];
        let movies = [current("RootFolderCheck", "Missing root folder: /films")];
        let music: Vec<HealthIssue> = Vec::new();
        let quiet = quiet_sources(
            &dismissals,
            &[
                (Library::Series, shows.as_slice()),
                (Library::Movies, movies.as_slice()),
                (Library::Music, music.as_slice()),
            ],
        );
        assert_eq!(
            quiet.sources,
            HashSet::from(["IndexerStatusCheck".to_owned()]),
            "dismissed with another reason; the movies' root folder issue isn't the one snoozed"
        );
        assert_eq!(
            quiet.stale_dismissals,
            [2, 4],
            "for good and gone; the snooze stays"
        );
    }
}
