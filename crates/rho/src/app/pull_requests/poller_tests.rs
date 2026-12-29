use std::{
    sync::{atomic::Ordering, Arc},
    time::Duration,
};

use futures_util::FutureExt as _;
use pretty_assertions::assert_eq;
use rho_protocol as wire;
use rho_sdk::SessionId;
use tempfile::TempDir;

use super::{BUDGET_FLOOR, LINKED_POLL, WATCHES_PER_SESSION};
use crate::app::pull_requests::{
    adapter::run::{AdapterFailed, FailedAs},
    checkout::{ByCommit, Checkout, CutShort, HeldRepo, Looked, Worktree},
    due::QUIET_REREAD,
    gh::ReadError,
    inbox::{
        CheckCounts, LastRead, ListedPullRequest, NewsBatch, PullRequestError, PullRequestInbox,
        Watched,
    },
    interest::{LISTED_POLL, SHOWN_POLL},
    model::{
        BranchId, Budget, ChangeKey, CheckRun, CheckStatus, CustomOffers, FetchPlan, Head,
        MergeMethod, Mergeable, PrDetail, PrId, PrState, PrSummary, RepoHead, RepoId, Review,
        Rollup,
    },
    record::LinkOrigin,
    service::{Detailed, PullRequests, ShowRead, ShowTarget, Standing},
    state::{Change, CheckRef, CheckTally, End, Failure, Gate, News},
    test_forge::{ScriptedForge, DEFAULT_BRANCH},
};

/// When each test's watches begin, in unix milliseconds.
const NOW: u64 = 1_700_000_000_000;
const MINUTE: u64 = 60_000;
/// The first tick after the watches began.
const TICK: u64 = NOW + MINUTE;
const HEAD: &str = "1a2b3c4d5e6f";

struct Fixture {
    dir: TempDir,
    forge: Arc<ScriptedForge>,
    service: PullRequests,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let forge = ScriptedForge::new();
        let service = PullRequests::open(dir.path(), forge.clone());
        Self {
            dir,
            forge,
            service,
        }
    }

    /// `session`'s inbox, its workspace no git repository.
    fn inbox(&self, session: &SessionId) -> PullRequestInbox {
        self.service.inbox(session, self.dir.path())
    }

    /// A second service over the same records, as after a daemon restart.
    fn reopen(&self) -> PullRequests {
        self.service.all_saved();
        PullRequests::open(self.dir.path(), ScriptedForge::new())
    }
}

fn pr(number: u32) -> PrId {
    PrId {
        repo: RepoId {
            host: "github.com".into(),
            owner: "acme".into(),
            name: "widgets".into(),
        },
        number,
    }
}

fn target(number: u32) -> String {
    format!("acme/widgets#{number}")
}

fn url(number: u32) -> String {
    format!("https://github.com/acme/widgets/pull/{number}")
}

fn check(name: &str, status: CheckStatus) -> CheckRun {
    CheckRun {
        name: name.into(),
        workflow: None,
        status,
        url: Some(format!("https://ci.example/{name}")),
        required: None,
    }
}

/// PR `number`, open on `HEAD` and merging cleanly, with one check `ci`.
fn open(number: u32, ci: CheckStatus) -> PrDetail {
    let rollup = match ci {
        CheckStatus::Failed | CheckStatus::Cancelled => Rollup::Failing,
        CheckStatus::Running | CheckStatus::Pending => Rollup::Pending,
        CheckStatus::Passed | CheckStatus::Neutral | CheckStatus::Skipped => Rollup::Passing,
    };
    PrDetail {
        summary: PrSummary {
            id: pr(number),
            title: "Widgets".into(),
            url: url(number),
            state: PrState::Open,
            change: ChangeKey {
                updated_at: "2026-11-22T00:00:00Z".into(),
                head_oid: HEAD.into(),
                repos: Vec::new(),
                rollup,
            },
            opened_at: None,
            merged_at: None,
            mergeable: Some(Mergeable::Yes),
            review: Some(Review::None),
        },
        author: "me".into(),
        head: "feature".into(),
        base: "main".into(),
        body: String::new(),
        additions: Some(1),
        deletions: Some(1),
        changed_files: Some(1),
        checks: vec![check("ci", ci)],
        checks_total: 1,
        queued_workflows: 0,
        unread_suites: 0,
        posts: Vec::new(),
        older_posts: 0,
        threads: Vec::new(),
        older_threads: 0,
        merge_methods: vec![MergeMethod::Squash],
        viewer: super::super::model::Viewer::Login("me".into()),
        merged_by: None,
        merge_commit: None,
        actions: Vec::new(),
        custom: CustomOffers::default(),
    }
}

/// `detail` after an edit that moves its summary's change key.
fn edited(mut detail: PrDetail) -> PrDetail {
    detail.summary.change.updated_at = "2026-11-22T00:05:00Z".into();
    detail
}

/// `detail`, open, once the forge says `mergeable`: nothing in its
/// summary's change key moves, as after a push to its base.
fn merging(mut detail: PrDetail, mergeable: Mergeable) -> PrDetail {
    detail.summary.mergeable = Some(mergeable);
    detail
}

/// `detail`, merged by bob.
fn merged(detail: PrDetail) -> PrDetail {
    let mut detail = edited(detail);
    detail.summary.state = PrState::Merged;
    detail.summary.mergeable = Some(Mergeable::Unknown);
    detail.merged_by = Some("bob".into());
    detail.merge_commit = Some("9f8e7d6".into());
    detail
}

/// What a tick at [`TICK`] tells of PR `number`'s check `ci` failing, the
/// `seq`th news queued for its session.
fn ci_failed(number: u32, seq: u64) -> News {
    News {
        seq,
        pr: pr(number),
        url: url(number),
        head: Some(HEAD.into()),
        changes: vec![Change::ChecksFailed {
            failed: vec![CheckRef {
                name: "ci".into(),
                url: Some("https://ci.example/ci".into()),
                failure: Failure::Failed,
            }],
        }],
        end: None,
        at: TICK,
        pushed: false,
        pushed_elsewhere: false,
        checks: Some(CheckTally {
            failed: 1,
            ..CheckTally::default()
        }),
    }
}

fn batch(news: Vec<News>) -> NewsBatch {
    NewsBatch { news, dropped: 0 }
}

fn summaries(numbers: &[u32]) -> FetchPlan {
    FetchPlan {
        links: numbers.iter().copied().map(pr).collect(),
        ..FetchPlan::default()
    }
}

