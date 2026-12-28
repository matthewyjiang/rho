use std::{
    sync::LazyLock,
    time::{Duration, Instant},
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    BackgroundItem, BackgroundStatus, BackgroundWork, EndedBackgroundWork,
    SessionBackgroundEndedResponse, SessionId,
};

use super::{DaemonPhase, InFlight, LoadId, Record, Sighting, ENDED_PER_SESSION};
use crate::{
    app::{
        lost_processes::{LostEnd, LostKind, LostProcess},
        lost_subagents::{LostSubagent, SubagentEnd},
        lost_work::LostWork,
    },
    subagent::RunState,
};

const LOAD: LoadId = LoadId(0);

/// When run `n` of a piece of work started, as its tools tell it.
fn started(n: u64) -> Instant {
    static BASE: LazyLock<Instant> = LazyLock::new(Instant::now);
    *BASE + Duration::from_secs(n)
}

fn process(id: &str, status: BackgroundStatus, exit_code: Option<i32>) -> BackgroundWork {
    BackgroundWork {
        item: BackgroundItem::Process { id: id.to_owned() },
        title: format!("run {id}"),
        status,
        exit_code,
    }
}

fn subagent(session: Option<&str>, title: &str, status: BackgroundStatus) -> BackgroundWork {
    BackgroundWork {
        item: BackgroundItem::Subagent {
            run: "r1".to_owned(),
            session: session.map(SessionId::new),
        },
        title: title.to_owned(),
        status,
        exit_code: None,
    }
}

/// `work` in its first run.
fn first(work: BackgroundWork) -> Sighting {
    Sighting::new(work, started(0))
}

fn ended(work: BackgroundWork, started_at: u64, ended_at: Option<u64>) -> EndedBackgroundWork {
    EndedBackgroundWork::new(work, started_at, ended_at)
}

fn listing(work: Vec<EndedBackgroundWork>, dropped: u64) -> SessionBackgroundEndedResponse {
    SessionBackgroundEndedResponse::new(work, dropped, ENDED_PER_SESSION)
}

/// `looks` taken in by one load at unix seconds 1, 2, 3, ...; whether each
/// changed the record, and what it then lists for a loaded session.
fn observed(looks: &[Vec<Sighting>]) -> (Vec<bool>, SessionBackgroundEndedResponse) {
    let mut record = Record::default();
    let changed = (1..)
        .zip(looks)
        .map(|(now, work)| record.observe(LOAD, work, now));
    let changed = changed.collect();
    (changed, record.listing(InFlight::Running))
}

// Covers: the record keeps each run of each piece of work once, with when
// the daemon first saw it and when it saw it end: a run seen running then
// ended keeps its first sighting as its start and the latest title and
// subagent session; a run that started and ended between two looks starts
// as it ends; an ended run the tools still keep in later looks, as they do
// once its result is delivered, is not recorded again; a resumed workflow
// or followed-up subagent, run again under its id, is a run of its own;
// a run the tools keep no more before it was seen ending, as one a resume
// replaced, ended out of sight; what still runs is not listed.
// Owner: daemon ended-work record.
#[test]
fn each_run_is_recorded_once_as_the_daemon_saw_it() {
    use BackgroundStatus::{Cancelled, Completed, Failed, Lost, Running};

    /// A case's name, its looks, whether each changed the record, and what
    /// it then lists.
    type Case = (
        &'static str,
        Vec<Vec<Sighting>>,
        Vec<bool>,
        Vec<EndedBackgroundWork>,
    );
    let again = |work| Sighting::new(work, started(1));
    let cases: Vec<Case> = vec![
        (
            "seen running, then ended",
            vec![
                vec![first(subagent(None, "task", Running))],
                vec![first(subagent(Some("s1"), "titled", Running))],
                vec![first(subagent(Some("s1"), "titled", Completed))],
            ],
            vec![true, true, true],
            vec![ended(subagent(Some("s1"), "titled", Completed), 1, Some(3))],
        ),
        (
            "started and ended between looks",
            vec![vec![], vec![first(process("p1", Completed, Some(0)))]],
            vec![false, true],
            vec![ended(process("p1", Completed, Some(0)), 2, Some(2))],
        ),
        (
            "kept by the tools after it ended",
            vec![
                vec![first(process("p1", Running, None))],
                vec![first(process("p1", Cancelled, None))],
                vec![first(process("p1", Cancelled, None))],
            ],
            vec![true, true, false],
            vec![ended(process("p1", Cancelled, None), 1, Some(2))],
        ),
        (
            "run again under its id",
            vec![
                vec![first(subagent(None, "task", Running))],
                vec![first(subagent(None, "task", Failed))],
                vec![again(subagent(None, "task", Running))],
                vec![again(subagent(None, "task", Completed))],
                vec![again(subagent(None, "task", Completed))],
            ],
            vec![true, true, true, true, false],
            vec![
                ended(subagent(None, "task", Failed), 1, Some(2)),
                ended(subagent(None, "task", Completed), 3, Some(4)),
            ],
        ),
        (
            "replaced before it was seen ending",
            vec![
                vec![first(subagent(None, "task", Running))],
                vec![again(subagent(None, "task", Running))],
            ],
            vec![true, true],
            vec![ended(subagent(None, "task", Lost), 1, None)],
        ),
        (
            "still running",
            vec![
                vec![first(process("p1", Running, None))],
                vec![first(process("p1", Running, None))],
            ],
            vec![true, false],
            vec![],
        ),
    ];
    for (name, looks, changed, listed) in cases {
        assert_eq!(
            observed(&looks),
            (changed, listing(listed, /*dropped*/ 0)),
            "{name}"
        );
    }
}

