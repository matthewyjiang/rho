use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::{
    JobState, PermissionMode as WireMode, SessionId, Trigger, TriggerFailure, TriggerHold,
    TriggerRun, TriggerTarget, TriggerTime, TurnId,
};

use super::{
    super::{
        limits::{LimitReached, RUNS_A_DAY},
        record::{By, Refused},
        run::{Opened, Opening, RunTurn, LATE, TRIES},
        test_support::rights_of,
    },
    Book, Checked, Destination, NewSession, Step, Undelivered, START_GAP,
};
use crate::{
    caller_context::{CallerContext, ModeCap},
    permission::PermissionMode,
};

const NOW: u64 = 1_800_000_000;
const MAX_BYTES: usize = 1_000;
const WAITS: Result<Checked, Refused> = Ok(Checked::Waits {
    item: String::new(),
});

/// A run of the trigger `name`, which has no items.
fn waits(name: &str) -> Step {
    Step::Waits {
        name: name.to_owned(),
        item: String::new(),
    }
}

fn session(name: &str) -> SessionId {
    SessionId::new(name)
}

/// A trigger named `name` that runs the check `ci` for session `home`.
fn checked(name: &str) -> Trigger {
    let target = TriggerTarget::Session {
        session: session("home"),
    };
    let mut trigger = Trigger::new(name, "Look at it.", target);
    trigger.when = Some(TriggerTime::Every { seconds: 60 });
    trigger.check = Some("ci".to_owned());
    trigger
}

/// The same, but each run gets a new session and there is no check.
fn fresh(name: &str) -> Trigger {
    let target = TriggerTarget::Workspace {
        path: PathBuf::from("/work"),
    };
    Trigger::new(name, "Look at it.", target)
}

fn add(book: &mut Book, trigger: Trigger, by: By<'_>) -> Result<(), Refused> {
    let adder = by
        .agent()
        .map(|session| rights_of(session, CallerContext::ROOT));
    book.save(
        trigger,
        PathBuf::from("/work"),
        adder.as_ref(),
        Some(""),
        NOW,
    )
}

fn book_of(triggers: impl IntoIterator<Item = Trigger>) -> Book {
    let mut book = Book::default();
    for trigger in triggers {
        add(&mut book, trigger, By::Person).unwrap();
    }
    book
}

/// The session of the run of `name`, which waits, is about to be opened.
fn opening(book: &mut Book, name: &str, now: u64) -> Opening {
    let mut runs = book.undelivered().into_iter();
    let run = runs.find(|run| run.name == name).unwrap();
    book.opening(&run, now).unwrap()
}

/// Runs the check of `name`, which prints `printed`.
fn check(book: &mut Book, name: &str, printed: &str) -> Result<Checked, Refused> {
    let Step::Check(check) = book.run(name, None, MAX_BYTES, NOW)? else {
        panic!("{name} has a check");
    };
    book.checked(&check, Ok(printed.to_owned()), MAX_BYTES, NOW)
}

/// The trigger `ci` of session `home`, with no check and this limit.
fn limited(daily_limit: Option<u32>) -> Trigger {
    let mut trigger = checked("ci");
    (trigger.check, trigger.daily_limit) = (None, daily_limit);
    trigger
}

/// Runs `ci` up to `most` times, a turn reading each run, and says how often
/// it ran before it was held.
fn ran(book: &mut Book, most: usize) -> usize {
    let runs = (0..most).take_while(|_| {
        let ran = book.run("ci", None, MAX_BYTES, NOW).is_ok();
        let home = session("home");
        let runs = book.take(&home, NOW);
        book.taken(&home, &runs);
        ran
    });
    runs.count()
}

/// The text of each run that waits for `home`, taken.
fn taken(book: &mut Book) -> Vec<String> {
    let runs = book.take(&session("home"), NOW);
    runs.into_iter().map(|run| run.text).collect()
}

// Covers: a line lost, or sent twice, when a turn ends without reading its
// run while the check finds more
// Owner: pure unit
#[test]
fn a_run_no_turn_read_waits_on_with_what_came_since() {
    let mut book = book_of([checked("ci")]);
    let home = session("home");
    assert_eq!(check(&mut book, "ci", "one\n"), WAITS);
    let runs = book.take(&home, NOW);
    assert_eq!(check(&mut book, "ci", "one\ntwo\n"), WAITS);
    book.give_back(&runs);
    let runs = book.take(&home, NOW);
    assert_eq!(runs[0].text, "one\ntwo\n");
    assert_eq!(check(&mut book, "ci", "one\ntwo\nthree\n"), WAITS);
    book.taken(&home, &runs);
    assert_eq!(taken(&mut book), ["three\n"]);
}

// Covers: a run lost when Rho stops between a turn taking it and reading it
// Owner: pure unit
#[test]
fn a_run_a_turn_had_not_read_waits_again_after_a_restart() {
    let mut book = book_of([checked("ci")]);
    check(&mut book, "ci", "one\n").unwrap();
    book.take(&session("home"), NOW);
    let saved = serde_json::to_string(&book).unwrap();
    let mut book: Book = serde_json::from_str::<Book>(&saved)
        .unwrap()
        .after_restart();
    assert_eq!(taken(&mut book), ["one\n"]);
}

// Covers: what a check brings from outside adding more triggers
// Owner: pure unit
#[test]
fn an_agent_a_trigger_woke_adds_none_until_a_person_speaks() {
    let mut book = book_of([checked("ci")]);
    let home = session("home");
    check(&mut book, "ci", "one\n").unwrap();
    let runs = book.take(&home, NOW);
    let by = By::Agent(&home);
    assert_eq!(add(&mut book, checked("more"), by), Err(Refused::Triggered));
    book.taken(&home, &runs);
    assert_eq!(add(&mut book, checked("ci"), by), Err(Refused::Triggered));
    assert_eq!(book.pause("ci", true, by, NOW), Ok(()));
    let resumed = book.pause("ci", false, by, NOW);
    assert_eq!(resumed, Err(Refused::Triggered));
    assert_eq!(book.remove("ci"), Ok(()));
    book.spoke(By::Person, &home);
    assert_eq!(add(&mut book, checked("more"), by), Ok(()));
}