fn details(numbers: &[u32]) -> FetchPlan {
    FetchPlan {
        details: numbers.iter().copied().map(pr).collect(),
        ..FetchPlan::default()
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap()
}

// Covers: a tick reads a watched PR's full detail only when the watch may
// have news, and its cheap summary otherwise
// Owner: PR poller
#[tokio::test]
async fn a_tick_reads_a_detail_only_when_the_watch_may_have_news() {
    let passing = open(12, CheckStatus::Passed);
    let running = open(12, CheckStatus::Running);
    // GitHub's rollup reads failing as soon as one check fails.
    let mut failing_while_running = open(12, CheckStatus::Failed);
    failing_while_running
        .checks
        .push(check("lint", CheckStatus::Running));
    failing_while_running.checks_total = 2;
    // GitHub's rollup reads passing while a workflow has made no job yet.
    let queued = PrDetail {
        queued_workflows: 1,
        ..passing.clone()
    };
    let undetermined = merging(passing.clone(), Mergeable::Unknown);
    let conflicting = merging(passing.clone(), Mergeable::Conflicting);
    let cases = [
        (
            "its base moved: whether it merges is being worked out",
            passing.clone(),
            undetermined.clone(),
            TICK,
            vec![summaries(&[12])],
        ),
        (
            "it merges cleanly, which its detail came too early to say",
            undetermined.clone(),
            passing.clone(),
            TICK,
            vec![summaries(&[12]), details(&[12])],
        ),
        (
            "it conflicts, which its detail came too early to say",
            undetermined.clone(),
            conflicting.clone(),
            TICK,
            vec![summaries(&[12]), details(&[12])],
        ),
        (
            "it conflicts now",
            passing.clone(),
            conflicting.clone(),
            TICK,
            vec![summaries(&[12]), details(&[12])],
        ),
        (
            "it conflicted, and its base moved",
            conflicting.clone(),
            undetermined,
            TICK,
            vec![summaries(&[12])],
        ),
        (
            "it conflicts no more",
            conflicting,
            passing.clone(),
            TICK,
            vec![summaries(&[12]), details(&[12])],
        ),
        (
            "quiet, its detail a minute old",
            passing.clone(),
            passing.clone(),
            TICK,
            vec![summaries(&[12])],
        ),
        (
            "its checks were running",
            running.clone(),
            running,
            TICK,
            vec![details(&[12])],
        ),
        (
            "a check was running though the rollup read failing",
            failing_while_running.clone(),
            failing_while_running,
            TICK,
            vec![details(&[12])],
        ),
        (
            "a workflow was queued though its listed checks passed",
            queued.clone(),
            queued,
            TICK,
            vec![details(&[12])],
        ),
        (
            "quiet, its detail as old as the reread period",
            passing.clone(),
            passing.clone(),
            NOW + millis(QUIET_REREAD),
            vec![details(&[12])],
        ),
        (
            "its summary moved since its detail",
            passing.clone(),
            edited(passing),
            TICK,
            vec![summaries(&[12]), details(&[12])],
        ),
    ];
    for (name, baseline, now, at, expected) in cases {
        let fixture = Fixture::new();
        fixture.forge.set(baseline);
        fixture
            .inbox(&SessionId::new())
            .watch(&target(12), NOW)
            .await
            .unwrap();
        fixture.forge.set(now);
        fixture.forge.take_asked();

        fixture.service.tick(at).await;

        assert_eq!(fixture.forge.take_asked(), expected, "{name}");
    }
}

// Covers: at the budget floor rho reads nothing from the host until the
// limit resets, and a new watch says why it can't start
// Owner: PR poller
#[tokio::test]
async fn reads_stop_at_the_budget_floor_until_it_resets() {
    let fixture = Fixture::new();
    let resets_at = i64::try_from(NOW / 1000).unwrap() + 3600;
    fixture.forge.budget(Budget {
        remaining: BUDGET_FLOOR,
        resets_at,
        cost: Some(1),
    });
    fixture.forge.set(open(12, CheckStatus::Running));
    fixture.forge.set(open(13, CheckStatus::Running));
    let inbox = fixture.inbox(&SessionId::new());
    inbox.watch(&target(12), NOW).await.unwrap();
    fixture.forge.take_asked();

    fixture.service.tick(TICK).await;
    let refused = inbox.watch(&target(13), TICK).await;

    assert_eq!(
        (fixture.forge.take_asked(), refused),
        (
            Vec::<FetchPlan>::new(),
            Err(PullRequestError::Budget {
                remaining: BUDGET_FLOOR,
                floor: BUDGET_FLOOR,
                resets_at,
            })
        )
    );

    fixture.forge.budget(Budget {
        remaining: 4999,
        resets_at: resets_at + 3600,
        cost: Some(1),
    });
    let reset = u64::try_from(resets_at).unwrap() * 1000;
    fixture.service.tick(reset).await;

    assert_eq!(fixture.forge.take_asked(), vec![details(&[12])]);
}

// Covers: a failed account lookup warns the watcher and retries even on a quiet MR.
// Owner: PR poller
#[tokio::test]
async fn a_watched_link_reports_paused_comments_until_the_account_recovers() {
    let fixture = Fixture::new();
    let session = SessionId::new();
    let inbox = fixture.inbox(&session);
    let mut detail = open(12, CheckStatus::Passed);
    detail.viewer = super::super::model::Viewer::Unavailable;
    fixture.forge.set(detail);
    inbox.watch(&target(12), NOW).await.unwrap();
    let warning = |now| {
        let linked = fixture.service.view(&session, now).linked.remove(0);
        let listed = inbox.list(now).remove(0);
        assert!(linked.watched && linked.trouble.is_none() && listed.trouble.is_none());
        listed.comments_paused
    };
    assert!(warning(NOW));
    fixture.forge.set(open(12, CheckStatus::Passed));
    fixture.service.tick(TICK).await;
    assert!(!warning(TICK));
}

// Covers: sessions watching one PR share each read, and each gets the news
// Owner: PR poller
#[tokio::test]
async fn sessions_watching_one_pull_request_share_its_reads() {
    let fixture = Fixture::new();
    let (first, second) = (SessionId::new(), SessionId::new());
    fixture.forge.set(open(12, CheckStatus::Running));
    for session in [&first, &second] {
        fixture
            .inbox(session)
            .watch(&target(12), NOW)
            .await
            .unwrap();
    }
    fixture.forge.set(open(12, CheckStatus::Failed));
    fixture.forge.take_asked();

    fixture.service.tick(TICK).await;

    assert_eq!(
        (
            fixture.forge.take_asked(),
            fixture.inbox(&first).take_news(),
            fixture.inbox(&second).take_news(),
        ),
        (
            vec![details(&[12])],
            batch(vec![ci_failed(12, 0)]),
            batch(vec![ci_failed(12, 0)]),
        )
    );
}

// Covers: a watch begun on a PR another session watches does not hide from
// that watch what changed since its last read
// Owner: PR poller
#[tokio::test]
async fn a_new_watch_does_not_hide_news_from_an_older_one() {
    let fixture = Fixture::new();
    let (first, second) = (SessionId::new(), SessionId::new());
    fixture.forge.set(open(12, CheckStatus::Passed));
    fixture.inbox(&first).watch(&target(12), NOW).await.unwrap();
    fixture.forge.set(edited(open(12, CheckStatus::Failed)));
    fixture
        .inbox(&second)
        .watch(&target(12), NOW + 1)
        .await
        .unwrap();

    fixture.service.tick(TICK).await;

    assert_eq!(
        (
            fixture.inbox(&first).take_news(),
            fixture.inbox(&second).take_news(),
        ),
        (batch(vec![ci_failed(12, 0)]), NewsBatch::default())
    );
}

// Covers: one tick's news on several PRs wakes a session once, together
// Owner: PR poller
#[tokio::test]
async fn a_tick_wakes_each_session_once_with_all_its_news() {
    let fixture = Fixture::new();
    let mut wake_requests = fixture.service.take_wake_requests().unwrap();
    let session = SessionId::new();
    let inbox = fixture.inbox(&session);
    for number in [12, 13] {
        fixture.forge.set(open(number, CheckStatus::Running));
        inbox.watch(&target(number), NOW).await.unwrap();
        fixture.forge.set(open(number, CheckStatus::Failed));
    }
    let news_arrived = inbox.news_owned();

    fixture.service.tick(TICK).await;

    let mut woken = Vec::new();
    while let Ok(session) = wake_requests.try_recv() {
        woken.push(session);
    }
    assert_eq!(
        (
            woken,
            news_arrived.now_or_never().is_some(),
            inbox.take_news()
        ),
        (
            vec![session],
            true,
            batch(vec![ci_failed(12, 0), ci_failed(13, 1)])
        )
    );
}

// Covers: news on a head the agent hasn't heard of says new commits came,
// so it doesn't take earlier check results for the new head's; news on the
// heads it knows doesn't. For a pull request that changes several
// repositories, a push to another of them is new commits too, and says
// they came there, its own head being the one the agent heard of.
// Owner: PR service
#[tokio::test]
async fn news_on_a_new_head_says_new_commits_came() {
    const NEW: &str = "9f8e7d6c5b4a";
    // `detail` at `own` in its own repository, and, when `other` is given,
    // changing a second one too, at `other` there.
    let at = |own: &str, other: Option<&str>, ci| {
        let mut detail = open(12, ci);
        detail.summary.change.head_oid = own.into();
        detail.summary.change.repos = other.map_or_else(Vec::new, |other| {
            [("widgets", own), ("gears", other)]
                .map(|(name, head_oid)| RepoHead {
                    owner: "acme".into(),
                    name: name.into(),
                    head_oid: head_oid.into(),
                })
                .into()
        });
        detail
    };
    for (name, other, own_after, other_after, told) in [
        ("one repository", None, NEW, None, (NEW, true, false)),
        (
            "across, its own pushed",
            Some(HEAD),
            NEW,
            Some(HEAD),
            (NEW, true, false),
        ),
        (
            "across, another pushed",
            Some(HEAD),
            HEAD,
            Some(NEW),
            (HEAD, true, true),
        ),
        (
            "across, both pushed",
            Some(HEAD),
            NEW,
            Some(NEW),
            (NEW, true, false),
        ),
    ] {
        let fixture = Fixture::new();
        let session = SessionId::new();
        let inbox = fixture.inbox(&session);
        fixture.forge.set(at(HEAD, other, CheckStatus::Running));
        inbox.watch(&target(12), NOW).await.unwrap();
        fixture.forge.set(at(HEAD, other, CheckStatus::Failed));
        fixture.service.tick(TICK).await;
        let mut pushed = at(own_after, other_after, CheckStatus::Failed);
        pushed.summary.change.updated_at = "2026-11-22T00:05:00Z".into();
        fixture.forge.set(pushed);

        fixture.service.tick(TICK + MINUTE).await;

        let told_now: Vec<(Option<String>, bool, bool)> = inbox
            .take_news()
            .news
            .into_iter()
            .map(|news| (news.head, news.pushed, news.pushed_elsewhere))
            .collect();
        let (head, pushed, elsewhere) = told;
        assert_eq!(
            told_now,
            vec![
                (Some(HEAD.into()), false, false),
                (Some(head.into()), pushed, elsewhere)
            ],
            "{name}"
        );
    }
}

// Covers: while the disk answers nothing, a poll that saves records ends, and a
// turn asks for its news, takes and acknowledges it, and a list reads how the
// pull requests stand. One that waits holds up prompts for as long as the
// records of all sessions take.
// Owner: PR service
#[test]
fn a_disk_that_hangs_holds_up_no_turn() {
    let runtime = || {
        let mut runtime = tokio::runtime::Builder::new_current_thread();
        runtime.enable_all().build().unwrap()
    };
    let fixture = Fixture::new();
    let (session, service) = (SessionId::new(), fixture.service.clone());
    let inbox = fixture.inbox(&session);
    fixture.forge.set(open(12, CheckStatus::Running));
    runtime().block_on(inbox.watch(&target(12), NOW)).unwrap();
    fixture.forge.set(open(12, CheckStatus::Failed));
    let (mut saves, disk) = service.hold_next_save();
    let (done, turn) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        runtime().block_on(service.tick(TICK));
        drop(inbox.news_owned());
        let had = inbox.has_news();
        let news = inbox.take_news();
        inbox.acknowledge(&news);
        let unmerged = service.standings()[&session].unmerged;
        done.send((had, news, inbox.has_news(), unmerged)).unwrap();
    });

    let turn = turn.recv_timeout(Duration::from_secs(30));
    let saving = saves.blocking_recv();
    drop(disk);

    let expected = (true, batch(vec![ci_failed(12, 0)]), false, true);
    assert_eq!(turn.expect("it waits for the disk"), expected);
    assert_eq!(saving, Some(()));
}

