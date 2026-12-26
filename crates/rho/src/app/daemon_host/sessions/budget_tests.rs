use std::{
    future::Future,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    task::{Context, Wake},
    time::Duration,
};

use futures_util::FutureExt;
use pretty_assertions::assert_eq;

use super::{
    test_support::{answer, Turn},
    Lending, ModelSlot,
};
use crate::{
    acp_runtime::agent_tools::{AgentRequest, Readied},
    app::daemon_host::jobs::{JobEvent, JobId, JobRecord, TurnRecord},
    caller_context::CallerContext,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Runtime {
    Rho,
    Acp,
}

/// The agent's request to the session's served tools, as it stands.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Request {
    None,
    /// Outstanding, its call running: the agent waits on its answer.
    Blocking,
    /// Answered while its call runs on, as a call the bridge parked past
    /// one MCP call's wait answers that it is still running.
    Parked,
    /// Outstanding while a tool call of the agent's own is in progress, as
    /// a Claude Code Task subagent runs beside its agent's wait.
    BesideOwnCall,
    /// None, while the agent waits for a person to approve the one call of
    /// its own in progress.
    Asks,
    /// As [`Self::Asks`], another call of its own in progress too.
    AsksBesideOwnCall,
}

// Covers: a budgeted turn lends its slot only while it does not run alone;
// a Claude Code or Antigravity turn only while, besides, its agent waits on
// the served tools alone: not with no request, not while a call runs on
// past its answer (parked), and not while a call of the agent's own is in
// progress; it lends as well while its agent waits for a person to approve
// a call of its own, unless another one is in progress; a Rho turn whenever
// it does not run alone.
// Kills: `agent_allows && !runs_alone` as `||` (the alone, blocking row
// lends); the `WhileAgentBlocked` arm as `true` (the no request, parked and
// own call rows lend); `Activity::waits` as `calls > 0` (the parked row
// lends); its own calls ignored (the own call rows lend); the asks ignored
// (the asks row does not lend);
// `!jobs.runs_alone(job)` as `jobs.runs_alone(job)` (the rows the agent
// allows flip: Acp blocking, alone and not, and both Rho rows).
// Owner: daemon shared agent budget, started-session turns.
#[tokio::test(flavor = "current_thread")]
async fn a_turn_lends_its_slot_only_as_its_runtime_allows() {
    // (runtime, runs alone, the agent's request, how a parked request's
    // answer readied, lent)
    let cases = [
        (Runtime::Acp, true, Request::None, None, false),
        (Runtime::Acp, true, Request::Blocking, None, false),
        (Runtime::Acp, false, Request::None, None, false),
        (Runtime::Acp, false, Request::Blocking, None, true),
        (
            Runtime::Acp,
            false,
            Request::Parked,
            Some(Readied::Ready),
            false,
        ),
        (Runtime::Acp, false, Request::BesideOwnCall, None, false),
        (Runtime::Acp, false, Request::Asks, None, true),
        (Runtime::Acp, false, Request::AsksBesideOwnCall, None, false),
        (Runtime::Rho, true, Request::None, None, false),
        (Runtime::Rho, false, Request::None, None, true),
    ];
    let mut seen = Vec::new();
    for &(runtime, alone, request, _, _) in &cases {
        let (turn, budgeted) = Turn::admitted().await;
        if !alone {
            turn.start_child();
        }
        let activity = turn.model.activity();
        let running = match request {
            Request::None | Request::Asks | Request::AsksBesideOwnCall => None,
            Request::Blocking | Request::Parked | Request::BesideOwnCall => {
                Some(activity.call_running())
            }
        };
        let asks = match request {
            Request::Asks | Request::AsksBesideOwnCall => {
                Some(activity.asks_person(Some("bash".to_owned())))
            }
            Request::None | Request::Blocking | Request::Parked | Request::BesideOwnCall => None,
        };
        let (outstanding, readied) = match request {
            Request::None => (None, None),
            Request::Asks => {
                activity.set_agent_calls(["bash".to_owned()].into());
                (None, None)
            }
            Request::AsksBesideOwnCall => {
                activity.set_agent_calls(["bash".to_owned(), "task".to_owned()].into());
                (None, None)
            }
            Request::Blocking => (Some(turn.request()), None),
            Request::BesideOwnCall => {
                activity.set_agent_calls(["task".to_owned()].into());
                (Some(turn.request()), None)
            }
            // Answered before the turn could lend its slot, so it takes
            // none back.
            Request::Parked => (None, answer(turn.request()).now_or_never()),
        };
        let lending = match runtime {
            Runtime::Rho => Lending::WhileWaiting,
            Runtime::Acp => Lending::WhileAgentBlocked,
        };
        let lend = turn.run(budgeted, lending);
        tokio::pin!(lend);
        assert!(lend.as_mut().now_or_never().is_none());
        seen.push((runtime, alone, request, readied, turn.slot_free()));
        drop((running, outstanding, asks));
    }

    assert_eq!(seen, cases);
}