// Covers: a session that a trigger's run began in passing what it brought to
// another, whose agent then adds triggers for it
// Owner: pure unit
#[test]
fn what_a_run_began_follows_the_messages_sent_from_it() {
    let mut book = book_of([checked("ci")]);
    let [home, next, last] = ["home", "next", "last"].map(session);
    check(&mut book, "ci", "one\n").unwrap();
    let runs = book.take(&home, NOW);
    book.taken(&home, &runs);
    let adds = |book: &mut Book| {
        [&next, &last].map(|at| add(book, checked("more"), By::Agent(at)).is_ok())
    };
    assert_eq!(adds(&mut book), [true, true]);
    book.spoke(By::Agent(&home), &next);
    book.spoke(By::Agent(&next), &last);
    assert_eq!(adds(&mut book), [false, false]);
    book.spoke(By::Person, &next);
    book.spoke(By::Agent(&next), &last);
    assert_eq!(adds(&mut book), [true, false]);
}

// Covers: an agent replacing a trigger that runs elsewhere by its name
// Owner: pure unit
#[test]
fn an_agent_replaces_only_a_trigger_that_runs_where_it_says() {
    let mut book = book_of([checked("ci")]);
    let other = session("other");
    let refused = add(&mut book, fresh("ci"), By::Agent(&other)).unwrap_err();
    let elsewhere = "in session home".to_owned();
    let name = "ci".to_owned();
    assert_eq!(refused, Refused::Elsewhere { name, elsewhere });
    assert_eq!(add(&mut book, checked("ci"), By::Agent(&other)), Ok(()));
    assert_eq!(add(&mut book, fresh("ci"), By::Person), Ok(()));
}

// Covers: a trigger saved that can never run, or runs too often
// Owner: pure unit
#[test]
fn a_trigger_that_makes_no_sense_is_refused() {
    type Change = fn(&mut Trigger);
    let with = |change: Change| {
        let mut trigger = checked("ci");
        change(&mut trigger);
        add(&mut Book::default(), trigger, By::Person)
    };
    for allowed in [1, 1440] {
        assert_eq!(
            add(&mut Book::default(), limited(Some(allowed)), By::Person),
            Ok(())
        );
    }
    let keeps_its_own = || Refused::KeepsItsOwn(session("home"));
    let cases: [(Change, Refused); 10] = [
        (|trigger| trigger.name = " ci".into(), Refused::Name),
        (|trigger| trigger.name = "a\nb".into(), Refused::Name),
        (|trigger| trigger.prompt = "\n".into(), Refused::NoPrompt),
        (
            |trigger| trigger.when = Some(TriggerTime::Every { seconds: 59 }),
            Refused::TooOften,
        ),
        (
            |trigger| trigger.when = Some(TriggerTime::Daily { at: "9 am".into() }),
            Refused::TimeOfDay("9 am".into()),
        ),
        (|trigger| trigger.daily_limit = Some(0), Refused::DailyLimit),
        (
            |trigger| trigger.daily_limit = Some(1441),
            Refused::DailyLimit,
        ),
        (
            |trigger| trigger.agent = Some("reviewer".into()),
            keeps_its_own(),
        ),
        (
            |trigger| trigger.permission_mode = Some(WireMode::Plan),
            keeps_its_own(),
        ),
        (
            |trigger| {
                trigger.target = fresh("ci").target;
                trigger.permission_mode = Some(WireMode::Unknown);
            },
            Refused::UnknownMode,
        ),
    ];
    for (change, refused) in cases {
        assert_eq!(with(change), Err(refused));
    }
}

// Covers: a check that fails or repeats itself waking its session, and new
// lines forgotten because the day's runs were used up
// Owner: pure unit
#[test]
fn only_new_lines_of_a_check_that_worked_make_a_run() {
    let mut book = book_of([checked("ci")]);
    let Ok(Step::Check(failing)) = book.run("ci", None, MAX_BYTES, NOW) else {
        panic!("ci has a check");
    };
    let failed = book.checked(&failing, Err("exit status: 1".into()), MAX_BYTES, NOW);
    assert_eq!(failed, Err(Refused::Check("exit status: 1".into())));
    let held = book.listed(NOW, &chrono::Utc, |_| None).triggers[0]
        .held
        .clone();
    let message = "exit status: 1".to_owned();
    assert_eq!(held, Some(TriggerHold::CheckFailed { message }));

    let home = session("home");
    for run in 0..RUNS_A_DAY {
        let line = format!("line {run}\n");
        assert_eq!(check(&mut book, "ci", &line), WAITS);
        let runs = book.take(&home, NOW);
        book.taken(&home, &runs);
        // At the limit nothing runs, new or not.
        if run + 1 < RUNS_A_DAY {
            assert_eq!(check(&mut book, "ci", &line), Ok(Checked::Nothing));
        }
    }
    let tomorrow = NOW + 24 * 60 * 60;
    let limit = Refused::Limit(LimitReached::Runs {
        limit: RUNS_A_DAY,
        until: tomorrow,
    });
    assert_eq!(check(&mut book, "ci", "late\n"), Err(limit));
    let printed = Ok("late\n".to_owned());
    let checked = book.checked(&failing, printed, MAX_BYTES, tomorrow);
    assert_eq!((checked, taken(&mut book)), (WAITS, vec!["late\n".into()]));
}

// Covers: a session that can't take its run opened over and over, and a new
// one opened beside it
// Owner: pure unit
#[test]
fn a_run_opens_its_session_once() {
    let mut book = book_of([fresh("daily")]);
    let new = Destination::New {
        session: NewSession {
            folder: PathBuf::from("/work"),
            agent: None,
            permission_mode: None,
            parent: None,
            max_mode: None,
        },
        last: None,
    };
    book.run("daily", None, MAX_BYTES, NOW).unwrap();
    assert_eq!(book.undelivered()[0].to, new);
    let under_way = opening(&mut book, "daily", NOW);
    assert_eq!(book.undelivered(), []);
    book.opened("daily", under_way, Opened::Session(session("first")), NOW);
    assert_eq!(book.undelivered(), []);
    book.run("daily", None, MAX_BYTES, NOW).unwrap();
    let again = Destination::Session(session("first"));
    assert_eq!(book.undelivered()[0].to, again);
}