// Covers: who tells that a link, a watch or their end is kept, or that a
// session is deleted, waits for the disk, and a poll and a turn that took its
// news do not. One told too early is lost, or back, after a crash.
// Owner: PR service
#[tokio::test]
async fn only_who_promises_that_a_change_is_kept_waits_for_it() {
    let fixture = Fixture::new();
    let session = SessionId::new();
    let (service, inbox) = (&fixture.service, fixture.inbox(&session));
    fixture.forge.set(open(12, CheckStatus::Running));
    let waits = service.count_waits();
    let waited = || waits.swap(0, Ordering::Relaxed) > 0;
    let mut steps = Vec::new();

    let linked = inbox.link(&target(12), LinkOrigin::Agent, NOW).await;
    linked.unwrap();
    steps.push(("link", waited()));
    inbox.watch(&target(12), NOW).await.unwrap();
    steps.push(("watch", waited()));
    fixture.forge.set(open(12, CheckStatus::Failed));
    service.tick(TICK).await;
    steps.push(("poll", waited()));
    inbox.acknowledge(&inbox.take_news());
    steps.push(("take news", waited()));
    inbox.unwatch(&target(12)).await.unwrap();
    steps.push(("unwatch", waited()));
    service.end_watches(&session);
    steps.push(("end watches", waited()));
    inbox.unlink(&target(12)).await.unwrap();
    steps.push(("unlink", waited()));
    service.forget(&session);
    steps.push(("delete", waited()));

    let expected = [
        ("link", true),
        ("watch", true),
        ("poll", false),
        ("take news", false),
        ("unwatch", true),
        ("end watches", true),
        ("unlink", true),
        ("delete", true),
    ];
    assert_eq!(steps, expected);
}

// Covers: a link whose save failed is refused, and linking again saves it,
// though it stands in memory. One told as linked already would be gone after a
// restart.
// Owner: PR service
#[tokio::test]
async fn a_link_that_could_not_be_saved_is_saved_when_asked_again() {
    let fixture = Fixture::new();
    let session = SessionId::new();
    let inbox = fixture.inbox(&session);
    // A directory in the way of the file makes the write fail.
    let file = format!("pull-requests/{session}.json");
    let file = fixture.dir.path().join(file);
    std::fs::create_dir_all(file.join("in the way")).unwrap();
    let target = target(12);
    let link = || inbox.link(&target, LinkOrigin::User, NOW);

    let refused = link().await;
    std::fs::remove_dir_all(&file).unwrap();
    link().await.unwrap();

    assert!(matches!(refused, Err(PullRequestError::Store(_))));
    let restarted = fixture.reopen();
    assert!(restarted.standings()[&session].unmerged);
}

// Covers: news survives a daemon restart until a turn that carried it was
// applied; a turn that did not deliver it puts it back
// Owner: PR service
#[tokio::test]
async fn news_stays_queued_on_disk_until_acknowledged() {
    let fixture = Fixture::new();
    let session = SessionId::new();
    fixture.forge.set(open(12, CheckStatus::Running));
    fixture
        .inbox(&session)
        .watch(&target(12), NOW)
        .await
        .unwrap();
    fixture.forge.set(open(12, CheckStatus::Failed));
    fixture.service.tick(TICK).await;
    let in_flight = fixture.inbox(&session).take_news();

    let restarted = fixture.reopen();
    let inbox = restarted.inbox(&session, fixture.dir.path());
    let taken = inbox.take_news();
    inbox.restore_news(&taken);
    let taken_again = inbox.take_news();
    inbox.acknowledge(&taken_again);
    restarted.all_saved();
    let after_acknowledge = fixture
        .reopen()
        .inbox(&session, fixture.dir.path())
        .take_news();

    let news = batch(vec![ci_failed(12, 0)]);
    assert_eq!(
        (in_flight, taken, taken_again, after_acknowledge),
        (news.clone(), news.clone(), news, NewsBatch::default())
    );
}

// Covers: an untrusted host outside the workspace origin must not gain a link.
// Owner: PR service
#[tokio::test]
async fn watching_an_untrusted_host_is_refused_without_linking() {
    let fixture = Fixture::new();
    let session = SessionId::new();
    let inbox = fixture.inbox(&session);
    let refused = inbox
        .watch("https://ghe.example.com/acme/widgets/pull/100", NOW)
        .await;
    assert!(matches!(refused, Err(PullRequestError::InvalidTarget(_))));
    assert!(inbox.list(NOW).is_empty());
}

/// What a refusal test sets up before the session watches PR 100.
enum Given {
    Merged,
    ReadFails(ReadError),
    Watching(u32),
}

// Covers: a watch that cannot work is refused at once, naming its cause
// Owner: PR service
#[tokio::test]
async fn a_watch_that_cannot_work_is_refused_with_its_cause() {
    let watching_25: Vec<(u32, bool)> = (1..=25).map(|number| (number, true)).collect();
    let cases = [
        (
            "merged already",
            Given::Merged,
            PullRequestError::AlreadyEnded {
                state: PrState::Merged,
            },
            vec![(100, false)],
        ),
        (
            "gh missing",
            Given::ReadFails(ReadError::NotInstalled("No such file".into())),
            PullRequestError::NotInstalled("No such file".into()),
            Vec::new(),
        ),
        (
            "gh signed out",
            Given::ReadFails(ReadError::SignedOut("HTTP 401: Bad credentials".into())),
            PullRequestError::SignedOut {
                host: "github.com".into(),
            },
            Vec::new(),
        ),
        (
            "a 26th watch",
            Given::Watching(25),
            PullRequestError::TooManyWatches {
                limit: WATCHES_PER_SESSION,
                asked: 26,
            },
            watching_25,
        ),
    ];
    for (name, given, error, links) in cases {
        let fixture = Fixture::new();
        let session = SessionId::new();
        let inbox = fixture.inbox(&session);
        fixture.forge.set(open(100, CheckStatus::Passed));
        match given {
            Given::Merged => fixture.forge.set(merged(open(100, CheckStatus::Passed))),
            Given::ReadFails(error) => fixture.forge.fail_next(error),
            Given::Watching(count) => {
                for number in 1..=count {
                    fixture.forge.set(open(number, CheckStatus::Passed));
                    inbox.watch(&target(number), NOW).await.unwrap();
                }
            }
        }

        let refused = inbox.watch(&target(100), NOW).await;

        let linked: Vec<(u32, bool)> = inbox
            .list(NOW)
            .into_iter()
            .map(|listed| (listed.pr.number, listed.watched))
            .collect();
        assert_eq!((refused, linked), (Err(error), links), "{name}");
    }
}