// Covers: a Claude Code or Antigravity turn that does not run alone lends
// its slot once its agent is blocked on a request to the served tools; the
// request then takes a slot back for the turn before its answer goes back,
// in line behind the run that took the lent one, and the turn keeps it
// rather than lending it again for the answered request.
// Kills: the lend loop not waking on the agent's activity
// (`activity.changed()` dropped from its `select!`: nothing lent once the
// request comes); the answer not taking the slot back
// (`slot.retake().await` dropped from `ModelSlot::request`: ready while the
// other run holds the slot); `retake` not waiting in line (the same);
// `turn.held = Some(permits)` dropped (the slot free again once taken
// back).
// Owner: daemon shared agent budget, started-session turns on another
// runtime.
#[tokio::test(flavor = "current_thread")]
async fn a_request_takes_the_lent_slot_back_before_its_answer() {
    let (turn, budgeted) = Turn::admitted().await;
    turn.start_child();
    let running = turn.run(budgeted, Lending::WhileAgentBlocked);
    tokio::pin!(running);
    assert!(running.as_mut().now_or_never().is_none());
    let lent_before_the_request = turn.slot_free();

    let request = turn.request();
    assert!(running.as_mut().now_or_never().is_none());
    let other = turn.take_lent_slot();
    let mut answer = answer(request);
    let back_while_taken = answer.as_mut().now_or_never();
    drop(other);
    let back_once_freed = answer.as_mut().now_or_never();
    assert!(running.as_mut().now_or_never().is_none());
    let lent_after = turn.slot_free();

    assert_eq!(
        (
            lent_before_the_request,
            back_while_taken,
            back_once_freed,
            lent_after
        ),
        (false, None, Some(Readied::Ready), false)
    );
}

// Covers: requests answered together while their turn lent its slot take
// one slot back for it between them: the second waits behind the first,
// then finds the slot taken back and waits no more.
// Kills: the `retaking` lock dropped (the second request waits in line for
// a second slot the one-slot budget never frees, so its answer never goes
// back).
// Owner: daemon shared agent budget, started-session turns on another
// runtime.
#[tokio::test(flavor = "current_thread")]
async fn requests_answered_together_take_one_slot_back() {
    let (turn, budgeted) = Turn::admitted().await;
    turn.start_child();
    let running = turn.run(budgeted, Lending::WhileAgentBlocked);
    tokio::pin!(running);
    let (first, second) = (turn.request(), turn.request());
    assert!(running.as_mut().now_or_never().is_none());
    let other = turn.take_lent_slot();
    let (mut first_back, mut second_back) = (answer(first), answer(second));
    assert!(first_back.as_mut().now_or_never().is_none());
    assert!(second_back.as_mut().now_or_never().is_none());

    drop(other);
    let back = (
        first_back.as_mut().now_or_never(),
        second_back.as_mut().now_or_never(),
    );

    assert_eq!(
        (back, turn.slot_free()),
        ((Some(Readied::Ready), Some(Readied::Ready)), false)
    );
}