// Covers: a client unable to tell a run that waits for a person, or one
// that waits its turn
// Owner: pure unit
#[test]
fn the_list_says_how_the_last_run_stands_now() {
    let mut book = book_of([checked("ci")]);
    let home = session("home");
    check(&mut book, "ci", "one\n").unwrap();
    let runs = book.take(&home, NOW);
    book.taken(&home, &runs);
    check(&mut book, "ci", "two\n").unwrap();
    let list = book.listed(NOW, &chrono::Utc, |_| Some(JobState::WaitingForInput));
    let ci = &list.triggers[0];
    let last = TriggerRun::new(NOW, /*due*/ None, home, JobState::WaitingForInput);
    assert_eq!(
        (&ci.last_run, &ci.held),
        (&Some(last), &Some(TriggerHold::Waiting))
    );
}

// Covers: triggers left behind by the session that was deleted
// Owner: pure unit
#[test]
fn a_deleted_session_takes_its_triggers_along() {
    let mut book = book_of([checked("in-it"), fresh("a-persons")]);
    let home = session("home");
    add(&mut book, fresh("its-agents"), By::Agent(&home)).unwrap();
    book.forget(&home, NOW);
    let left = book.listed(NOW, &chrono::Utc, |_| None).triggers;
    let names: Vec<_> = left.iter().map(|left| left.trigger.name.as_str()).collect();
    assert_eq!(names, ["a-persons"]);
    assert!(book.sessions().is_empty());
}

// Covers: ending what a session's agent set up taking a person's trigger on the
// session along, or letting an agent that a trigger woke add more
// Owner: pure unit
#[test]
fn ending_an_agents_triggers_keeps_a_persons_and_the_guard() {
    let mut book = book_of([checked("a-persons")]);
    let home = session("home");
    add(&mut book, fresh("its-agents"), By::Agent(&home)).unwrap();
    check(&mut book, "a-persons", "one\n").unwrap();
    assert_eq!(book.take(&home, NOW).len(), 1);
    book.end_added_by(&home);
    let left = book.listed(NOW, &chrono::Utc, |_| None).triggers;
    let names: Vec<_> = left.iter().map(|left| left.trigger.name.as_str()).collect();
    assert_eq!(names, ["a-persons"]);
    let another = add(&mut book, fresh("another"), By::Agent(&home));
    assert!(matches!(another, Err(Refused::Triggered)), "{another:?}");
}

// Covers: a run lost, or stuck on a session that is gone, when the one opened
// for it closed before it read anything; and one held back by a later check
// Owner: pure unit
#[test]
fn a_run_outlives_the_session_opened_for_it() {
    let mut trigger = fresh("ci");
    trigger.check = Some("ci".to_owned());
    let mut book = book_of([trigger]);
    check(&mut book, "ci", "one\n").unwrap();
    let Ok(Step::Check(failing)) = book.run("ci", None, MAX_BYTES, NOW) else {
        panic!("ci has a check");
    };
    let failed = book.checked(&failing, Err("no network".into()), MAX_BYTES, NOW);
    assert!(failed.is_err());
    assert_eq!(book.undelivered().len(), 1);

    let first = session("first");
    let under_way = opening(&mut book, "ci", NOW);
    book.opened("ci", under_way, Opened::Session(first.clone()), NOW);
    let runs = book.take(&first, NOW);
    book.give_back(&runs);
    book.forget(&first, NOW);
    // Not at once: the next session may close the same way.
    assert_eq!(book.undelivered(), []);
    check(&mut book, "ci", "two\n").unwrap();
    let waiting = book.undelivered();
    assert!(
        matches!(
            waiting[..],
            [Undelivered {
                to: Destination::New { .. },
                ..
            }]
        ),
        "{waiting:?}"
    );
    let second = session("second");
    let under_way = opening(&mut book, "ci", NOW);
    book.opened("ci", under_way, Opened::Session(second.clone()), NOW);
    assert_eq!(book.take(&second, NOW)[0].text, "one\ntwo\n");
}

// Covers: a run that waits going to a session opened as its trigger was
// before, also once another joined it, or what it brought lost; and one that
// could not be opened waiting on once its trigger is put right
// Owner: pure unit
#[test]
fn a_run_that_waits_gets_a_session_as_its_trigger_now_says() {
    let mut book = book_of([fresh("ci")]);
    book.run("ci", Some("one"), MAX_BYTES, NOW).unwrap();
    let under_way = opening(&mut book, "ci", NOW);
    book.opened("ci", under_way, Opened::Session(session("first")), NOW);
    add(&mut book, fresh("ci"), By::Person).unwrap();
    assert_eq!(book.undelivered(), []);

    let mut in_plan = fresh("ci");
    in_plan.permission_mode = Some(WireMode::Plan);
    let mut joined = book.clone();
    joined.run("ci", None, MAX_BYTES, NOW).unwrap();
    for mut book in [book, joined] {
        add(&mut book, in_plan.clone(), By::Person).unwrap();
        assert_eq!(book.take(&session("first"), NOW), []);
        assert_eq!(book.undelivered().len(), 1);
        let under_way = opening(&mut book, "ci", NOW);
        let mut failed = book.clone();
        book.opened("ci", under_way, Opened::Session(session("second")), NOW);
        assert_eq!(book.take(&session("second"), NOW)[0].text, "one\n");

        failed.opened("ci", under_way, Opened::Failed("no such agent".into()), NOW);
        add(&mut failed, in_plan.clone(), By::Person).unwrap();
        let again = |book: &Book| book.clone().run("ci", None, MAX_BYTES, NOW).is_ok();
        assert!(!again(&failed));
        add(&mut failed, fresh("ci"), By::Person).unwrap();
        assert!(again(&failed));
    }
}

// Covers: everything there is sent as news by a check moved to another folder,
// or by one that still ran in the old folder as it moved
// Owner: pure unit
#[test]
fn a_check_that_moves_runs_first_again() {
    let mut book = book_of([checked("ci")]);
    let Ok(Step::Check(running)) = book.run("ci", None, MAX_BYTES, NOW) else {
        panic!("ci has a check");
    };
    let mut moved = fresh("ci");
    moved.check = Some("ci".to_owned());
    assert_eq!(book.admit(&checked("ci"), By::Person), Ok(false));
    assert_eq!(book.admit(&moved, By::Person), Ok(true));
    let there = PathBuf::from("/elsewhere");
    book.save(moved, there, /*adder*/ None, Some("here\n"), NOW)
        .unwrap();
    let late = book.checked(&running, Ok("there\n".into()), MAX_BYTES, NOW);
    assert_eq!(late, Ok(Checked::Nothing));
}

