use std::{sync::Arc, time::Duration};

use futures_util::poll;
use pretty_assertions::assert_eq;
use rho_sdk::SessionId;
use tempfile::TempDir;
use tokio::{
    sync::{mpsc, Mutex, Notify},
    time::timeout,
};

use crate::app::pull_requests::{
    checkout::{Checkout, Worktree},
    inbox::PullRequestInbox,
    model::{BranchId, Budget, CheckStatus, Head, PrId},
    poller::BUDGET_FLOOR,
    record::LinkOrigin,
    service::{PullRequests, ShowRead, ShowTarget},
    test_forge::ScriptedForge,
};

const NOW: u64 = 1_700_000_000_000;
const TICK: u64 = NOW + 60_000;
/// How long a test waits for what must come.
const TRIPWIRE: Duration = Duration::from_secs(10);

struct Fixture {
    dir: TempDir,
    forge: Arc<ScriptedForge>,
    started: Mutex<mpsc::UnboundedReceiver<Vec<String>>>,
    service: PullRequests,
}

impl Fixture {
    fn new(silent: &[u32]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let forge = ScriptedForge::new();
        forge.silence(silent);
        let started = forge.step();
        let service = PullRequests::open(dir.path(), forge.clone());
        Self {
            dir,
            forge,
            started: Mutex::new(started),
            service,
        }
    }

    fn inbox(&self, session: &SessionId) -> PullRequestInbox {
        self.service.inbox(session, self.dir.path())
    }

    async fn link(&self, inbox: &PullRequestInbox, target: &str) {
        self.forge.set_open(target, &[], &[]);
        let linked = inbox.link(target, LinkOrigin::Agent, NOW).await;
        assert!(linked.unwrap().new);
    }

    /// A session watches each of `targets`, whose check then fails.
    async fn watched_and_failing(&self, session: &SessionId, targets: &[&str]) {
        for target in targets {
            self.forge.set_open(target, &["ci"], &[]);
            self.forge.go(1);
            self.inbox(session).watch(target, NOW).await.unwrap();
            self.started().await;
            self.forge.set_open(target, &[], &["ci"]);
        }
    }

    /// What the next read asks, once it has started.
    async fn started(&self) -> Vec<String> {
        let mut started = self.started.lock().await;
        let next = timeout(TRIPWIRE, started.recv()).await;
        next.expect("a read starts").unwrap()
    }

    /// Lets the read under way answer, and says what the next asks.
    async fn next(&self) -> Vec<String> {
        self.forge.go(1);
        self.started().await
    }

    /// The lookup a session's turn makes of `branch` as it ends.
    async fn look_up(&self, branch: &str) -> bool {
        let checkout = Checkout::Branch {
            branch: BranchId {
                repo: PrId::parse("acme/widgets#1", None).unwrap().repo,
                head: Head::Branch(branch.into()),
            },
            worktree: Worktree::Own { added_at: 0 },
            builds_on: Vec::new(),
        };
        let inbox = self.inbox(&SessionId::new());
        inbox.look_up_own_branches(checkout, NOW).await
    }
}

/// A future that has joined its host's line once it was polled.
macro_rules! joined {
    ($read:expr) => {{
        let mut read = Box::pin($read);
        assert!(poll!(&mut read).is_pending());
        read
    }};
}

// Covers: every read that waits goes in the next batch, each thing once, but
// never in one that has started, whose answer may be older than the question.
// The poll gets one batch between those of who waits, so neither starves the
// other, and what a batch read is kept before the next starts.
// Owner: PR poller
#[tokio::test]
async fn who_waits_goes_together_between_the_polls_batches() {
    let fixture = Fixture::new(&[]);
    let linked = fixture.inbox(&SessionId::new());
    for number in 1..=3 {
        let target = format!("acme/widgets#{number}");
        fixture.link(&linked, &target).await;
    }
    let read = || {
        let listed = linked.list(NOW);
        listed.iter().filter(|pr| pr.last_read.is_some()).count()
    };

    let before = joined!(fixture.look_up("z"));
    let mut order = vec![(fixture.started().await, read())];
    let pass = joined!(fixture.service.tick(NOW));
    let first = joined!(fixture.look_up("a"));
    let second = joined!(fixture.look_up("b"));
    let same = joined!(fixture.look_up("a"));
    order.push((fixture.next().await, read()));
    let late = joined!(fixture.look_up("a"));
    order.push((fixture.next().await, read()));
    order.push((fixture.next().await, read()));
    let later = joined!(fixture.look_up("c"));
    for _ in 0..3 {
        order.push((fixture.next().await, read()));
    }
    fixture.forge.go(1);
    let all = async { tokio::join!(before, first, second, same, late, later, pass) };
    let (before, first, second, same, late, later, ()) = timeout(TRIPWIRE, all).await.unwrap();

    let expected = [
        (vec!["z"], 0),
        (vec!["a", "b"], 0),
        (vec!["#1"], 0),
        (vec!["a"], 1),
        (vec!["#2"], 1),
        (vec!["c"], 2),
        (vec!["#3"], 2),
    ];
    let expected = expected.map(|(asked, read)| {
        let asked: Vec<String> = asked.into_iter().map(str::to_owned).collect();
        (asked, read)
    });
    assert_eq!(order, expected);
    assert_eq!([before, first, second, same, late, later], [true; 6]);
}