// Covers: past the cap the oldest ended work is dropped and counted, and
// work the session's tools still keep after its entry was dropped is not
// recorded again, which would drop another and count it twice.
// Owner: daemon ended-work record.
#[test]
fn the_cap_drops_the_oldest_ended_work_once() {
    let finished = |n: u32| process(&format!("p{n}"), BackgroundStatus::Completed, Some(0));
    let all: Vec<_> = (0..=ENDED_PER_SESSION)
        .map(|n| first(finished(n)))
        .collect();
    let mut record = Record::default();
    for now in [1, 2] {
        record.observe(LOAD, &all, now);
    }

    let kept: Vec<_> = (1..=ENDED_PER_SESSION)
        .map(|n| ended(finished(n), 1, Some(1)))
        .collect();
    assert_eq!(
        record.listing(InFlight::Running),
        listing(kept, /*dropped*/ 1)
    );
}

// Covers: a run the daemon saw start and never saw end is lost, with no
// end time or exit code, after what ended in sight, once the load that ran
// it is gone, while another live load's runs are not; read back from the
// file with no load alive, as after the daemon died, such a run is listed
// lost, and a reopen writes it so.
// Owner: daemon ended-work record.
#[test]
fn a_run_no_live_load_has_is_lost() {
    use BackgroundStatus::{Completed, Lost, Running};

    let (old, new) = (LoadId(1), LoadId(2));
    let mut record = Record::default();
    record.observe(old, &[first(process("p1", Running, None))], 1);
    record.observe(
        new,
        &[
            first(process("p2", Running, None)),
            first(process("p3", Completed, Some(0))),
        ],
        2,
    );
    let in_sight = ended(process("p3", Completed, Some(0)), 2, Some(2));

    let unloaded = record.unload(old, DaemonPhase::Running);
    let after_unload = record.listing(InFlight::Running).work;
    let saved: Record = serde_json::from_value(serde_json::to_value(&record).unwrap()).unwrap();
    let read_back = saved.listing(InFlight::Lost).work;
    let (reopened, rewritten) = saved.reopened();
    assert_eq!(
        (
            unloaded,
            after_unload,
            read_back,
            reopened.listing(InFlight::Running).work,
            rewritten,
        ),
        (
            true,
            vec![in_sight.clone(), ended(process("p1", Lost, None), 1, None)],
            vec![
                in_sight.clone(),
                ended(process("p1", Lost, None), 1, None),
                ended(process("p2", Lost, None), 2, None),
            ],
            vec![
                in_sight,
                ended(process("p1", Lost, None), 1, None),
                ended(process("p2", Lost, None), 2, None),
            ],
            true,
        )
    );
}