// Covers: a request takes nothing back while its turn holds its slot, nor
// for a turn the budget does not hold, as a person's: its answer goes back
// at once, and the held turn takes no second slot.
// Kills: `lent()` answering while the turn holds its slot (the request
// waits in line for a second slot the one-slot budget never frees).
// Owner: daemon shared agent budget, started-session turns on another
// runtime.
#[tokio::test(flavor = "current_thread")]
async fn a_request_takes_nothing_back_unless_its_turn_lent_its_slot() {
    let (turn, budgeted) = Turn::admitted().await;
    let running = turn.run(budgeted, Lending::WhileAgentBlocked);
    tokio::pin!(running);
    let request = turn.request();
    assert!(running.as_mut().now_or_never().is_none());

    let held = answer(request).now_or_never();
    let unbudgeted = ModelSlot::default().retake().now_or_never().is_some();

    assert_eq!(
        (held, unbudgeted, turn.slot_free()),
        (Some(Readied::Ready), true, false)
    );
}

// Covers: a turn's lending looks again as the agent and the slot change,
// not only as jobs do: once the agent's own call ends while it waits on a
// request, the turn lends; once one request's answer took the slot back,
// in line, while the agent still waits on another, the turn lends it
// again at once.
// Kills: the lend loop not waking on the agent's activity
// (`activity.changed()` dropped: still held once the own call ends);
// `self.retaken.notify_waiters()` dropped from `retake`, or `retaken`
// dropped from the loop's `select!` (the slot taken back stays held while
// the agent waits on the second request, until a job changes).
// Owner: daemon shared agent budget, started-session turns on another
// runtime.
#[tokio::test(flavor = "current_thread")]
async fn a_turn_lends_again_as_its_agent_and_slot_change() {
    let (turn, budgeted) = Turn::admitted().await;
    turn.start_child();
    let activity = turn.model.activity();
    activity.set_agent_calls(["task".to_owned()].into());
    let first = turn.request();
    let running = turn.run(budgeted, Lending::WhileAgentBlocked);
    tokio::pin!(running);
    assert!(running.as_mut().now_or_never().is_none());
    let lent_beside_own_call = turn.slot_free();

    activity.set_agent_calls([].into());
    assert!(running.as_mut().now_or_never().is_none());
    let lent_once_it_ended = turn.slot_free();

    let _second = turn.request();
    let other = turn.take_lent_slot();
    let mut first_back = answer(first);
    // Waits in line behind the other run while the turn looks again at the
    // first request no longer blocking: nothing to lend.
    assert!(first_back.as_mut().now_or_never().is_none());
    assert!(running.as_mut().now_or_never().is_none());
    drop(other);
    let first_readied = first_back.as_mut().now_or_never();
    assert!(running.as_mut().now_or_never().is_none());
    let lent_again = turn.slot_free();

    assert_eq!(
        (
            lent_beside_own_call,
            lent_once_it_ended,
            first_readied,
            lent_again
        ),
        (false, true, Some(Readied::Ready), true)
    );
}

// Covers: the turn decides to lend under the lock a request's answer looks
// for a lent slot under, reading the agent's activity as it stands then: an
// answer that stops blocking the agent while the turn decides holds off
// its `retake` until the turn decided, and the turn, seeing the agent no
// longer blocked, keeps its slot, so the answer finds it held. Forced on two
// threads: the turn's decision pauses until the answer stopped blocking.
// Kills: `give_back_if` asking `lend` before it takes the state lock (the
// lock is free while the turn decides, so the answer's `retake` could pass,
// find the slot held, take nothing back, and the turn then lend it with the
// agent running): `locked_while_deciding` catches it, false, since the
// interleaving it allows may not show in `lent` on one run; `lends_now`
// reading the activity before the decision (lent with no request
// outstanding).
// Owner: daemon shared agent budget, started-session turns on another
// runtime.
#[tokio::test(flavor = "current_thread")]
async fn an_answer_and_the_turns_lending_take_turns_on_the_slot() {
    let (turn, budgeted) = Turn::admitted().await;
    turn.start_child();
    let _budgeted = turn.model.budget(budgeted);
    let (model, jobs, job) = (&*turn.model, &*turn.jobs, &turn.job);
    let blocking = model.activity().request_outstanding();
    let (deciding, decides) = mpsc::channel();
    let (unblocked, answered) = mpsc::channel();

    let (locked_while_deciding, lent) = std::thread::scope(|scope| {
        let decision = scope.spawn(move || {
            model.give_back_if(move || {
                deciding.send(()).unwrap();
                answered.recv().unwrap();
                Lending::WhileAgentBlocked.lends_now(model.activity(), jobs, job)
            })
        });
        decides.recv().unwrap();
        let locked = model.turn.try_lock().is_err();
        // The answer's first step: the agent is blocked no more.
        drop(blocking);
        unblocked.send(()).unwrap();
        (locked, decision.join().unwrap())
    });
    // Its second: it finds the slot held, and goes back at once.
    let retook = model.retake().now_or_never().is_some();

    assert_eq!(
        (locked_while_deciding, lent, retook, turn.slot_free()),
        (true, false, true, false)
    );
}

