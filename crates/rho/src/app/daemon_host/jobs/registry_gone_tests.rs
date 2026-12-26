use std::{path::PathBuf, sync::Arc, time::Duration};

use futures_util::FutureExt as _;
use pretty_assertions::assert_eq;
use rho_sdk::SessionId;
use tempfile::TempDir;

use crate::app::daemon_host::jobs::{
    JobEvent, JobId, JobRecord, JobRegistry, JobState, JobStore, Keeping, Presence, StoreGate,
    TurnEnd,
};

/// Bounds a wait that fails the test; never the way a test syncs.
const TEST_BUDGET: Duration = Duration::from_secs(10);

/// A daemon's jobs with the one of `session`, whose turn ended with text on
/// its way to disk before it recorded that end.
struct Fixture {
    home: TempDir,
    gate: Arc<StoreGate>,
    registry: Arc<JobRegistry>,
    session: SessionId,
    job: JobId,
}

impl Fixture {
    async fn new() -> Self {
        let home = TempDir::new().unwrap();
        let (gate, store) = StoreGate::before(JobStore::open(home.path()).unwrap());
        let registry = Arc::new(JobRegistry::open(store));
        let session = SessionId::new();
        let record = JobRecord {
            title: Some("needle".into()),
            state: JobState::Running,
            ..JobRecord::new_session(JobId::generate(), PathBuf::from("/work"), session.clone())
        };
        let job = record.id.clone();
        registry.register(record).unwrap();
        let end = TurnEnd::Failed("needle".into());
        registry.end_ahead(&job, &end, /*ending*/ None).await;
        Self {
            home,
            gate,
            registry,
            session,
            job,
        }
    }

    /// The job as its file has it, and whether that holds text.
    fn on_disk(&self) -> Option<(Presence, bool)> {
        let store = JobStore::open(self.home.path()).unwrap();
        let record = store.load().unwrap().pop()?;
        let text = serde_json::to_string(&record).unwrap();
        Some((record.presence, text.contains("needle")))
    }

    async fn forget(&self) -> bool {
        self.registry.forget_session(&self.session).await.is_ok()
    }

    /// The turn records its end, text and all, only now: a job in a turn is
    /// never hidden.
    async fn end_late(&self) {
        let end = JobEvent::TurnEnded(TurnEnd::Failed("needle".into()));
        self.registry.record(&self.job, end).unwrap();
        self.registry.flush().await;
    }

    /// Whether the daemon still has the job, and shows it.
    fn known(&self) -> (bool, bool) {
        let known = self.registry.get(&self.job).is_some();
        (known, !self.registry.listed().is_empty())
    }
}

// Covers: a deleted session's job whose file can't be removed stays, hidden,
// and its file loses the text, whatever is recorded on the job later; the
// delete says so only if text stays on disk, and the next try removes it.
// Owner: daemon job registry.
#[tokio::test]
async fn a_job_whose_file_stays_loses_its_text() {
    let once = Fixture::new().await;
    once.gate.fail_once();
    let forgotten = once.forget().await;
    assert_eq!(
        (forgotten, once.on_disk()),
        (true, Some((Presence::Deleted, false)))
    );
    once.end_late().await;
    once.registry.set_title(&once.job, "needle");
    once.registry.flush().await;
    assert_eq!(
        (once.known(), once.on_disk()),
        ((true, false), Some((Presence::Deleted, false)))
    );
    assert_eq!(
        (once.forget().await, once.known(), once.on_disk()),
        (true, (false, false), None)
    );

    let broken = Fixture::new().await;
    broken.gate.fail();
    let forgotten = broken.forget().await;
    broken.end_late().await;
    assert_eq!(
        (forgotten, broken.known(), broken.on_disk()),
        (false, (true, false), Some((Presence::There, true)))
    );
    broken.gate.mend();
    assert_eq!(
        (broken.forget().await, broken.known(), broken.on_disk()),
        (true, (false, false), None)
    );
}

// Covers: a change recorded while the file of a deleted session's job is
// being removed takes the removal's place, so the file stays though the
// delete says it is gone; a session opened again meanwhile loses its job.
// Owner: daemon job registry.
#[tokio::test]
async fn only_a_reopen_stops_a_removal() {
    for reopened in [false, true] {
        let fixture = Fixture::new().await;
        // The disk holds the write before the removal, which stays queued.
        let hanging = fixture.gate.hang(None);
        fixture.registry.set_title(&fixture.job, "needle 2");
        fixture.gate.reached_by(&fixture.job).await;
        let mut forgotten = Box::pin(fixture.registry.forget_session(&fixture.session));
        assert!(forgotten.as_mut().now_or_never().is_none());
        if reopened {
            fixture.registry.reopened(&fixture.session);
        } else {
            fixture.registry.set_title(&fixture.job, "needle");
        }
        drop(hanging);

        forgotten.await.unwrap();

        fixture.registry.flush().await;
        let kept = reopened.then_some((Presence::There, false));
        assert_eq!(
            (fixture.known(), fixture.on_disk()),
            ((reopened, reopened), kept)
        );
    }
}

// Covers: a delete whose caller went away leaves the job hidden for good and
// its text on disk once the removal it queued fails; clearing the text
// meanwhile says it is gone while that removal may still fail.
// Owner: daemon job registry.
#[tokio::test]
async fn a_removal_nobody_waits_for_still_ends() {
    for clears_meanwhile in [false, true] {
        let fixture = Fixture::new().await;
        let hanging = fixture.gate.hang(None);
        let mut forgotten = Box::pin(fixture.registry.forget_session(&fixture.session));
        assert!(forgotten.as_mut().now_or_never().is_none());
        drop(forgotten);
        fixture.gate.reached_by(&fixture.job).await;
        fixture.gate.fail();
        // The removal failed, which its task has yet to see.
        fixture.registry.store.flush_blocking();
        let cleared = clears_meanwhile.then(|| fixture.registry.clear_text_of(&fixture.session));
        let cleared = match cleared {
            Some(cleared) => Some(cleared.await.is_ok()),
            None => None,
        };
        let keeping = || fixture.registry.get(&fixture.job).unwrap().keeping;
        tokio::time::timeout(TEST_BUDGET, async {
            while keeping() == Keeping::Removing {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the removal ends without its caller");
        fixture.end_late().await;
        assert_eq!(
            (cleared, fixture.known()),
            (clears_meanwhile.then_some(false), (true, false))
        );
        fixture.gate.mend();
        fixture.registry.set_title(&fixture.job, "needle");
        fixture.registry.flush().await;
        assert_eq!(fixture.on_disk(), Some((Presence::Deleted, false)));
        drop(hanging);
    }
}

// Covers: a session refused once it had opened, or a worktree deleted after
// its session, is answered while the job's file is still there, so a daemon
// killed right after lists the job again.
// Owner: daemon job registry.
#[tokio::test]
async fn forgetting_a_job_whose_worktree_went_waits_for_its_file() {
    let fixture = Fixture::new().await;
    // Kept as deleted, as one with a worktree is.
    fixture.gate.fail_once();
    assert!(fixture.forget().await);
    let hanging = fixture.gate.hang(None);

    let mut forgotten = Box::pin(fixture.registry.forget_without_worktree(&fixture.job));

    let answered = forgotten.as_mut().now_or_never().is_some();
    assert_eq!((answered, fixture.known()), (false, (false, false)));
    drop(hanging);
    forgotten.await;
    assert_eq!(fixture.on_disk(), None);
}