/// `record` as the next daemon reads it.
fn next_daemon(record: &Record) -> Record {
    let saved: Record = serde_json::from_value(serde_json::to_value(record).unwrap()).unwrap();
    saved.reopened().0
}

// Covers: the next daemon has every process whose end the agent does not
// have, with who ended it: this daemon as it stopped, the process itself
// before that, or nobody known, as after a crash; none the agent was told
// of, none that went while the daemon ran on, and none told since.
// Owner: daemon ended-work record.
#[test]
fn the_next_daemon_has_what_the_agent_was_not_told() {
    use BackgroundStatus::{Cancelled, Completed, Running};
    use DaemonPhase::Ending;

    /// What happens to a running task `p1` until its daemon is gone.
    type Until = fn(&mut Record);
    let task = |status, exit_code| first(process("p1", status, exit_code)).untold(LostKind::Task);
    let lost = |held, end| {
        vec![LostWork::Process(LostProcess {
            id: "p1".into(),
            command: "run p1".into(),
            kind: LostKind::Task,
            held,
            end,
        })]
    };
    let cases: Vec<(&str, Until, Vec<LostWork>)> = vec![
        (
            "ended by the stop",
            |record| {
                let ended = first(process("p1", Cancelled, None)).untold(LostKind::Task);
                record.observe(LOAD, &[ended], 5);
                record.unload(LOAD, Ending);
            },
            lost(false, LostEnd::ByDaemon { at: Some(5) }),
        ),
        (
            "ended by the stop with results held",
            |record| {
                record.set_held(true);
                let ended = first(process("p1", Cancelled, None)).untold(LostKind::Task);
                record.observe(LOAD, &[ended], 5);
                record.unload(LOAD, Ending);
            },
            lost(true, LostEnd::ByDaemon { at: Some(5) }),
        ),
        (
            "ended by the stop, a hold released since",
            |record| {
                record.set_held(true);
                record.set_held(false);
                let ended = first(process("p1", Cancelled, None)).untold(LostKind::Task);
                record.observe(LOAD, &[ended], 5);
                record.unload(LOAD, Ending);
            },
            lost(false, LostEnd::ByDaemon { at: Some(5) }),
        ),
        (
            "started and lost while results were held",
            |record| {
                *record = Record::default();
                record.set_held(true);
                let started = first(process("p1", Running, None)).untold(LostKind::Task);
                record.observe(LOAD, &[started], 2);
            },
            lost(true, LostEnd::OutOfSight),
        ),
        (
            "exited just before the stop",
            |record| {
                let exited = first(process("p1", Completed, Some(3))).untold(LostKind::Task);
                record.observe(LOAD, std::slice::from_ref(&exited), 2);
                record.observe(LOAD, &[exited], 5);
                record.unload(LOAD, Ending);
            },
            lost(false, LostEnd::Exited(Some(3))),
        ),
        (
            "still ending as asked when the stop came",
            |record| {
                let ended = first(process("p1", Cancelled, None)).untold(LostKind::Task);
                record.observe(LOAD, &[ended.stop_asked(true)], 5);
                record.unload(LOAD, Ending);
            },
            lost(false, LostEnd::Stopped),
        ),
        ("crashed", |_| {}, lost(false, LostEnd::OutOfSight)),
        (
            "told of its exit",
            |record| {
                for sighting in [
                    first(process("p1", Completed, Some(0))).untold(LostKind::Task),
                    first(process("p1", Completed, Some(0))),
                ] {
                    record.observe(LOAD, &[sighting], 2);
                }
                record.unload(LOAD, Ending);
            },
            vec![],
        ),
        (
            "unloaded while the daemon ran on",
            |record| {
                record.unload(LOAD, DaemonPhase::Running);
            },
            vec![],
        ),
    ];
    for (name, until, untold) in cases {
        let mut record = Record::default();
        record.observe(LOAD, &[task(Running, None)], 1);
        until(&mut record);
        let mut next = next_daemon(&record);
        // A second restart before the agent read it.
        let again = next_daemon(&next).untold();
        let before = next.untold();
        next.tell(&before);
        assert_eq!(
            (before, again, next_daemon(&next).untold()),
            (untold.clone(), untold, vec![]),
            "{name}"
        );
    }
}