// Covers: a PR that merges ends its watch with one end news, and stays
// linked
// Owner: PR poller
#[tokio::test]
async fn an_end_drops_the_watch_and_keeps_the_link() {
    let fixture = Fixture::new();
    let session = SessionId::new();
    let inbox = fixture.inbox(&session);
    fixture.forge.set(open(12, CheckStatus::Passed));
    inbox.watch(&target(12), NOW).await.unwrap();
    fixture.forge.set(merged(open(12, CheckStatus::Passed)));

    fixture.service.tick(TICK).await;

    assert_eq!(
        (
            inbox.list(TICK),
            fixture.service.watches(&session),
            inbox.take_news()
        ),
        (
            vec![ListedPullRequest {
                pr: pr(12),
                url: url(12),
                origin: LinkOrigin::Agent,
                watched: false,
                comments_paused: false,
                last_read: Some(LastRead {
                    state: PrState::Merged,
                    rollup: Rollup::Passing,
                    age: Duration::ZERO,
                }),
                trouble: None,
            }],
            false,
            batch(vec![News {
                seq: 0,
                pr: pr(12),
                url: url(12),
                head: Some(HEAD.into()),
                changes: Vec::new(),
                end: Some(End::Merged {
                    by: Some("bob".into()),
                    commit: Some("9f8e7d6".into()),
                    base: "main".into(),
                }),
                at: TICK,
                pushed: false,
                pushed_elsewhere: false,
                checks: Some(CheckTally {
                    passed: 1,
                    ..CheckTally::default()
                }),
            }]),
        )
    );
}

// Covers: a session's linked pull requests have all merged as of when rho
// found the last merge, watched or not, and not while one beside it is open or
// closed. Owner: PR service
#[tokio::test]
async fn a_session_has_all_merged_once_every_linked_pull_request_has() {
    let fixture = Fixture::new();
    let sessions = [(); 3].map(|()| SessionId::new());
    for (session, numbers) in sessions.iter().zip([vec![12], vec![13, 14], vec![15, 16]]) {
        for number in numbers {
            fixture.forge.set(open(number, CheckStatus::Passed));
            let inbox = fixture.inbox(session);
            inbox.watch(&target(number), NOW).await.unwrap();
        }
    }
    let unwatched = fixture.inbox(&sessions[1]);
    unwatched.unwatch(&target(14)).await.unwrap();
    let merged_at = || {
        let service = &fixture.service;
        (sessions.each_ref()).map(|session| service.standing(session).all_merged_at)
    };

    for number in [12, 13, 15] {
        fixture.forge.set(merged(open(number, CheckStatus::Passed)));
    }
    let mut closed = edited(open(16, CheckStatus::Passed));
    closed.summary.state = PrState::Closed;
    fixture.forge.set(closed);
    fixture.service.tick(TICK).await;
    let first = merged_at();
    let later = TICK + millis(LINKED_POLL);
    fixture.forge.set(merged(open(14, CheckStatus::Passed)));
    fixture.service.tick(later).await;

    assert_eq!(
        (first, merged_at()),
        ([Some(TICK), None, None], [Some(TICK), Some(later), None])
    );
}

// Covers: a pull request first read for a session after it merged, as one
// linked for reference, is no merge found, so linking it marks nothing:
// also when another session's read, older than the link, showed it open
// and the read the new link asks for failed. Owner: PR service
#[tokio::test]
async fn a_pull_request_linked_after_it_merged_is_no_merge_found() {
    let fixture = Fixture::new();
    let (worked_on, reference, late_reference) =
        (SessionId::new(), SessionId::new(), SessionId::new());
    let link = async |session: &SessionId, number: u32, now: u64| {
        let inbox = fixture.inbox(session);
        inbox
            .link(&target(number), LinkOrigin::Agent, now)
            .await
            .unwrap();
    };
    fixture.forge.set(merged(open(12, CheckStatus::Passed)));
    fixture.forge.set(open(13, CheckStatus::Passed));
    link(&reference, 12, NOW).await;
    link(&worked_on, 13, NOW).await;

    fixture.service.tick(TICK).await;
    fixture.forge.set(merged(open(13, CheckStatus::Passed)));
    link(&late_reference, 13, TICK + MINUTE).await;
    // This tick is left with the read from before the merge.
    fixture.forge.fail_next(ReadError::Failed("offline".into()));
    fixture.service.tick(TICK + 2 * MINUTE).await;
    let found_at = TICK + 2 * MINUTE + millis(LINKED_POLL);
    fixture.service.tick(found_at).await;

    assert_eq!(
        [worked_on, reference, late_reference]
            .map(|session| fixture.service.standing(&session).all_merged_at),
        [Some(found_at), None, None]
    );
}

// Covers: a read in the second a pull request was linked counts as that
// link's, as the tick a new link to a listed session wakes at once: the
// merge that follows is found. Owner: PR service
#[tokio::test]
async fn a_read_as_a_pull_request_is_linked_counts_as_read_unmerged() {
    let fixture = Fixture::new();
    let session = SessionId::new();
    fixture.forge.set(open(12, CheckStatus::Passed));
    fixture
        .inbox(&session)
        .link(&target(12), LinkOrigin::Agent, NOW)
        .await
        .unwrap();

    fixture.service.tick(NOW).await;
    fixture.forge.set(merged(open(12, CheckStatus::Passed)));
    let found_at = NOW + millis(LINKED_POLL);
    fixture.service.tick(found_at).await;

    assert_eq!(
        fixture.service.standing(&session).all_merged_at,
        Some(found_at)
    );
}

// Covers: how a linked pull request stood is saved, so a merge that came
// while the daemon was down is found by the one started after, which also keeps
// when it merged. Work cut off in between would otherwise count as done.
// Owner: PR service
#[tokio::test]
async fn a_merge_while_the_daemon_was_down_is_found_after_it_restarts() {
    let fixture = Fixture::new();
    let session = SessionId::new();
    fixture.forge.set(open(12, CheckStatus::Passed));
    fixture
        .inbox(&session)
        .link(&target(12), LinkOrigin::Agent, NOW)
        .await
        .unwrap();
    fixture.service.tick(TICK).await;

    let forge = ScriptedForge::new();
    let mut landed = merged(open(12, CheckStatus::Passed));
    landed.summary.merged_at = Some(i64::try_from(TICK / 1000 + 1).unwrap());
    forge.set(landed);
    fixture.service.all_saved();
    let restarted = PullRequests::open(fixture.dir.path(), forge);
    restarted.tick(TICK + MINUTE).await;

    let found = Standing {
        all_merged_at: Some(TICK + MINUTE),
        last_forge_merged_at: Some(TICK + 1000),
        unmerged: false,
    };
    assert_eq!(restarted.standing(&session), found);
    restarted.all_saved();
    let restarted = fixture.reopen();
    assert_eq!(restarted.standing(&session), found);
}

// Covers: watching a watched PR again reports it and keeps its watch, so
// news the watch owes is still told
// Owner: PR service
#[tokio::test]
async fn watching_again_keeps_the_watch_as_it_was() {
    let fixture = Fixture::new();
    let inbox = fixture.inbox(&SessionId::new());
    fixture.forge.set(open(12, CheckStatus::Running));
    let first = inbox.watch(&target(12), NOW).await;
    fixture.forge.set(open(12, CheckStatus::Failed));
    let again = inbox.watch(&target(12), NOW + 1).await;

    fixture.service.tick(TICK).await;

    let baseline = Watched {
        pr: pr(12),
        url: url(12),
        state: PrState::Open,
        head: HEAD.into(),
        checks: CheckCounts {
            total: 1,
            passed: 0,
            running: 1,
            failed: 0,
            queued_workflows: 0,
            unread_suites: 0,
        },
        gate: Gate::All,
        gate_checks: 1,
        rollup: Rollup::Pending,
        mergeable: Mergeable::Yes,
        comments: 0,
        unresolved_threads: 0,
        started: true,
    };
    assert_eq!(
        (first, again, inbox.take_news()),
        (
            Ok(baseline.clone()),
            Ok(Watched {
                started: false,
                ..baseline
            }),
            batch(vec![ci_failed(12, 0)]),
        )
    );
}