// Covers: an answer whose transport's deadline passes while it waits in
// line for the turn's slot goes back anyway, the turn holding none: the
// daemon has the run show that the turn runs over the budget, and the turn
// stays lent, so a later answer takes a slot back.
// Kills: `overdue` saying nothing while the turn holds no slot (an
// over-budget turn nobody sees); the deadline ignored (the answer waits
// for the slot the other run holds, past the transport's cut-off).
// Owner: daemon shared agent budget, answers past a transport's deadline.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn an_answer_past_its_deadline_runs_the_turn_over_the_budget() {
    let (turn, budgeted) = Turn::admitted().await;
    turn.start_child();
    let running = turn.run(budgeted, Lending::WhileAgentBlocked);
    tokio::pin!(running);
    let request = turn.request();
    assert!(running.as_mut().now_or_never().is_none());
    let _other = turn.take_lent_slot();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    let readied = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::task::unconstrained(request.answer_by(Some(deadline))),
    )
    .await
    .map(|readied| matches!(readied, Readied::Overdue { notice: Some(_) }));

    assert_eq!((readied, turn.model.lent().is_some()), (Ok(true), true));
}

/// What the run is shown of an answer readied by its transport's deadline.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shown {
    /// It went back readied.
    Ready,
    /// It went back unreadied, with the notice that the turn runs over the
    /// budget.
    Notice,
    /// It went back unreadied, and the run is shown nothing.
    Nothing,
}

/// Readies `request`'s answer by a deadline a second away, which passes
/// while another run holds the slot the turn lent: how it went back, and
/// how long it waited.
async fn shown_past_deadline(request: AgentRequest) -> (Shown, Duration) {
    let asked = tokio::time::Instant::now();
    let deadline = asked + Duration::from_secs(1);
    let shown = match tokio::task::unconstrained(request.answer_by(Some(deadline))).await {
        Readied::Ready => Shown::Ready,
        Readied::Overdue { notice: Some(_) } => Shown::Notice,
        Readied::Overdue { notice: None } => Shown::Nothing,
    };
    (shown, asked.elapsed())
}

/// What happens between two answers, the first of which misses its
/// deadline.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Between {
    /// Nothing: the other run still holds the only slot.
    Nothing,
    /// The other run gives the slot back.
    SlotFreed,
    /// An answer takes a slot back, and the turn lends it again.
    SlotTakenBack,
}

// Covers: a turn that runs over the budget stays over it until it actually
// gets a slot back, and meanwhile its answers wait in no line, so each of
// agy's later `await`s is not held to its deadline again: the second
// answer goes back at once, whether it finds the slot taken (still over
// the budget) or free (back within it, holding it). A turn that held a
// slot again waits in line again, and says once more that it runs over.
// Kills: `retake` waiting in line while the turn runs over the budget (the
// nothing row's second answer waits out its deadline); the over-budget
// `retake` taking no free slot (the freed row stays over the budget);
// `Budgeted::hold` not clearing `over_budget` (the slot taken back row's
// second answer goes back at once, unannounced).
// Owner: daemon shared agent budget, answers past a transport's deadline.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_turn_over_the_budget_answers_at_once_until_it_gets_a_slot_again() {
    let missed = (Shown::Notice, Duration::from_secs(1));
    let at_once = (Shown::Ready, Duration::ZERO);
    let cases = [
        (
            Between::Nothing,
            [missed, at_once],
            /*over_budget*/ true,
        ),
        (Between::SlotFreed, [missed, at_once], false),
        (Between::SlotTakenBack, [missed, missed], true),
    ];
    let mut seen = Vec::new();
    for (between, _, _) in cases {
        let (turn, budgeted) = Turn::admitted().await;
        turn.start_child();
        let running = turn.run(budgeted, Lending::WhileAgentBlocked);
        tokio::pin!(running);
        let request = turn.request();
        assert!(running.as_mut().now_or_never().is_none());
        let mut other = Some(turn.take_lent_slot());
        let first = shown_past_deadline(request).await;

        let request = turn.request();
        match between {
            Between::Nothing => {}
            Between::SlotFreed => drop(other.take()),
            Between::SlotTakenBack => {
                drop(other.take());
                let back = answer(turn.request()).now_or_never();
                assert_eq!(back, Some(Readied::Ready));
                // Lends it again for the request still outstanding.
                assert!(running.as_mut().now_or_never().is_none());
                other = Some(turn.take_lent_slot());
            }
        }
        let second = shown_past_deadline(request).await;
        let over_budget = turn.model.lent().is_some();
        drop(other);
        seen.push((between, [first, second], over_budget));
    }

    assert_eq!(seen, cases);
}