// Covers: a run stuck for good on a cause since fixed, as the lines its check
// prints again are no news
// Owner: pure unit
#[test]
fn a_run_not_opened_is_tried_again_though_its_check_finds_nothing_new() {
    let mut book = book_of([checked("ci")]);
    check(&mut book, "ci", "one\n").unwrap();
    let under_way = opening(&mut book, "ci", NOW);
    book.opened("ci", under_way, Opened::Failed("no config".into()), NOW);
    assert_eq!(book.undelivered(), []);
    book.end_wait("ci");
    assert_eq!(check(&mut book, "ci", "one\n"), WAITS);
    assert_eq!(book.undelivered().len(), 1);
    assert_eq!(taken(&mut book), ["one\n"]);
    // A turn has it: nothing to try.
    assert_eq!(check(&mut book, "ci", "one\n"), Ok(Checked::Nothing));
}

// Covers: what a check found lost, or tried at once, when the session of the
// run before fails to open while it runs
// Owner: pure unit
#[test]
fn a_check_that_ends_after_a_failed_opening_adds_to_the_run_that_waits() {
    let mut book = book_of([checked("ci")]);
    check(&mut book, "ci", "one\n").unwrap();
    let under_way = opening(&mut book, "ci", NOW);
    let Ok(Step::Check(running)) = book.run("ci", None, MAX_BYTES, NOW) else {
        panic!("ci has a check");
    };
    book.opened("ci", under_way, Opened::Failed("no config".into()), NOW);
    let printed = Ok("one\ntwo\n".to_owned());
    let found = book.checked(&running, printed, MAX_BYTES, NOW);
    assert_eq!(found, WAITS);
    assert_eq!(book.undelivered(), []);
    let again = book.run("ci", None, MAX_BYTES, NOW);
    assert_eq!(again, Err(Refused::TriedLater { seconds: 60 }));
    assert_eq!(taken(&mut book), ["one\ntwo\n"]);
}

// Covers: a trigger held for a day by a session that could not be opened, or
// one that tries to open it each minute for ever
// Owner: pure unit
#[test]
fn a_session_that_does_not_open_is_tried_less_and_less_and_counts_for_nothing() {
    tries_less_and_less(/*every*/ 1);
    // Its next time is far off, which must not hold back the next try.
    tries_less_and_less(/*every*/ 24 * 60);
}

/// Checks that for a trigger that runs every so many minutes.
fn tries_less_and_less(every: u64) {
    let mut trigger = fresh("ci");
    trigger.when = Some(TriggerTime::Every {
        seconds: every * 60,
    });
    trigger.daily_limit = Some(1);
    let mut book = book_of([trigger]);
    let mut now = NOW;
    let mut minutes = Vec::new();
    // Looks each minute, and fails each try.
    let tried = |book: &mut Book, now: &mut u64| {
        let since = *now;
        loop {
            *now += 60;
            if book.look(*now, &chrono::Utc).0.is_some() {
                return ((*now - since) / 60, opening(book, "ci", *now));
            }
        }
    };
    for _ in 0..9 {
        let (waited, under_way) = tried(&mut book, &mut now);
        minutes.push(waited);
        book.opened("ci", under_way, Opened::Failed("no config".into()), now);
    }
    assert_eq!(minutes, [every, 1, 2, 4, 8, 16, 32, 60, 60]);

    // A clock set back a day doesn't make that a day longer.
    let set_back = book.clone().look(now - 24 * 60 * 60, &chrono::Utc);
    assert!(set_back.0.is_some());

    let run = |book: &mut Book| book.run("ci", None, MAX_BYTES, now).map(|_| ());
    assert_eq!(run(&mut book), Err(Refused::TriedLater { seconds: 3600 }));
    book.end_wait("ci");
    // Though the check a person's run starts with may then fail.
    let retried = book.clone().look(now + START_GAP, &chrono::Utc);
    assert!(retried.0.is_some());
    run(&mut book).unwrap();
    let under_way = opening(&mut book, "ci", now);
    // It counts once its session opens, also when Rho stopped meanwhile.
    let mut stopped = restarted(&book);
    let again = opening(&mut stopped, "ci", now);
    for (mut book, under_way) in [(stopped, again), (book, under_way)] {
        book.opened("ci", under_way, Opened::Session(session("new")), now);
        let runs = book.take(&session("new"), now);
        book.taken(&session("new"), &runs);
        let held = LimitReached::Runs {
            limit: 1,
            until: now + 24 * 60 * 60,
        };
        assert_eq!(run(&mut book), Err(Refused::Limit(held)));
    }
}

// Covers: a failed run forgotten once the next one works or Rho restarts, one
// that was continued after a restart shown as failed, and a new session not
// told that the work before it may be half done
// Owner: pure unit
#[test]
fn a_run_whose_turn_failed_is_shown_for_a_day_and_told_to_the_next() {
    let (first, second) = (session("first"), session("second"));
    let hour = 60 * 60;
    let read = |book: &mut Book, by: &SessionId, now: u64| {
        book.run("ci", None, MAX_BYTES, now).unwrap();
        let under_way = opening(book, "ci", now);
        book.opened("ci", under_way, Opened::Session(by.clone()), now);
        let runs = book.take(by, now);
        book.taken(by, &runs);
        runs[0].unfinished.clone()
    };
    let shown = |book: &Book, now: u64| {
        let list = book.listed(now, &chrono::Utc, |_| None);
        list.triggers[0].last_failure.clone()
    };
    let failure = Some(TriggerFailure::new(NOW, first.clone()));
    let cases: [(&[RunTurn], _); 4] = [
        (&[RunTurn::Done], None),
        (&[RunTurn::Failed], failure.clone()),
        // A person who goes on in its session doesn't undo it.
        (&[RunTurn::Failed, RunTurn::Done], failure.clone()),
        (&[cut_off("turn")], failure),
    ];
    for (ends, failure) in cases {
        let mut book = book_of([fresh("ci")]);
        read(&mut book, &first, NOW);
        for end in ends {
            book.turn_ended(&first, end);
            book = restarted(&book);
        }
        let told = read(&mut book, &second, NOW + hour);
        // Continued after a stop of Rho, it takes back only its own failure.
        book.turn_ended(&second, &cut_off("next"));
        book.continued(&TurnId::new("next"));
        book.turn_ended(&second, &RunTurn::Done);
        assert_eq!(told, failure.clone().map(|run| run.session), "{ends:?}");
        assert_eq!(shown(&book, NOW + 23 * hour), failure, "{ends:?}");
        assert_eq!(shown(&book, NOW + 24 * hour), None, "{ends:?}");
        // The one that worked is the last one now.
        assert_eq!(read(&mut book, &first, NOW + 2 * hour), None, "{ends:?}");
    }
}