// Covers: a caller that is gone, as a turn that was cancelled, takes nobody's
// answer along, and one gone before its batch starts is not asked for.
// Owner: PR poller
#[tokio::test]
async fn a_caller_that_is_gone_takes_no_answer_along() {
    let fixture = Fixture::new(&[]);
    let first = joined!(fixture.look_up("a"));
    assert_eq!(fixture.started().await, ["a"]);
    let gone_before = joined!(fixture.look_up("b"));
    let gone_during = joined!(fixture.look_up("c"));
    let stays = joined!(fixture.look_up("d"));
    drop(gone_before);
    drop(first);

    assert_eq!(fixture.next().await, ["c", "d"]);
    drop(gone_during);
    fixture.forge.go(1);

    assert!(timeout(TRIPWIRE, stays).await.unwrap());
}

// Covers: a poll that let a later show go first keeps what it reads after it
// as the newer read, which the next cached show answers with.
// Owner: PR poller
#[tokio::test]
async fn a_poll_that_waited_for_a_later_show_is_the_newer_read() {
    let fixture = Fixture::new(&[]);
    let (session, target) = (SessionId::new(), "acme/widgets#1");
    fixture.watched_and_failing(&session, &[target]).await;
    fixture.forge.set_open(target, &["ci"], &[]);
    let later = TICK + 1_000;
    let show = |read| {
        let pr = PrId::parse(target, None).unwrap();
        let shown = ShowTarget::Linked(pr);
        fixture
            .service
            .show(&session, Checkout::NotGit, shown, read, later)
    };

    let before = joined!(fixture.look_up("a"));
    assert_eq!(fixture.started().await, ["a"]);
    let pass = joined!(fixture.service.tick(TICK));
    let fresh = joined!(show(ShowRead::Fresh));
    assert_eq!(fixture.next().await, ["#1"]);
    assert_eq!(fixture.next().await, ["#1"]);
    fixture.forge.set_open(target, &[], &["ci"]);
    fixture.forge.go(1);
    let all = async { tokio::join!(before, fresh, pass) };
    timeout(TRIPWIRE, all).await.unwrap().1.unwrap();

    // It answers from what is kept, or it would wait to read again.
    let shown = timeout(TRIPWIRE, show(ShowRead::Cached)).await;
    let shown = shown.expect("it reads nothing").unwrap().unwrap();
    assert_eq!(shown.detail.checks[0].status, CheckStatus::Failed);
}

// Covers: a session is told of a pass once, as soon as its last watched pull
// request is read, and not only once those of others are.
// Owner: PR poller
#[tokio::test]
async fn a_session_is_told_once_its_last_watch_is_read() {
    let fixture = Fixture::new(&[]);
    let (first, last) = (SessionId::new(), SessionId::new());
    let targets = ["acme/widgets#1", "acme/widgets#2"];
    fixture.watched_and_failing(&first, &targets).await;
    fixture
        .watched_and_failing(&last, &["acme/widgets#3"])
        .await;
    let mut wakes = fixture.service.take_wake_requests().unwrap();

    let pass = joined!(fixture.service.tick(TICK));
    let mut order = vec![(fixture.started().await, wakes.try_recv().ok())];
    order.push((fixture.next().await, wakes.try_recv().ok()));
    order.push((fixture.next().await, wakes.try_recv().ok()));
    fixture.forge.go(1);
    timeout(TRIPWIRE, pass).await.expect("the pass ends");

    let asked = |pr: &str| vec![pr.to_owned()];
    let expected = [
        (asked("#1"), None),
        (asked("#2"), None),
        (asked("#3"), Some(first)),
    ];
    assert_eq!(order, expected);
    assert_eq!(wakes.try_recv(), Ok(last));
}