/// Whether a future asked to be polled again.
#[derive(Default)]
struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

fn add_session(turn: &Turn, parent: Option<&JobId>) -> JobId {
    let mut record = JobRecord::new_session(
        JobId::generate(),
        PathBuf::from("/work"),
        rho_sdk::SessionId::new(),
    );
    record.parent = parent.cloned();
    let job = record.id.clone();
    turn.jobs.register(record).unwrap();
    job
}

fn start_turn(turn: &Turn, job: &JobId) {
    let record = TurnRecord::starting(/*key*/ None);
    turn.jobs
        .start_turn(job, record, CallerContext::ROOT)
        .unwrap();
}

// Covers: every way a turn's jobs keep it from running alone wakes its
// lending, which then lends the slot: a turn that slept through one would
// hold its slot while what it waits on needs one. Another turn's jobs do not
// wake it: with hundreds of turns, each looking through every job whenever
// any of them changed, they queued for the registry's lock.
// Owner: daemon shared agent budget, started-session turns.
#[tokio::test(flavor = "current_thread")]
async fn a_turn_looks_again_only_as_its_own_jobs_change() {
    struct Jobs {
        /// Of a session the turn started, idle.
        child: JobId,
        /// Of a session nobody started, idle.
        other: JobId,
    }
    /// Whether the turn woke, and whether it then lent its slot.
    type Seen = (bool, bool);
    let (lends, sleeps) = ((true, true), (false, false));
    let cases: [(&str, fn(&Turn, &Jobs), Seen); 7] = [
        (
            "it asks",
            |turn, _| {
                turn.jobs.record(&turn.job, JobEvent::InputOpened).unwrap();
            },
            lends,
        ),
        ("it starts a run", |turn, _| turn.start_child(), lends),
        (
            "a session it started takes a turn",
            |turn, jobs| start_turn(turn, &jobs.child),
            lends,
        ),
        (
            "its session is deleted",
            |turn, _| {
                let record = turn.jobs.get(&turn.job).unwrap();
                let session = record.subject.session().unwrap();
                turn.jobs.forget_session(session).unwrap();
            },
            lends,
        ),
        (
            "another session takes a turn",
            |turn, jobs| start_turn(turn, &jobs.other),
            sleeps,
        ),
        (
            "another session starts one",
            |turn, jobs| {
                let started = add_session(turn, Some(&jobs.other));
                start_turn(turn, &started);
            },
            sleeps,
        ),
        (
            "a session is added",
            |turn, _| {
                add_session(turn, None);
            },
            sleeps,
        ),
    ];

    let mut seen = Vec::new();
    for (what, change, _) in cases {
        let (turn, budgeted) = Turn::admitted().await;
        let jobs = Jobs {
            child: add_session(&turn, Some(&turn.job)),
            other: add_session(&turn, None),
        };
        let running = turn.run(budgeted, Lending::WhileWaiting);
        tokio::pin!(running);
        let woken = Arc::new(Woken::default());
        let waker = Arc::clone(&woken).into();
        assert!(running
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());

        change(&turn, &jobs);
        let woke = woken.0.load(Ordering::Relaxed);
        if woke {
            assert!(running.as_mut().now_or_never().is_none());
        }
        seen.push((what, (woke, turn.slot_free())));
    }

    assert_eq!(seen, cases.map(|(what, _, expected)| (what, expected)));
}