fn cut_off(turn: &str) -> RunTurn {
    RunTurn::CutOff(TurnId::new(turn))
}

// Covers: a run that a stop of Rho cut off taken for finished as another
// trigger's run in its session finishes, and one that Rho continued shown as
// failed, as the turn that continues it takes the next run
// Owner: pure unit
#[test]
fn only_its_own_continuation_undoes_a_run_cut_off() {
    let home = session("home");
    let read = |book: &mut Book, name: &str, now: u64| {
        book.run(name, None, MAX_BYTES, now).unwrap();
        let runs = book.take(&home, now);
        book.taken(&home, &runs);
    };
    let failed_at = |book: &Book| {
        let list = book.listed(NOW + 3, &chrono::Utc, |_| None);
        list.triggers[0].last_failure.as_ref().map(|run| run.at)
    };
    let mut other = limited(None);
    other.name = "other".into();
    let mut book = book_of([limited(None), other]);
    read(&mut book, "ci", NOW);
    book.turn_ended(&home, &cut_off("first"));

    let mut unrelated = restarted(&book);
    read(&mut unrelated, "other", NOW + 1);
    unrelated.turn_ended(&home, &RunTurn::Done);
    assert_eq!(failed_at(&unrelated), Some(NOW));

    for (ends, failed) in [
        (RunTurn::Done, None),
        (RunTurn::Failed, Some(NOW + 1)),
        (cut_off("second"), Some(NOW + 1)),
    ] {
        let mut continued = restarted(&book);
        continued.continued(&TurnId::new("first"));
        read(&mut continued, "ci", NOW + 1);
        continued.turn_ended(&home, &ends);
        assert_eq!(failed_at(&continued), failed, "{ends:?}");
    }
}

/// `book` as Rho has it after a restart.
fn restarted(book: &Book) -> Book {
    let saved = serde_json::to_string(book).unwrap();
    serde_json::from_str::<Book>(&saved)
        .unwrap()
        .after_restart()
}

/// Looks at `now` and every second after it for a while, running each check
/// at once, and says when a trigger started.
fn starts(book: &mut Book, now: u64) -> Vec<u64> {
    let mut starts = Vec::new();
    for now in now..now + 30 {
        let before = book.started;
        if let (Some(Step::Check(check)), _) = book.look(now, &chrono::Utc) {
            book.check_ended(&check);
            let printed = Ok("new\n".to_owned());
            assert_eq!(book.checked(&check, printed, MAX_BYTES, now), WAITS);
        }
        if book.started != before {
            starts.push(now);
        }
    }
    starts
}

/// When each run waiting for `home` was due, taken by a turn at `now`.
fn dues(book: &mut Book, now: u64) -> Vec<Option<u64>> {
    let home = session("home");
    let runs = book.take(&home, now);
    book.taken(&home, &runs);
    runs.into_iter().map(|run| run.due).collect()
}

// Covers: a trigger that runs never, or once for each time it missed, after
// Rho was off
// Owner: pure unit
#[test]
fn times_missed_while_rho_was_off_make_one_run() {
    // NOW is 08:00 UTC. Off until 10:30, three days on.
    let back = NOW + 3 * 24 * 60 * 60 + 150 * 60;
    let hourly = TriggerTime::Every { seconds: 60 * 60 };
    let daily = TriggerTime::Daily { at: "09:00".into() };
    for (when, due) in [(hourly, back - 30 * 60), (daily, back - 90 * 60)] {
        for check in [None, Some("ci".to_owned())] {
            let mut trigger = checked("ci");
            (trigger.when, trigger.check) = (Some(when.clone()), check);
            let mut paused = trigger.clone();
            (paused.name, paused.paused) = ("paused".into(), true);
            let mut book = restarted(&book_of([trigger.clone(), paused]));
            assert_eq!(starts(&mut book, back), [back], "{trigger:?}");
            // Restarted again before its session took it.
            let mut book = restarted(&book);
            let later = back + 60;
            assert!(starts(&mut book, later).is_empty(), "{trigger:?}");
            assert_eq!(dues(&mut book, later), [Some(due)], "{trigger:?}");
            let last = book.listed(later, &chrono::Utc, |_| Some(JobState::Running));
            let last = last.triggers[0].last_run.clone().unwrap();
            assert_eq!((last.at, last.due), (later, Some(due)), "{trigger:?}");
        }
    }
}

// Covers: a run lost when Rho stops while its check runs
// Owner: pure unit
#[test]
fn a_check_rho_stopped_during_runs_again() {
    let mut book = book_of([checked("ci")]);
    let due = NOW + 60;
    assert!(book.look(due, &chrono::Utc).0.is_some());
    assert!(book.look(due + 5, &chrono::Utc).0.is_none());
    let mut book = restarted(&book);
    assert_eq!(starts(&mut book, due + 10), [due + 10]);
}

// Covers: triggers due together opening sessions and calling models at once,
// and the wait for each other making them late
// Owner: pure unit
#[test]
fn triggers_due_together_start_one_after_another() {
    let mut book = book_of(["a", "b", "c"].map(checked));
    let due = NOW + 60;
    let expected = [due, due + START_GAP, due + 2 * START_GAP];
    assert_eq!(starts(&mut book, due), expected);
    let mut late = book.clone();
    assert_eq!(dues(&mut book, due + LATE), [None; 3]);
    assert_eq!(dues(&mut late, due + LATE + 1), [Some(due); 3]);
}