// Covers: a listed session's branch is looked up and its PR shown from the
// lookup's answer; a renewed list asks nothing before the listed cadence is
// due; once the lease runs out nothing is read, and what was found stays.
// Owner: PR service
#[tokio::test]
async fn a_listed_branch_is_looked_up_and_kept_after_its_lease() {
    let fixture = Fixture::new();
    let session = SessionId::new();
    let feature = BranchId {
        repo: pr(12).repo,
        head: Head::Branch("feature".into()),
    };
    fixture.forge.set(open(12, CheckStatus::Passed));
    fixture.forge.set_branch(&target(12), "feature");
    let on_feature = || Checkout::Branch {
        branch: feature.clone(),
        worktree: Worktree::Shared,
        builds_on: Vec::new(),
    };

    fixture.service.list(&session, on_feature(), NOW);
    fixture.service.tick(NOW).await;
    let listed = (
        fixture.forge.take_asked(),
        fixture.service.view(&session, NOW),
    );
    fixture.service.list(&session, on_feature(), NOW + MINUTE);
    fixture.service.tick(NOW + MINUTE).await;
    let renewed = (
        fixture.forge.take_asked(),
        fixture.service.view(&session, NOW + MINUTE),
    );
    let ran_out = NOW + MINUTE + 2 * millis(LISTED_POLL);
    fixture.service.tick(ran_out).await;
    let after = (
        fixture.forge.take_asked(),
        fixture.service.view(&session, ran_out),
    );

    let found = wire::SessionPullRequests::new(
        Some(wire::BranchPullRequest::new(
            Some("feature".into()),
            wire::BranchLookup::Found {
                pull_request: Box::new((&open(12, CheckStatus::Passed).summary).into()),
            },
            None,
        )),
        Vec::new(),
    );
    let lookup = FetchPlan {
        branches: vec![feature.clone()],
        ..FetchPlan::default()
    };
    assert_eq!(
        (listed, renewed, after),
        (
            (vec![lookup], found.clone()),
            (Vec::new(), found.clone()),
            (Vec::new(), found),
        )
    );
}

// Covers: a checkout looked up by commit keeps the pull request found for a
// commit below HEAD, through ticks, while HEAD's own lookup finds none, as
// after another local commit on a review; once HEAD no longer builds on that
// commit, as after a rebase, it shows none. Owner: PR service
#[tokio::test]
async fn a_pull_request_found_below_head_is_kept_while_head_builds_on_it() {
    const FIRST: &str = "1111111111111111111111111111111111111111";
    const SECOND: &str = "2222222222222222222222222222222222222222";
    const REBASED: &str = "3333333333333333333333333333333333333333";
    let fixture = Fixture::new();
    let session = SessionId::new();
    let at = |oid: &str| BranchId {
        repo: pr(12).repo,
        head: Head::Commit {
            oid: oid.into(),
            branch: None,
        },
    };
    let detached = |oid: &str, builds_on: &[&str]| Checkout::Detached {
        commit: oid[..7].into(),
        lookup: Some(ByCommit {
            branch: at(oid),
            builds_on: builds_on.iter().map(|&below| below.to_owned()).collect(),
        }),
    };
    fixture.forge.set(open(12, CheckStatus::Passed));
    fixture.forge.set_lookup(&target(12), at(FIRST));
    let lookup = |now| {
        let view = fixture.service.view(&session, now);
        view.branch.map(|branch| branch.lookup)
    };

    fixture.service.list(&session, detached(FIRST, &[]), NOW);
    fixture.service.tick(NOW).await;
    let found = lookup(NOW);
    let second = NOW + millis(LISTED_POLL);
    fixture
        .service
        .list(&session, detached(SECOND, &[FIRST]), second);
    fixture.service.tick(second).await;
    let kept = lookup(second);
    let rebased = second + millis(LISTED_POLL);
    fixture
        .service
        .list(&session, detached(REBASED, &[]), rebased);
    fixture.service.tick(rebased).await;
    let gone = lookup(rebased);

    let pr_12 = wire::BranchLookup::Found {
        pull_request: Box::new((&open(12, CheckStatus::Passed).summary).into()),
    };
    assert_eq!(
        (found, kept, gone),
        (
            Some(pr_12.clone()),
            Some(pr_12),
            Some(wire::BranchLookup::Detached {
                commit: "3333333".into(),
            }),
        )
    );
}

// Covers: a listed session's link says whether it merges as the forge last
// answered, without a detail read, and one the forge is still working out is
// read each minute until it says. Otherwise a list loses its conflicts for 5
// minutes after each push to the base.
// Owner: PR service
#[tokio::test]
async fn a_listed_link_says_whether_it_merges() {
    use wire::PullRequestMergeable::{Clean, Conflicting, Undetermined};
    let fixture = Fixture::new();
    let session = SessionId::new();
    let inbox = fixture.inbox(&session);
    let passing = open(12, CheckStatus::Passed);
    fixture.forge.set(passing.clone());
    let linked = inbox.link(&target(12), LinkOrigin::User, NOW).await;
    linked.unwrap();
    // The minute, how the pull request merges by then, what the list says,
    // and whether that took a read.
    let ticks = [
        (0, Mergeable::Yes, Clean, true),
        (1, Mergeable::Unknown, Clean, false),
        (5, Mergeable::Unknown, Undetermined, true),
        (6, Mergeable::Unknown, Undetermined, true),
        (7, Mergeable::Conflicting, Conflicting, true),
        (8, Mergeable::Conflicting, Conflicting, false),
        (12, Mergeable::Conflicting, Conflicting, true),
    ];
    for (minute, mergeable, says, reads) in ticks {
        let at = NOW + minute * MINUTE;
        fixture.forge.set(merging(passing.clone(), mergeable));
        fixture.service.list(&session, Checkout::NotGit, at);
        fixture.service.tick(at).await;
        let link = fixture.service.view(&session, at).linked.remove(0);
        let said = link.summary.and_then(|summary| summary.mergeable);
        let expected = if reads {
            vec![summaries(&[12])]
        } else {
            vec![]
        };
        assert_eq!(
            (said, fixture.forge.take_asked()),
            (Some(says), expected),
            "minute {minute}"
        );
    }
}

/// What a case's session does to PR 12 once its branch was looked up.
#[derive(Clone, Copy, Debug)]
enum Adds {
    /// Links it.
    Link,
    /// Watches it, linked before the lookup.
    WatchLinked,
}

// Covers: linking a PR in the session's repository, or starting to watch
// one it links already, looks its branch up again on the next tick, though
// the listed cadence is not due: the agent may have just opened that PR for
// its branch. Otherwise a client shows the PR as a link beside a branch
// that says it has none, for up to 5 minutes.
// Owner: PR service
#[tokio::test]
async fn a_link_or_a_new_watch_looks_the_branch_up_again() {
    for adds in [Adds::Link, Adds::WatchLinked] {
        let fixture = Fixture::new();
        let session = SessionId::new();
        let inbox = fixture.inbox(&session);
        let feature = BranchId {
            repo: pr(12).repo,
            head: Head::Branch("feature".into()),
        };
        let on_feature = || Checkout::Branch {
            branch: feature.clone(),
            worktree: Worktree::Shared,
            builds_on: Vec::new(),
        };
        fixture.forge.set(open(12, CheckStatus::Passed));
        match adds {
            Adds::Link => {}
            Adds::WatchLinked => {
                inbox
                    .link(&target(12), LinkOrigin::User, NOW)
                    .await
                    .unwrap();
            }
        }
        fixture.service.list(&session, on_feature(), NOW);
        fixture.service.tick(NOW).await;
        let before = fixture.service.view(&session, NOW).branch;
        fixture.forge.set_branch(&target(12), "feature");
        match adds {
            Adds::Link => {
                inbox
                    .link(&target(12), LinkOrigin::Agent, NOW + MINUTE)
                    .await
                    .unwrap();
            }
            Adds::WatchLinked => {
                inbox.watch(&target(12), NOW + MINUTE).await.unwrap();
            }
        }

        fixture.service.tick(NOW + MINUTE).await;

        let lookup = |found| {
            Some(wire::BranchPullRequest::new(
                Some("feature".into()),
                found,
                None,
            ))
        };
        let found = wire::BranchLookup::Found {
            pull_request: Box::new((&open(12, CheckStatus::Passed).summary).into()),
        };
        assert_eq!(
            (before, fixture.service.view(&session, NOW + MINUTE).branch),
            (lookup(wire::BranchLookup::None), lookup(found)),
            "{adds:?}"
        );
    }
}

