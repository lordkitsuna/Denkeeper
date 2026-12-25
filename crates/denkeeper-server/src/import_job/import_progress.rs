//! An import's progress as its run records it (D194, 22f): the stage,
//! what it's on, the report. Writing progress never fails an import: a
//! write that fails is logged and the import goes on.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use denkeeper_db::imports;
use denkeeper_db::sqlx::PgPool;

/// The least time between two writes of what a run is on: each write
/// refreshes open pages, and they refetch at most this often anyway.
const CURRENT_EVERY: Duration = Duration::from_secs(1);

/// Where an import reports its progress; [`ImportProgress::untracked`]
/// for one nobody watches (the command line, tests).
#[derive(Debug)]
pub struct ImportProgress {
    run: Option<(PgPool, i32)>,
    /// When the progress was made, for [`Self::last_written`].
    made: Instant,
    /// The last write, in milliseconds after `made`; [`NEVER`] before
    /// the first. Racing writers at worst both write.
    last_written: AtomicU64,
}

const NEVER: u64 = u64::MAX;

impl ImportProgress {
    #[must_use]
    pub fn untracked() -> Self {
        Self {
            run: None,
            made: Instant::now(),
            last_written: AtomicU64::new(NEVER),
        }
    }

    /// Starts a run for an import from `program` (`sonarr`, `radarr`,
    /// `lidarr`) of the database at `path`.
    ///
    /// # Errors
    /// The database's.
    pub async fn start(
        pool: &PgPool,
        program: &str,
        dry_run: bool,
        command_id: Option<i32>,
        path: &str,
    ) -> Result<Self, denkeeper_db::sqlx::Error> {
        let id = imports::start_run(pool, program, dry_run, command_id, path).await?;
        Ok(Self {
            run: Some((pool.clone(), id)),
            made: Instant::now(),
            last_written: AtomicU64::new(NEVER),
        })
    }

    /// The run's id; `None` when untracked.
    #[must_use]
    pub fn run_id(&self) -> Option<i32> {
        self.run.as_ref().map(|(_, id)| *id)
    }

    /// The import moved on to `stage` (`planning`, `settings`, `library`),
    /// now on `current`.
    pub async fn stage(&self, stage: &str, current: &str) {
        let Some((pool, id)) = &self.run else {
            return;
        };
        if let Err(error) = imports::set_stage(pool, *id, stage, Some(current)).await {
            tracing::warn!(%error, run = id, "import progress not recorded");
        }
        self.mark_written();
    }

    /// What the import is on now; written at most once a second.
    pub async fn current(&self, current: &str) {
        let Some((pool, id)) = &self.run else {
            return;
        };
        if !self.due() {
            return;
        }
        if let Err(error) = imports::set_current(pool, *id, current).await {
            tracing::warn!(%error, run = id, "import progress not recorded");
        }
    }

    /// The report so far.
    pub async fn report(&self, report: &str) {
        let Some((pool, id)) = &self.run else {
            return;
        };
        if let Err(error) = imports::set_report(pool, *id, report).await {
            tracing::warn!(%error, run = id, "import report not recorded");
        }
    }

    /// Ends the run: done with `report`, or failed with why.
    pub async fn finish(&self, failed: bool, report: &str) {
        let Some((pool, id)) = &self.run else {
            return;
        };
        if let Err(error) = imports::finish_run(pool, *id, failed, Some(report)).await {
            tracing::warn!(%error, run = id, "import's end not recorded");
        }
    }

    /// Whether a write of what it's on is due, marking it written.
    fn due(&self) -> bool {
        let now = self.now();
        let last = self.last_written.load(Ordering::Relaxed);
        if last != NEVER && now.saturating_sub(last) < millis(CURRENT_EVERY) {
            return false;
        }
        self.last_written.store(now, Ordering::Relaxed);
        true
    }

    fn mark_written(&self) {
        self.last_written.store(self.now(), Ordering::Relaxed);
    }

    /// Milliseconds since the progress was made.
    fn now(&self) -> u64 {
        millis(self.made.elapsed())
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(NEVER - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_its_on_is_written_at_most_once_a_second() {
        // Made a while ago, so a write 1.5 s back is after it.
        let progress = ImportProgress {
            made: Instant::now()
                .checked_sub(Duration::from_secs(10))
                .expect("the clock is past ten seconds"),
            ..ImportProgress::untracked()
        };
        assert!(progress.due(), "the first write is due");
        assert!(!progress.due(), "a second right after isn't");
        progress
            .last_written
            .store(progress.now().saturating_sub(1_500), Ordering::Relaxed);
        assert!(progress.due(), "one a second and a half later is");
    }
}