// Covers: a run that brings Rho down doing so at each start, or one dropped
// for restarts it had no part in
// Owner: pure unit
#[test]
fn a_run_that_brings_rho_down_is_given_up() {
    let home = session("home");
    let mut book = book_of([checked("ci")]);
    check(&mut book, "ci", "one\n").unwrap();
    // It waits through restarts, and is handed over and given back.
    for _ in 0..2 * TRIES {
        let under_way = opening(&mut book, "ci", NOW);
        book.opened("ci", under_way, Opened::Busy, NOW);
        let runs = book.take(&home, NOW);
        book.give_back(&runs);
        book = restarted(&book);
    }
    for _ in 0..TRIES {
        assert!(book.waits("ci", ""));
        book.take(&home, NOW);
        book = restarted(&book);
    }
    assert!(!book.waits("ci", ""));
    let list = book.listed(NOW, &chrono::Utc, |_| None);
    let held = &list.triggers[0].held;
    assert!(
        matches!(held, Some(TriggerHold::NotOpened { .. })),
        "{held:?}"
    );
    // The next run is a new one.
    check(&mut book, "ci", "two\n").unwrap();
    assert_eq!(taken(&mut book), ["two\n"]);
}

// Covers: a run sent twice when the session opened for it takes it before
// the opening is heard of
// Owner: pure unit
#[test]
fn a_run_taken_as_its_session_opens_is_sent_once() {
    let home = session("home");
    let mut book = book_of([checked("ci")]);
    check(&mut book, "ci", "one\n").unwrap();
    let under_way = opening(&mut book, "ci", NOW);
    let runs = book.take(&home, NOW);
    book.opened("ci", under_way, Opened::Session(home.clone()), NOW);
    book.taken(&home, &runs);
    assert!(taken(&mut book).is_empty());
}

// Covers: a trigger held at another limit than the one a person set, or held
// on though they raised it
// Owner: pure unit
#[test]
fn a_trigger_runs_as_often_as_a_person_lets_it() {
    let mut book = book_of([limited(Some(60))]);
    assert_eq!(ran(&mut book, 100), 60);
    let look = |book: &Book| book.clone().look(NOW + 60, &chrono::Utc).0;
    assert_eq!(look(&book), None);
    add(&mut book, limited(Some(70)), By::Person).unwrap();
    assert_eq!(look(&book), Some(waits("ci")));
    assert_eq!(ran(&mut book, 100), 10);
    add(&mut book, limited(Some(80)), By::Person).unwrap();
    add(&mut book, limited(Some(65)), By::Person).unwrap();
    assert_eq!(ran(&mut book, 100), 0);
}

/// The trigger `ci`, run each day at 09:00 in a new session, once a day, as
/// added at 08:00.
fn once_a_day() -> Book {
    let mut trigger = fresh("ci");
    trigger.when = Some(TriggerTime::Daily { at: "09:00".into() });
    trigger.check = Some("ci".into());
    trigger.daily_limit = Some(1);
    book_of([trigger])
}

const HOUR: u64 = 60 * 60;

/// Looks at `now`, and has the check that starts then, if one does, end 5
/// seconds later with something new. Whether the run waits for a session.
fn runs_at(book: &mut Book, now: u64) -> bool {
    let (Some(Step::Check(check)), _) = book.look(now, &chrono::Utc) else {
        return false;
    };
    book.check_ended(&check);
    let printed = Ok(format!("at {now}\n"));
    book.checked(&check, printed, MAX_BYTES, now + 5) == WAITS
}

// Covers: a daily run skipped because the one of the day before was late, by
// its check, for hours, or as its session could not be opened
// Owner: pure unit
#[test]
fn a_late_run_does_not_hold_the_next_one() {
    let mut book = once_a_day();
    let nine = NOW + HOUR;
    let new = session("new");
    for (day, late) in [0, 6 * HOUR, 0, 0].into_iter().enumerate() {
        let now = nine + day as u64 * 24 * HOUR + late;
        assert!(runs_at(&mut book, now), "day {day}");
        let mut under_way = opening(&mut book, "ci", now + 5);
        if day == 2 {
            book.opened("ci", under_way, Opened::Failed("no config".into()), now + 5);
            let retried = book.look(now + 6 * HOUR, &chrono::Utc).0;
            assert_eq!(retried, Some(waits("ci")));
            under_way = opening(&mut book, "ci", now + 6 * HOUR);
        }
        book.opened(
            "ci",
            under_way,
            Opened::Session(new.clone()),
            now + 6 * HOUR,
        );
        let runs = book.take(&new, now + 6 * HOUR);
        book.taken(&new, &runs);
    }
}

// Covers: a trigger whose sessions always close early running past its limit,
// as each run that joins the one held counts for the day that one was due
// Owner: pure unit
#[test]
fn a_run_that_joins_a_held_one_counts_for_its_own_day() {
    let mut book = once_a_day();
    let new = session("new");
    for day in 0..2 {
        let now = NOW + HOUR + day * 24 * HOUR;
        assert!(runs_at(&mut book, now), "day {day}");
        let under_way = opening(&mut book, "ci", now + 5);
        book.opened("ci", under_way, Opened::Session(new.clone()), now + 5);
        book.forget(&new, NOW);
        let again = book.run("ci", None, MAX_BYTES, now + HOUR).map(|_| ());
        let held = LimitReached::Runs {
            limit: 1,
            until: now + 24 * HOUR,
        };
        assert_eq!(again, Err(Refused::Limit(held)), "day {day}");
    }
}

// Covers: an agent setting how often a trigger runs
// Owner: pure unit
#[test]
fn only_a_person_sets_a_daily_limit() {
    let home = session("home");
    for limit in [60, 10] {
        let by = |by| add(&mut Book::default(), limited(Some(limit)), by);
        assert_eq!(by(By::Agent(&home)), Err(Refused::PersonSetsLimit));
        assert_eq!(by(By::Person), Ok(()));
    }
}

// Covers: a trigger an agent replaced keeping the limit a person set for the
// one before, or starting its day again
// Owner: pure unit
#[test]
fn a_replaced_trigger_is_back_at_the_normal_limit() {
    // Not of the session the runs went to, which may change none until a
    // person speaks.
    let other = session("other");
    let normal = RUNS_A_DAY as usize;
    for by in [By::Agent(&other), By::Person] {
        let mut book = book_of([limited(Some(200))]);
        ran(&mut book, normal - 1);
        add(&mut book, limited(None), by).unwrap();
        assert_eq!(book.saved("ci").unwrap().trigger, limited(None));
        assert_eq!(ran(&mut book, 100), 1, "{by:?}");
    }
}