// Covers: a cached show of a PR a listed tick read only as a summary reads
// its detail before it answers, though the tick asked for it moments ago.
// Otherwise a panel opened just after the sidebar's poll shows no detail
// until the next tick.
// Owner: PR service
#[tokio::test]
async fn a_cached_show_reads_a_detail_the_listed_tick_did_not() {
    let fixture = Fixture::new();
    let session = SessionId::new();
    fixture.forge.set(open(12, CheckStatus::Passed));
    fixture
        .inbox(&session)
        .link(&target(12), LinkOrigin::User, NOW)
        .await
        .unwrap();
    fixture.service.list(&session, Checkout::NotGit, NOW);
    fixture.service.tick(NOW).await;
    let shown_at = NOW + 5_000;

    let shown = fixture
        .service
        .show(
            &session,
            Checkout::NotGit,
            ShowTarget::Linked(pr(12)),
            ShowRead::Cached,
            shown_at,
        )
        .await;

    assert_eq!(
        (shown, fixture.forge.take_asked()),
        (
            Ok(Some(Detailed {
                detail: open(12, CheckStatus::Passed),
                at: shown_at,
            })),
            vec![summaries(&[12]), details(&[12])],
        )
    );
}

// Covers: a client showing a PR its session watches, read fresh a shown
// period before the tick or moments before it, while a check fails, does
// not swallow the watch's news: the fresh read is not counted as asked,
// whether it succeeded or failed, so the next tick still reads the detail
// and wakes the session.
// Owner: PR poller
#[tokio::test]
async fn a_shown_pull_request_still_wakes_the_session_that_watches_it() {
    let failed = Detailed {
        detail: open(12, CheckStatus::Failed),
        at: TICK - millis(SHOWN_POLL),
    };
    let baseline = Detailed {
        detail: open(12, CheckStatus::Running),
        at: NOW,
    };
    let cases = [
        (
            "shown a period before the tick",
            TICK - millis(SHOWN_POLL),
            None,
            failed.clone(),
        ),
        (
            "shown moments before the tick",
            TICK - 1_000,
            None,
            Detailed {
                at: TICK - 1_000,
                ..failed
            },
        ),
        (
            "shown moments before the tick, the read failing",
            TICK - 1_000,
            Some(ReadError::Failed("timed out".into())),
            baseline,
        ),
    ];
    for (name, shown_at, read_fails, answered) in cases {
        let fixture = Fixture::new();
        let session = SessionId::new();
        let inbox = fixture.inbox(&session);
        fixture.forge.set(open(12, CheckStatus::Running));
        inbox.watch(&target(12), NOW).await.unwrap();
        fixture.forge.set(open(12, CheckStatus::Failed));
        fixture.forge.take_asked();
        if let Some(error) = read_fails {
            fixture.forge.fail_next(error);
        }

        let shown = fixture
            .service
            .show(
                &session,
                Checkout::NotGit,
                ShowTarget::Linked(pr(12)),
                ShowRead::Fresh,
                shown_at,
            )
            .await;
        fixture.service.tick(TICK).await;

        assert_eq!(
            (shown, fixture.forge.take_asked(), inbox.take_news()),
            (
                Ok(Some(answered)),
                vec![details(&[12]), details(&[12])],
                batch(vec![ci_failed(12, 0)]),
            ),
            "{name}"
        );
    }
}

// Covers: a show of a watched PR read fresh after it merged answers a later
// cached show with that merged detail, not the older one the last tick read,
// while the next tick still reads the PR and tells the watch it ended.
// Otherwise a cached show answers a pre-merge detail beside a set that says
// merged.
// Owner: PR poller
#[tokio::test]
async fn a_cached_show_answers_the_detail_a_fresh_show_read() {
    let fixture = Fixture::new();
    let session = SessionId::new();
    let inbox = fixture.inbox(&session);
    fixture.forge.set(open(12, CheckStatus::Passed));
    inbox.watch(&target(12), NOW).await.unwrap();
    fixture.forge.set(merged(open(12, CheckStatus::Passed)));
    fixture.forge.take_asked();
    let fresh_at = NOW + 10_000;
    fixture
        .service
        .show(
            &session,
            Checkout::NotGit,
            ShowTarget::Linked(pr(12)),
            ShowRead::Fresh,
            fresh_at,
        )
        .await
        .unwrap();

    let cached = fixture
        .service
        .show(
            &session,
            Checkout::NotGit,
            ShowTarget::Linked(pr(12)),
            ShowRead::Cached,
            NOW + 20_000,
        )
        .await;
    fixture.service.tick(TICK).await;

    let ends: Vec<Option<End>> = inbox
        .take_news()
        .news
        .into_iter()
        .map(|news| news.end)
        .collect();
    assert_eq!(
        (cached, fixture.forge.take_asked(), ends),
        (
            Ok(Some(Detailed {
                detail: merged(open(12, CheckStatus::Passed)),
                at: fresh_at,
            })),
            vec![details(&[12]), summaries(&[12]), details(&[12])],
            vec![Some(End::Merged {
                by: Some("bob".into()),
                commit: Some("9f8e7d6".into()),
                base: "main".into(),
            })],
        )
    );
}

// Covers: a show of a watched PR that reads it at the time its judged
// detail was read answers a later cached show with its own, later-stored
// read, without reading again. Otherwise the older judged detail wins the
// tie, disagrees with the summary, and the cached show reads the forge.
// Owner: PR service
#[tokio::test]
async fn a_show_read_at_the_time_of_the_judged_detail_answers_cached_shows() {
    let fixture = Fixture::new();
    let session = SessionId::new();
    fixture.forge.set(open(12, CheckStatus::Passed));
    fixture
        .inbox(&session)
        .watch(&target(12), NOW)
        .await
        .unwrap();
    fixture.forge.set(edited(open(12, CheckStatus::Passed)));
    fixture
        .service
        .show(
            &session,
            Checkout::NotGit,
            ShowTarget::Linked(pr(12)),
            ShowRead::Fresh,
            NOW,
        )
        .await
        .unwrap();

    let cached = fixture
        .service
        .show(
            &session,
            Checkout::NotGit,
            ShowTarget::Linked(pr(12)),
            ShowRead::Cached,
            NOW + 1_000,
        )
        .await;

    assert_eq!(
        (cached, fixture.forge.take_asked()),
        (
            Ok(Some(Detailed {
                detail: edited(open(12, CheckStatus::Passed)),
                at: NOW,
            })),
            vec![details(&[12]), details(&[12])],
        )
    );
}

// Covers: after a daemon restart, before any tick asked for a watched PR,
// a cached show whose read of it fails is not read again by a cached show
// within the shown cadence: the failure keeps its own time, apart from the
// tick's ask. Otherwise a failing PR is read on every show until a tick.
// Owner: PR poller
#[tokio::test]
async fn a_failed_show_after_a_restart_waits_before_reading_again() {
    let fixture = Fixture::new();
    let session = SessionId::new();
    fixture.forge.set(open(12, CheckStatus::Passed));
    fixture
        .inbox(&session)
        .watch(&target(12), NOW)
        .await
        .unwrap();
    let forge = ScriptedForge::new();
    forge.set(open(12, CheckStatus::Passed));
    forge.fail_next(ReadError::Failed("timed out".into()));
    fixture.service.all_saved();
    let restarted = PullRequests::open(fixture.dir.path(), forge.clone());

    let failed = restarted
        .show(
            &session,
            Checkout::NotGit,
            ShowTarget::Linked(pr(12)),
            ShowRead::Cached,
            TICK,
        )
        .await;
    let again = restarted
        .show(
            &session,
            Checkout::NotGit,
            ShowTarget::Linked(pr(12)),
            ShowRead::Cached,
            TICK + 5_000,
        )
        .await;

    assert_eq!(
        (failed, again, forge.take_asked()),
        (Ok(None), Ok(None), vec![details(&[12])])
    );
}

// Covers: a PR a shown branch's lookup finds anew in a tick gets its detail
// in that tick's second query, so a panel showing the branch answers with
// it at once. Otherwise the tick publishes the lookup without the detail
// until a later one.
// Owner: PR poller
#[tokio::test]
async fn a_shown_branch_that_finds_a_pull_request_reads_its_detail() {
    let fixture = Fixture::new();
    let session = SessionId::new();
    let feature = BranchId {
        repo: pr(12).repo,
        head: Head::Branch("feature".into()),
    };
    let on_feature = || Checkout::Branch {
        branch: feature.clone(),
        worktree: Worktree::Shared,
        builds_on: Vec::new(),
    };
    fixture.forge.set(open(12, CheckStatus::Passed));
    let before = fixture
        .service
        .show(
            &session,
            on_feature(),
            ShowTarget::Branch,
            ShowRead::Cached,
            NOW,
        )
        .await;
    fixture.forge.set_branch(&target(12), "feature");
    fixture.forge.take_asked();
    let tick = NOW + millis(SHOWN_POLL);

    fixture.service.tick(tick).await;

    let asked = fixture.forge.take_asked();
    let after = fixture
        .service
        .show(
            &session,
            on_feature(),
            ShowTarget::Branch,
            ShowRead::Cached,
            tick,
        )
        .await;
    let lookup = FetchPlan {
        branches: vec![feature.clone()],
        ..FetchPlan::default()
    };
    assert_eq!(
        (before, asked, after, fixture.forge.take_asked()),
        (
            Ok(None),
            vec![lookup, details(&[12])],
            Ok(Some(Detailed {
                detail: open(12, CheckStatus::Passed),
                at: tick,
            })),
            Vec::new(),
        )
    );
}