// Covers: the next daemon has every subagent whose end its parent does not
// have, as one the daemon ended, one that ended by itself before, one that
// was stopped as asked, or one lost in a crash; none the parent was told of.
// One the daemon ended is listed lost, not cancelled, as nobody stopped it.
// Owner: daemon ended-work record.
#[test]
fn the_next_daemon_has_the_subagents_the_parent_was_not_told_of() {
    use BackgroundStatus::{Cancelled, Completed, Failed, Lost, Running};

    let sighting = |status| first(subagent(/*session*/ None, "task", status));
    let untold = |status| Some(sighting(status).untold(LostKind::Task));
    // (how the daemon last saw it, if it saw it end, and what of it the next
    // daemon tells and lists)
    let cases = [
        (
            "ended by the stop",
            untold(Cancelled),
            Some(SubagentEnd::ByDaemon),
            Lost,
        ),
        ("crashed", None, Some(SubagentEnd::OutOfSight), Lost),
        (
            "finished before",
            untold(Completed),
            Some(SubagentEnd::Finished(RunState::Ok)),
            Completed,
        ),
        (
            "failed before",
            untold(Failed),
            Some(SubagentEnd::Finished(RunState::Error)),
            Failed,
        ),
        (
            "stopped as asked",
            untold(Cancelled).map(|sighting| sighting.stop_asked(true)),
            Some(SubagentEnd::Finished(RunState::Stopped)),
            Cancelled,
        ),
        ("told", Some(sighting(Completed)), None, Completed),
    ];
    for (name, seen, end, listed) in cases {
        let mut record = Record::default();
        record.observe(LOAD, &[untold(Running).unwrap()], 1);
        if let Some(seen) = seen {
            record.observe(LOAD, &[seen], 5);
            record.unload(LOAD, DaemonPhase::Ending);
        }
        let mut next = next_daemon(&record);
        let lost = next.untold();
        next.tell(&lost);
        let wanted = end.map(|end| {
            LostWork::Subagent(Box::new(LostSubagent {
                run: "r1".into(),
                task: "task".into(),
                session: None,
                held: false,
                end,
                saved: None,
            }))
        });
        let ended_at = (listed != Lost).then_some(5);
        assert_eq!(
            (
                lost,
                next_daemon(&next).untold(),
                next.listing(InFlight::Lost).work,
            ),
            (
                Vec::from_iter(wanted),
                vec![],
                vec![ended(
                    subagent(/*session*/ None, "task", listed),
                    1,
                    ended_at
                )],
            ),
            "{name}"
        );
    }
}

// Covers: an end the agent was not told of as its idle session is unloaded
// waits for the session's next turn, in this daemon and the next, and wakes
// nobody; one it was told of goes with the load. Clients see which is untold
// before the unload, after it, and until the agent is told.
// Owner: daemon ended-work record.
#[test]
fn an_untold_end_outlives_its_load() {
    let service = |id| first(process(id, BackgroundStatus::Completed, Some(0)));
    let mut record = Record::default();
    let untold = service("untold").untold(LostKind::Service);
    record.observe(LOAD, &[untold, service("told")], 1);
    let listed_untold = |record: &Record, in_flight| {
        let work = record.listing(in_flight).work.into_iter();
        work.map(|ended| ended.untold).collect::<Vec<_>>()
    };
    assert_eq!(listed_untold(&record, InFlight::Running), [true, false]);

    let kept = record.keep_untold(LOAD);
    record.unload(LOAD, DaemonPhase::Running);

    let wanted = vec![LostWork::Process(LostProcess {
        id: "untold".into(),
        command: "run untold".into(),
        kind: LostKind::Service,
        held: true,
        end: LostEnd::Exited(Some(0)),
    })];
    assert_eq!(
        (kept, next_daemon(&record).untold()),
        (wanted.clone(), wanted.clone())
    );
    assert_eq!(listed_untold(&record, InFlight::Lost), [true, false]);
    record.tell(&wanted);
    assert_eq!(listed_untold(&record, InFlight::Lost), [false, false]);
}