// Covers: a limit a person set lost by pausing the trigger and resuming it
// Owner: pure unit
#[test]
fn a_pause_keeps_the_daily_limit() {
    let home = session("home");
    let mut book = book_of([limited(Some(60))]);
    for by in [By::Person, By::Agent(&home)] {
        for paused in [true, false] {
            book.pause("ci", paused, by, NOW).unwrap();
            let daily_limit = book.saved("ci").unwrap().trigger.daily_limit;
            assert_eq!(daily_limit, Some(60), "{by:?} {paused}");
        }
    }
}

// Covers: a state file of a Rho before daily limits not read, or one of a
// normal trigger written with what that Rho doesn't know
// Owner: pure unit
#[test]
fn a_normal_trigger_is_saved_and_listed_as_before_daily_limits() {
    let trigger = serde_json::json!({
        "name": "ci",
        "prompt": "Look at it.",
        "when": {"kind": "every", "seconds": 60},
        "target": {"kind": "session", "session": "home"},
    });
    let state = serde_json::json!({"triggers": [{
        "trigger": trigger,
        "folder": "/work",
        "since": NOW,
        "seen": [],
        "runs": [],
    }]});
    let book: Book = serde_json::from_value(state.clone()).unwrap();
    assert_eq!(book, book_of([limited(None)]));
    assert_eq!(serde_json::to_value(&book).unwrap(), state);
    let list = book.listed(NOW, &chrono::Utc, |_| None);
    let list = serde_json::to_value(list).unwrap();
    assert_eq!(list["triggers"][0]["trigger"], trigger);
}

// Covers: what a person allowed a run of counting for the same trigger, added
// again by the same session in a more permissive mode while they were asked
// Owner: pure unit
#[test]
fn an_approval_does_not_cover_a_more_permissive_mode() {
    let mut book = Book::default();
    let mut adder = rights_of(&session("home"), CallerContext::ROOT);
    let mut add_as = |mode| {
        adder.mode = ModeCap(mode);
        let folder = PathBuf::from("/work");
        book.save(
            fresh("ci"),
            folder,
            Some(&adder),
            /*printed*/ None,
            NOW,
        )
        .unwrap();
        book.saved("ci").unwrap()
    };
    let allowed = add_as(PermissionMode::Supervised);
    let now = add_as(PermissionMode::Bypass);
    assert_eq!(book.is_still(&allowed), Err(Refused::Changed("ci".into())));
    assert_eq!(book.is_still(&now), Ok(()));
}

// Covers: a run of a trigger that was replaced read in the session opened for
// what it was before, in the mode of whoever added that; a session lost to a
// change that leaves who added it and the mode
// Owner: pure unit
#[test]
fn a_replaced_triggers_run_gets_a_session_opened_for_what_it_is_now() {
    let home = session("home");
    let before = session("before");
    let agent = By::Agent(&home);
    for (first, second) in [(By::Person, agent), (agent, By::Person)] {
        let mut book = Book::default();
        add(&mut book, fresh("ci"), first).unwrap();
        book.run("ci", None, MAX_BYTES, NOW).unwrap();
        let under_way = opening(&mut book, "ci", NOW);
        book.opened("ci", under_way, Opened::Session(before.clone()), NOW);
        let mut reworded = fresh("ci");
        reworded.prompt = "Look again.".to_owned();
        add(&mut book, reworded, first).unwrap();
        assert_eq!(book.destinations("ci"), std::slice::from_ref(&before));

        add(&mut book, fresh("ci"), second).unwrap();
        assert_eq!(book.take(&before, NOW), []);
        let Destination::New {
            session: NewSession { parent, .. },
            ..
        } = &book.undelivered()[0].to
        else {
            panic!("it goes to {:?}", book.destinations("ci"));
        };
        assert_eq!(parent.as_ref(), second.agent());
    }
}

// Covers: a session whose opening began before its trigger was replaced taken
// for the run since, or that run stuck, opened twice or told to wait by it,
// also when the trigger is again what it was then; a busy session not opened
// again
// Owner: pure unit
#[test]
fn what_comes_of_an_opening_before_a_replacement_is_nothing_to_the_run() {
    let home = session("home");
    let (before, after) = (session("before"), session("after"));
    let mut book = Book::default();
    add(&mut book, fresh("ci"), By::Person).unwrap();
    book.run("ci", None, MAX_BYTES, NOW).unwrap();
    let seen = book.undelivered().remove(0);
    let old = opening(&mut book, "ci", NOW);
    let ignores_old = |book: &mut Book| {
        let as_it_was = book.clone();
        for ended in [
            Opened::Session(before.clone()),
            Opened::Failed("no config".into()),
            Opened::Busy,
        ] {
            assert!(!book.opened("ci", old, ended, NOW));
            book.retry("ci", old);
            assert_eq!(*book, as_it_was);
        }
    };
    add(&mut book, fresh("ci"), By::Agent(&home)).unwrap();
    // One that was only looked at before is not opened at all.
    assert_eq!(book.opening(&seen, NOW), None);
    ignores_old(&mut book);
    add(&mut book, fresh("ci"), By::Person).unwrap();
    let new = opening(&mut book, "ci", NOW);
    ignores_old(&mut book);

    assert!(book.opened("ci", new, Opened::Busy, NOW));
    assert_eq!(book.undelivered(), []);
    book.retry("ci", new);
    let again = opening(&mut book, "ci", NOW);
    assert!(book.opened("ci", again, Opened::Session(after.clone()), NOW));
    assert_eq!(book.take(&after, NOW).len(), 1);
}