// Covers: the pull requests a listed session's branch has in turn. Each
// one a lookup finds open is linked as the branch's; one closed without
// merging gives way to the branch's next, whose merge is then told; a new
// one after a merge is linked too, and its merge told again. A branch's
// pull request first found merged is linked, and its merge told at once
// as of when it merged (as of the lookup when GitHub did not say), only
// when it opened after the worktree was added: the session's own work,
// which merged while no client listed the session. One that opened before,
// as an old branch checked out again, or that GitHub did not say when it
// opened, is not linked, so it marks nothing; nor is one whose head is the
// default branch, as a release pull request from `main`, which is no
// session's own. Owner: PR service
#[tokio::test]
async fn each_open_pull_request_of_a_listed_branch_counts_until_it_merges_or_closes() {
    let fixture = Fixture::new();
    let (worked_on, finished, on_default) = (SessionId::new(), SessionId::new(), SessionId::new());
    let (landed, undated, unknown) = (SessionId::new(), SessionId::new(), SessionId::new());
    // An hour before the first list.
    let added_at = NOW / 1000 - 3600;
    let checkout = |branch: &str| Checkout::Branch {
        branch: BranchId {
            repo: pr(0).repo,
            head: Head::Branch(branch.into()),
        },
        worktree: Worktree::Own { added_at },
        builds_on: Vec::new(),
    };
    let opened = |mut detail: PrDetail, at: u64| {
        detail.summary.opened_at = Some(i64::try_from(at).unwrap());
        detail
    };
    fixture
        .forge
        .set(opened(merged(open(20, CheckStatus::Passed)), added_at - 1));
    fixture.forge.set_branch(&target(20), "finished");
    // Merged a minute after it opened, long before the first list.
    let landed_at = added_at + 60;
    let mut landing = opened(merged(open(40, CheckStatus::Passed)), added_at);
    landing.summary.merged_at = Some(i64::try_from(landed_at).unwrap());
    fixture.forge.set(landing);
    fixture.forge.set_branch(&target(40), "landed");
    fixture
        .forge
        .set(opened(merged(open(41, CheckStatus::Passed)), added_at));
    fixture.forge.set_branch(&target(41), "undated");
    fixture.forge.set(merged(open(42, CheckStatus::Passed)));
    fixture.forge.set_branch(&target(42), "unknown");
    fixture.forge.set(open(30, CheckStatus::Passed));
    fixture.forge.set_branch(&target(30), DEFAULT_BRANCH);
    let mut closed = edited(open(12, CheckStatus::Passed));
    closed.summary.state = PrState::Closed;
    // Each step the branch has `number` as `detail` says, read as a client
    // lists every session, one list's cadence after the last.
    let steps = [
        (12, open(12, CheckStatus::Passed)),
        (12, closed),
        (13, open(13, CheckStatus::Passed)),
        (13, merged(open(13, CheckStatus::Passed))),
        (14, open(14, CheckStatus::Passed)),
        (14, merged(open(14, CheckStatus::Passed))),
    ];
    let mut told = Vec::new();
    for (step, (number, detail)) in (0..).zip(steps) {
        let now = NOW + step * millis(LISTED_POLL);
        fixture.forge.set(detail);
        fixture.forge.set_branch(&target(number), "feature");
        fixture.service.list(&worked_on, checkout("feature"), now);
        fixture.service.list(&finished, checkout("finished"), now);
        fixture.service.list(&landed, checkout("landed"), now);
        fixture.service.list(&undated, checkout("undated"), now);
        fixture.service.list(&unknown, checkout("unknown"), now);
        fixture
            .service
            .list(&on_default, checkout(DEFAULT_BRANCH), now);
        fixture.service.tick(now).await;
        told.push(
            [&worked_on, &landed, &undated]
                .map(|session| fixture.service.standing(session).all_merged_at),
        );
    }

    let linked = |session: &SessionId| -> Vec<(u32, LinkOrigin)> {
        let listed = fixture.inbox(session).list(NOW);
        listed
            .into_iter()
            .map(|listed| (listed.pr.number, listed.origin))
            .collect()
    };
    let as_of = |step: Option<u64>| {
        let worked_on = step.map(|step| NOW + step * millis(LISTED_POLL));
        [worked_on, Some(landed_at * 1000), Some(NOW)]
    };
    assert_eq!(
        (
            told,
            linked(&worked_on),
            linked(&finished),
            linked(&landed),
            linked(&undated),
            linked(&unknown),
            linked(&on_default)
        ),
        (
            vec![
                as_of(None),
                as_of(None),
                as_of(None),
                as_of(Some(3)),
                as_of(None),
                as_of(Some(5)),
            ],
            vec![
                (12, LinkOrigin::Branch),
                (13, LinkOrigin::Branch),
                (14, LinkOrigin::Branch),
            ],
            Vec::new(),
            vec![(40, LinkOrigin::Branch)],
            vec![(41, LinkOrigin::Branch)],
            Vec::new(),
            Vec::new(),
        )
    );
}

/// A session's checkout of a folder that holds a repository at each of
/// `held`'s folders, on its branch, with `left_out` more.
fn holding(held: &[(&str, &str)], left_out: usize) -> Checkout {
    let repos = held
        .iter()
        .map(|(folder, branch)| HeldRepo {
            folder: (*folder).into(),
            checkout: Checkout::Branch {
                branch: BranchId {
                    repo: pr(0).repo,
                    head: Head::Branch((*branch).into()),
                },
                worktree: Worktree::Shared,
                builds_on: Vec::new(),
            },
        })
        .collect();
    Checkout::Repos { repos, left_out }
}

// Covers: a session whose folder holds repositories has each one's branch
// looked up and shown under its folder, with how many were left out, and
// a show of one by its folder answers its pull request's detail; one the
// folder does not hold is refused. None is linked, open or merged, so no
// merge marks the session, or the others in that folder, done.
// Owner: PR service
#[tokio::test]
async fn each_repository_a_folder_holds_is_looked_up_and_shown_but_never_linked() {
    let fixture = Fixture::new();
    let session = SessionId::new();
    fixture.forge.set(open(12, CheckStatus::Passed));
    fixture.forge.set_branch(&target(12), "app-work");
    fixture.forge.set(merged(open(13, CheckStatus::Passed)));
    fixture.forge.set_branch(&target(13), "lib-work");
    let checkout = holding(
        &[("/work/app", "app-work"), ("/work/src/lib", "lib-work")],
        /*left_out*/ 3,
    );

    fixture.service.list(&session, checkout.clone(), NOW);
    fixture.service.tick(NOW).await;
    let shown = fixture
        .service
        .show(
            &session,
            checkout.clone(),
            ShowTarget::Repo("/work/app".into()),
            ShowRead::Cached,
            NOW,
        )
        .await
        .unwrap()
        .map(|detailed| detailed.detail.summary.id.number);
    let refused = fixture
        .service
        .show(
            &session,
            checkout,
            ShowTarget::Repo("/work/notes".into()),
            ShowRead::Cached,
            NOW,
        )
        .await
        .is_err();
    let view = fixture.service.view(&session, NOW);

    let found = |detail: PrDetail| wire::BranchLookup::Found {
        pull_request: Box::new((&detail.summary).into()),
    };
    let repo = |folder: &str, branch: &str, lookup| {
        let branch = wire::BranchPullRequest::new(Some(branch.into()), lookup, None);
        wire::RepoPullRequest::new(wire::HostPath::new(folder), branch)
    };
    let not_git = wire::BranchPullRequest::new(None, wire::BranchLookup::NotGit, None);
    assert_eq!(
        (
            view,
            fixture.inbox(&session).list(NOW).len(),
            shown,
            refused
        ),
        (
            wire::SessionPullRequests::new(Some(not_git), Vec::new()).with_repos(
                vec![
                    repo(
                        "/work/app",
                        "app-work",
                        found(open(12, CheckStatus::Passed))
                    ),
                    repo(
                        "/work/src/lib",
                        "lib-work",
                        found(merged(open(13, CheckStatus::Passed)))
                    ),
                ],
                3,
                /*cut_short*/ false,
            ),
            0,
            Some(12),
            true,
        )
    );
}