// Covers: a host paused in the middle of a pass reads no further batch, and
// the session is told the news of those before.
// Owner: PR poller
#[tokio::test]
async fn a_pause_in_the_middle_of_a_pass_still_tells_its_news() {
    let fixture = Fixture::new(&[]);
    let session = SessionId::new();
    let targets = ["acme/widgets#1", "acme/widgets#2"];
    fixture.watched_and_failing(&session, &targets).await;
    let mut wakes = fixture.service.take_wake_requests().unwrap();
    fixture.forge.budget(Budget {
        remaining: BUDGET_FLOOR,
        resets_at: i64::MAX,
        cost: None,
    });
    fixture.forge.take_asked();

    fixture.forge.go(1);
    let pass = timeout(TRIPWIRE, fixture.service.tick(TICK)).await;

    pass.expect("the pass ends");
    assert_eq!(fixture.forge.take_asked().len(), 1);
    assert_eq!(wakes.try_recv(), Ok(session.clone()));
    assert_eq!(fixture.inbox(&session).take_news().news.len(), 1);
}

// Covers: a daemon that stops in the middle of a pass lets go of who waits,
// without an answer, and reads nothing more; the next daemon has the news of
// the batches before.
// Owner: PR poller
#[tokio::test(start_paused = true)]
async fn a_stop_ends_the_reads_and_keeps_the_news_read_before() {
    let fixture = Fixture::new(&[]);
    let session = SessionId::new();
    let targets = ["acme/widgets#1", "acme/widgets#2"];
    fixture.watched_and_failing(&session, &targets).await;
    let stop = Notify::new();
    let stopped_in_the_middle = async {
        // The loop's first tick comes a period after it starts.
        let mut started = fixture.started.lock().await;
        assert_eq!(started.recv().await.unwrap(), ["#1"]);
        fixture.forge.go(1);
        assert_eq!(started.recv().await.unwrap(), ["#2"]);
        drop(started);
        let waits = joined!(fixture.look_up("a"));
        stop.notify_one();
        timeout(TRIPWIRE, waits).await.expect("it is let go")
    };
    let run = fixture.service.run(stop.notified());

    let ((), answered) = tokio::join!(run, stopped_in_the_middle);
    let later = timeout(TRIPWIRE, fixture.look_up("a")).await;

    assert_eq!((answered, later), (false, Ok(false)));
    let next = PullRequests::open(fixture.dir.path(), ScriptedForge::new());
    assert!(next.has_news(&session));
}

// Covers: a pass whose batches say that the forge is out of reach fails the
// rest without a read, once each repository left was in one or two said so in
// a row, or each batch would hold the host up for as long again. An answer in
// between starts that anew.
// Owner: PR poller
#[tokio::test]
async fn a_pass_gives_up_on_a_forge_out_of_reach() {
    let one_repo = ["acme/a#1", "acme/a#2", "acme/a#3"].as_slice();
    let several = &["acme/a#1", "acme/b#2", "acme/c#3", "acme/a#4"];
    let two = &["acme/a#1", "acme/b#2", "acme/b#3", "acme/a#4"];
    let cases = [
        (one_repo, vec![1, 2, 3], vec![1]),
        (several, vec![1, 2, 3, 4], vec![1, 2]),
        (two, vec![1, 3], vec![1, 2, 3, 4]),
    ];
    for (prs, silent, expected) in cases {
        let fixture = Fixture::new(&silent);
        let inbox = fixture.inbox(&SessionId::new());
        for target in prs {
            fixture.link(&inbox, target).await;
        }
        fixture.forge.go(prs.len());

        let pass = timeout(TRIPWIRE, fixture.service.tick(NOW)).await;

        pass.expect("the pass ends");
        let asked = fixture.forge.take_asked();
        let asked: Vec<u32> = asked.iter().map(|plan| plan.links[0].number).collect();
        let failed = inbox.list(NOW);
        let failed = failed.iter().filter(|pr| pr.trouble.is_some()).count();
        assert_eq!(
            (asked, failed),
            (expected.clone(), prs.len() - expected.len()),
            "{prs:?} {silent:?}"
        );
    }
}