// Covers: a trigger replaced while a turn has its run: the run given back to
// the session it was opened for before, or one that turn read sent again or
// not listed as the last
// Owner: pure unit
#[test]
fn a_turn_that_has_the_run_of_a_replaced_trigger_ends_it_or_gives_it_back() {
    let home = session("home");
    let before = session("before");
    let mut book = Book::default();
    add(&mut book, fresh("ci"), By::Person).unwrap();
    book.run("ci", None, MAX_BYTES, NOW).unwrap();
    let under_way = opening(&mut book, "ci", NOW);
    book.opened("ci", under_way, Opened::Session(before.clone()), NOW);
    let runs = book.take(&before, NOW);
    assert_eq!(runs.len(), 1);
    add(&mut book, fresh("ci"), By::Agent(&home)).unwrap();

    let mut read = book.clone();
    read.taken(&before, &runs);
    let list = read.listed(NOW, &chrono::Utc, |_| Some(JobState::Running));
    let last = TriggerRun::new(NOW, /*due*/ None, before.clone(), JobState::Running);
    assert_eq!(list.triggers[0].last_run, Some(last));
    assert_eq!((read.waits("ci", ""), read.undelivered()), (false, vec![]));

    let limited = Destination::New {
        session: NewSession {
            folder: PathBuf::from("/work"),
            agent: None,
            permission_mode: None,
            parent: Some(home),
            max_mode: Some(ModeCap(PermissionMode::Supervised)),
        },
        last: None,
    };
    // Rho stopped during the turn, or the turn failed or was cancelled.
    let stopped = restarted(&book);
    book.give_back(&runs);
    for mut book in [stopped, book] {
        assert_eq!(book.take(&before, NOW), []);
        assert_eq!(book.undelivered()[0].to, limited);
    }
}

// Covers: a paused timestamp or failed poll consuming the sole result,
// a racing manual check appending a second result, and overbooking on restart
// Owner: pure unit
#[test]
fn the_first_result_wins_and_keeps_its_slot_until_delivery() {
    let mut once = checked("news");
    once.when = Some(TriggerTime::Once {
        at: Some(NOW + 10),
        every_seconds: Some(60),
    });
    once.paused = true;
    let mut book = book_of([once]);
    assert_eq!(book.look(NOW + 20, &chrono::Utc).0, None);
    book.pause("news", false, By::Person, NOW + 20).unwrap();
    for (now, result) in [
        (NOW + 20, Err("failed".to_owned())),
        (NOW + 80, Ok(String::new())),
    ] {
        let Some(Step::Check(check)) = book.look(now, &chrono::Utc).0 else {
            panic!()
        };
        book.check_ended(&check);
        let _ = book.checked(&check, result, MAX_BYTES, now);
        assert!(!book.waits_for(&session("home")));
    }
    let Some(Step::Check(check)) = book.look(NOW + 140, &chrono::Utc).0 else {
        panic!()
    };
    book.run("news", Some("winner"), MAX_BYTES, NOW + 140)
        .unwrap();
    book.check_ended(&check);
    assert_eq!(
        book.checked(&check, Ok("late".into()), MAX_BYTES, NOW + 140),
        Ok(Checked::Nothing)
    );
    for i in 1..25 {
        add(&mut book, fresh(&i.to_string()), By::Person).unwrap();
    }
    let mut book: Book = serde_json::from_slice::<Book>(&serde_json::to_vec(&book).unwrap())
        .unwrap()
        .after_restart();
    assert_eq!(book.look(NOW + 200, &chrono::Utc).0, None);
    assert_eq!(
        add(&mut book, fresh("extra"), By::Person),
        Err(Refused::Limit(LimitReached::Triggers))
    );
    assert_eq!(taken(&mut book), ["winner\n"]);
}

// Covers: waiting forever for an unsaved workspace session after a crash
// before a turn reads its result, or checking the same result twice
// Owner: pure unit
#[test]
fn a_result_no_turn_read_reopens_with_the_same_bounded_output() {
    let mut once = fresh("ci");
    once.check = Some("poll".into());
    once.when = Some(TriggerTime::Once {
        at: None,
        every_seconds: Some(60),
    });
    let mut book = book_of([once]);
    let large = "x".repeat(2 * MAX_BYTES);
    check(&mut book, "ci", &large).unwrap();
    let opening = opening(&mut book, "ci", NOW);
    book.opened("ci", opening, Opened::Session(session("lost")), NOW);
    let mut deleted = book.clone();
    deleted.forget(&session("lost"), NOW);
    assert!(deleted.undelivered().is_empty());
    assert!(matches!(
        deleted.look(NOW + 60, &chrono::Utc).0,
        Some(Step::Waits { .. })
    ));
    let mut restored = serde_json::from_slice::<Book>(&serde_json::to_vec(&book).unwrap())
        .unwrap()
        .after_restart();
    assert!(matches!(
        restored.undelivered()[0].to,
        Destination::New { .. }
    ));
    let open = restored.opening(&restored.undelivered()[0], NOW).unwrap();
    restored.opened("ci", open, Opened::Session(session("home")), NOW);
    assert_eq!(taken(&mut restored), [super::fitted(&large, MAX_BYTES)]);
}

// Covers: a one-time run given up after Rho stopped three times sent by hand
// without the result it lost, or never again
// Owner: pure unit
#[test]
fn a_one_time_run_given_up_checks_again_by_hand() {
    let mut once = checked("ci");
    once.when = Some(TriggerTime::Once {
        at: None,
        every_seconds: Some(60),
    });
    let mut book = book_of([once]);
    check(&mut book, "ci", "lost\n").unwrap();
    for _ in 0..3 {
        assert_eq!(taken(&mut book), ["lost\n"]);
        book = restarted(&book);
    }
    assert!(!book.waits_for(&session("home")));
    assert_eq!(check(&mut book, "ci", "again\n"), WAITS);
    assert_eq!(taken(&mut book), ["again\n"]);
}

// Covers: the daemon looking at the clock again and again, without a pause,
// while a due one-time trigger is held by the limit of the one it replaced
// Owner: pure unit
#[test]
fn a_one_time_trigger_held_by_the_limit_waits_until_that_lifts() {
    let mut book = book_of([limited(None)]);
    assert_eq!(ran(&mut book, 60), 50);
    let mut once = limited(None);
    once.when = Some(TriggerTime::Once {
        at: Some(NOW + 10),
        every_seconds: None,
    });
    add(&mut book, once, By::Person).unwrap();

    let lifts = NOW + 24 * 60 * 60;
    assert_eq!(book.look(NOW + 10, &chrono::Utc), (None, Some(lifts)));
    let step = book.look(lifts, &chrono::Utc).0;
    assert!(matches!(step, Some(Step::Waits { .. })), "{step:?}");
}