// Covers: a list whose search of the workspace was cut short, as on a disk
// that stopped answering, says so and forgets nothing: it names what it
// found, then what it did not reach as it was, and the session keeps its
// link. A client that shows the PR still gets its detail without a read,
// and sees it change. Once a search ends again the branch shows the PR its
// last lookup found, and a repository that is gone goes. For a session in a
// repository and for one in a folder of them. Otherwise a disk away for a
// moment closes the PR on screen, and drops every one listed until the
// forge is read again.
// Owner: PR service
#[tokio::test]
async fn a_search_cut_short_forgets_no_pull_request() {
    let in_repo = Checkout::Branch {
        branch: BranchId {
            repo: pr(0).repo,
            head: Head::Branch("app-work".into()),
        },
        worktree: Worktree::Own { added_at: 0 },
        builds_on: Vec::new(),
    };
    let (app, lib) = (("/work/app", "app-work"), ("/work/lib", "lib-work"));
    let in_folder = holding(&[app, lib], /*left_out*/ 0);
    let show_app = ShowTarget::Repo(app.0.into());
    let not_git = Some(wire::BranchPullRequest::new(
        None,
        wire::BranchLookup::NotGit,
        None,
    ));
    // What a search cut short finds in each: nothing, and `lib` alone.
    let only_lib = holding(&[lib], /*left_out*/ 0);
    for (checkout, reached, target_shown, links) in [
        (in_repo, Checkout::NotGit, ShowTarget::Branch, 1),
        (in_folder, only_lib, show_app, 0),
    ] {
        let fixture = Fixture::new();
        let session = SessionId::new();
        fixture.forge.set(open(12, CheckStatus::Passed));
        fixture.forge.set_branch(&target(12), "app-work");
        fixture.service.list(&session, checkout.clone(), NOW);
        fixture.service.tick(NOW).await;
        let show = async |look: Looked, at| {
            let (target, read) = (target_shown.clone(), ShowRead::Cached);
            let service = &fixture.service;
            let shown = service.show(&session, look, target, read, at);
            let shown = shown.await.unwrap();
            shown.map(|shown| (shown.detail.summary.id.number, shown.at))
        };
        assert_eq!(show(checkout.clone().into(), NOW).await, Some((12, NOW)));
        let before = fixture.service.view(&session, NOW);
        let cut_short = Looked {
            checkout: reached.clone(),
            cut_short: Some(CutShort::Walking),
        };

        // Twice, as a disk stays away.
        for at in [NOW + 1, NOW + 2] {
            fixture.service.list(&session, cut_short.clone(), at);
            fixture.service.tick(at).await;
            assert_eq!(show(cut_short.clone(), at).await, Some((12, NOW)));
        }
        let meanwhile = fixture.service.view(&session, NOW + 2);
        fixture.service.list(&session, checkout, NOW + 3);
        let after = fixture.service.view(&session, NOW + 3);

        let mut named = before.clone();
        named.repos.reverse();
        named.repos_cut_short = true;
        assert_eq!(meanwhile, named);
        let branches = after.branch.iter();
        let branches = branches.chain(after.repos.iter().map(|repo| &repo.branch));
        let found = branches
            .filter(|branch| matches!(branch.lookup, wire::BranchLookup::Found { .. }))
            .count();
        assert_eq!((after.linked.len(), found), (links, 1));
        assert_eq!(after, before);

        let later = NOW + millis(SHOWN_POLL);
        fixture.service.list(&session, cut_short.clone(), later);
        fixture.forge.set(open(12, CheckStatus::Failed));
        fixture.service.tick(later).await;
        assert_eq!(show(cut_short, later).await, Some((12, later)));

        fixture.service.list(&session, reached, later);
        let gone = fixture.service.view(&session, later);
        let mut left = before.clone();
        left.branch = not_git.clone();
        left.repos.retain(|repo| repo.folder.as_str() == lib.0);
        // The link's own PR was read again.
        left.linked = gone.linked.clone();
        assert_eq!(gone, left);
    }
}

// Covers: linking a PR in a repository a session's folder holds two
// clones of looks up the branch of each again on the next tick, the second
// one's too, though the listed cadence is not due: the agent may have just
// opened that PR for either. Otherwise the PR of the second clone's branch
// shows as a link beside a branch that says it has none for 5 minutes.
// Owner: PR service
#[tokio::test]
async fn a_link_looks_up_each_clone_of_its_repository_again() {
    let fixture = Fixture::new();
    let session = SessionId::new();
    let checkout = holding(
        &[
            ("/work/widgets", "other"),
            ("/work/widgets-feature", "feature"),
        ],
        /*left_out*/ 0,
    );
    fixture.forge.set(open(12, CheckStatus::Passed));
    fixture.service.list(&session, checkout, NOW);
    fixture.service.tick(NOW).await;
    fixture.forge.take_asked();
    fixture.forge.set_branch(&target(12), "feature");

    fixture
        .inbox(&session)
        .link(&target(12), LinkOrigin::Agent, NOW + MINUTE)
        .await
        .unwrap();
    fixture.service.tick(NOW + MINUTE).await;
    let mut asked: Vec<String> = fixture
        .forge
        .take_asked()
        .into_iter()
        .flat_map(|plan| plan.branches)
        .filter_map(|branch| branch.head.branch().map(str::to_owned))
        .collect();
    asked.sort();
    let lookups: Vec<bool> = fixture
        .service
        .view(&session, NOW + MINUTE)
        .repos
        .iter()
        .map(|repo| matches!(repo.branch.lookup, wire::BranchLookup::Found { .. }))
        .collect();

    assert_eq!(
        (asked, lookups),
        (
            vec!["feature".to_owned(), "other".to_owned()],
            vec![false, true]
        )
    );
}

// Covers: whether a turn's end may take a branch for one with no pull request
// of its own. A lookup that got no answer, which the next may get, says no,
// so one bad moment hides no session with an open pull request: a failure, a
// call past its deadline or never made, a wrong answer, a program that did not
// start, a paused host, and one such branch among several. Where no try could
// answer, as with no program or no sign-in, it says yes, or a session there
// would never be marked done.
// Owner: PR poller
#[tokio::test]
async fn a_lookup_without_an_answer_is_told_from_one_nobody_could_answer() {
    let adapter = |kind| {
        ReadError::Adapter(AdapterFailed {
            kind,
            message: "why".into(),
        })
    };
    let cases = [
        (None, true),
        (Some(ReadError::Failed("why".into())), false),
        (Some(adapter(FailedAs::Failed)), false),
        (Some(adapter(FailedAs::TimedOut)), false),
        (Some(adapter(FailedAs::BadAnswer)), false),
        (Some(adapter(FailedAs::NotStarted)), false),
        (Some(ReadError::NotInstalled("why".into())), true),
        (Some(ReadError::SignedOut("why".into())), true),
        (Some(ReadError::NoForge("why".into())), true),
        (Some(adapter(FailedAs::NoProgram)), true),
        (Some(adapter(FailedAs::NoVariable)), true),
        (Some(adapter(FailedAs::SignedOut)), true),
        (Some(adapter(FailedAs::NotFound)), true),
    ];
    let own = |name: &str| Checkout::Branch {
        branch: BranchId {
            repo: pr(0).repo,
            head: Head::Branch(name.into()),
        },
        worktree: Worktree::Own {
            added_at: NOW / 1000,
        },
        builds_on: Vec::new(),
    };
    for (error, answered) in cases {
        let fixture = Fixture::new();
        fixture.forge.set(open(12, CheckStatus::Passed));
        fixture.forge.set_branch(&target(12), "second");
        let inbox = fixture.inbox(&SessionId::new());
        if let Some(error) = error.clone() {
            fixture.forge.fail_next(error);
        }
        // The first gets the failure; the second is still looked up and linked.
        let held = ["first", "second"].map(|name| HeldRepo {
            folder: name.into(),
            checkout: own(name),
        });
        let checkout = Checkout::Repos {
            repos: held.into(),
            left_out: 0,
        };
        let looked = inbox.look_up_own_branches(checkout, NOW).await;
        let linked = inbox.list(NOW).len();
        assert_eq!((&error, looked, linked), (&error, answered, 1));
    }

    let fixture = Fixture::new();
    let inbox = fixture.inbox(&SessionId::new());
    fixture.forge.budget(Budget {
        remaining: BUDGET_FLOOR,
        resets_at: i64::try_from(NOW / 1000).unwrap() + 3600,
        cost: Some(1),
    });
    // This answer tells the budget, so the host is paused for the next.
    let answered = inbox.look_up_own_branches(own("first"), NOW).await;
    let paused = inbox.look_up_own_branches(own("first"), TICK).await;
    assert_eq!((answered, paused), (true, false));
}
