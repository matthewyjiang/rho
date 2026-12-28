use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::{SessionId, Trigger, TriggerHold, TriggerTarget, TriggerTime};

use super::super::{
    book::{Book, Checked, Step},
    limits::DAY,
    record::By,
    run::{Opened, Opening, TRIES},
};

const NOW: u64 = 1_800_000_000;
const MAX_BYTES: usize = 1_000;

/// Each of its runs gets a new session.
fn trigger(when: Option<TriggerTime>, check: Option<&str>) -> Trigger {
    let target = TriggerTarget::Workspace {
        path: PathBuf::from("/work"),
    };
    let mut trigger = Trigger::new("ci", "Look at it.", target);
    (trigger.when, trigger.check) = (when, check.map(str::to_owned));
    trigger
}

fn every_minute() -> Option<TriggerTime> {
    Some(TriggerTime::Every { seconds: 60 })
}

/// One trigger, what was told of it, and the time.
struct Told {
    book: Book,
    now: u64,
}

impl Told {
    fn new(trigger: Trigger) -> Self {
        let mut book = Book::default();
        book.save(
            trigger,
            PathBuf::from("/work"),
            /*adder*/ None,
            Some(""),
            NOW,
        )
        .unwrap();
        Self { book, now: NOW }
    }

    fn restart(&mut self) {
        let saved = serde_json::to_string(&self.book).unwrap();
        self.book = serde_json::from_str::<Book>(&saved)
            .unwrap()
            .after_restart();
    }

    /// The kinds told since the last call.
    fn told(&mut self) -> Vec<&'static str> {
        let held = self.book.take_held().into_iter();
        held.map(|told| match told.held {
            TriggerHold::CheckFailed { .. } => "check_failed",
            TriggerHold::NotOpened { .. } => "not_opened",
            TriggerHold::Limit { .. } => "limit",
            other => panic!("told {other:?}"),
        })
        .collect()
    }

    /// A person runs it, whose check, if it has one, ends so.
    fn run(&mut self, printed: Result<&str, &str>) -> Vec<&'static str> {
        self.book.end_wait("ci");
        let step = self.book.run("ci", None, MAX_BYTES, self.now);
        if let Ok(Step::Check(check)) = step {
            let printed = printed.map(str::to_owned).map_err(str::to_owned);
            let _ = self.book.checked(&check, printed, MAX_BYTES, self.now);
        }
        self.told()
    }

    /// Its check fails, and no hook hears of it yet.
    fn fail_check(&mut self) {
        let Ok(Step::Check(check)) = self.book.run("ci", None, MAX_BYTES, self.now) else {
            panic!("ci has a check");
        };
        let failed = Err("exit status: 1".to_owned());
        let _ = self.book.checked(&check, failed, MAX_BYTES, self.now);
    }

    fn opening(&mut self) -> Opening {
        let run = self.book.undelivered().pop().unwrap();
        self.book.opening(&run, self.now).unwrap()
    }

    /// The session of its run is opened.
    fn open(&mut self, opened: Opened) -> Vec<&'static str> {
        let opening = self.opening();
        self.book.opened("ci", opening, opened, self.now);
        self.told()
    }

    fn fail_to_open(&mut self) -> Vec<&'static str> {
        self.open(Opened::Failed("no config".into()))
    }

    /// Fails to open each session until it was tried `tries` times, looking
    /// each minute. Says at which tries something was told.
    fn tries(&mut self, tries: usize) -> Vec<(usize, Vec<&'static str>)> {
        let mut told_at = Vec::new();
        for tried in 1..=tries {
            while self.book.undelivered().is_empty() {
                self.now += 60;
                self.book.look(self.now, &chrono::Utc);
            }
            let told = self.fail_to_open();
            if !told.is_empty() {
                told_at.push((tried, told));
            }
        }
        told_at
    }

    /// A new session opens and its turn reads the run.
    fn read(&mut self) {
        let session = SessionId::new("new");
        assert!(self.open(Opened::Session(session.clone())).is_empty());
        let runs = self.book.take(&session, self.now);
        assert_eq!(runs.len(), 1);
        self.book.taken(&session, &runs);
    }
}

// Covers: a check that keeps failing told at each run or restart, and one that
// fails again after it went through not told
// Owner: pure unit
#[test]
fn a_failed_check_is_told_once_until_one_goes_through() {
    let mut ci = Told::new(trigger(every_minute(), Some("ci")));
    assert_eq!(ci.run(Err("exit status: 1")), ["check_failed"]);
    assert!(ci.run(Err("exit status: 1")).is_empty());
    ci.restart();
    assert!(ci.run(Err("exit status: 2")).is_empty());
    // It finds nothing new.
    assert!(ci.run(Ok("")).is_empty());
    assert_eq!(ci.run(Err("exit status: 1")), ["check_failed"]);
}

// Covers: a session that may open at the next try told at once, one that
// doesn't open told at each restart or as a person runs it again, and one that
// fails again after a run was read not told
// Owner: pure unit
#[test]
fn a_session_that_does_not_open_is_told_once_the_wait_is_an_hour() {
    let not_opened = |tried| vec![(tried, vec!["not_opened"])];
    let mut ci = Told::new(trigger(every_minute(), None));
    assert_eq!(ci.tries(3), []);
    ci.restart();
    // The seventh in a row waits the full hour.
    assert_eq!(ci.tries(6), not_opened(4));
    ci.restart();
    assert_eq!(ci.tries(2), []);
    ci.run(Ok(""));
    assert_eq!(ci.tries(9), []);

    ci.run(Ok(""));
    ci.read();
    assert_eq!(ci.tries(9), not_opened(7));
}

// Covers: a session that nothing tries again told only once its wait is an
// hour, which never comes
// Owner: pure unit
#[test]
fn a_session_nothing_tries_again_is_told_at_its_failed_try() {
    let by_hand = trigger(/*when*/ None, /*check*/ None);
    let mut paused = trigger(every_minute(), /*check*/ None);
    paused.paused = true;
    for trigger in [by_hand, paused] {
        let mut ci = Told::new(trigger);
        assert!(ci.run(Ok("")).is_empty());
        assert_eq!(ci.fail_to_open(), ["not_opened"]);
        ci.restart();
        assert!(ci.fail_to_open().is_empty());
        ci.run(Ok(""));
        assert!(ci.fail_to_open().is_empty());
    }
}

// Covers: a run whose session closed before it read it, or that was given up,
// not told, or told again at each start
// Owner: pure unit
#[test]
fn a_run_nothing_takes_any_more_is_told_at_once() {
    let mut ci = Told::new(trigger(every_minute(), None));
    ci.run(Ok(""));
    let first = SessionId::new("first");
    assert!(ci.open(Opened::Session(first.clone())).is_empty());
    ci.book.forget(&first, NOW);
    assert_eq!(ci.told(), ["not_opened"]);

    ci.run(Ok(""));
    ci.read();
    ci.run(Ok(""));
    for _ in 0..TRIES {
        assert!(ci.told().is_empty());
        ci.opening();
        ci.restart();
    }
    assert_eq!(ci.told(), ["not_opened"]);
    ci.restart();
    assert!(ci.told().is_empty());
}

// Covers: a problem hidden by another told before it, and one ended by a check
// that went through though its session still doesn't open
// Owner: pure unit
#[test]
fn each_problem_is_told_and_ends_by_itself() {
    let mut ci = Told::new(trigger(/*when*/ None, Some("ci")));
    ci.run(Ok("one\n"));
    assert_eq!(ci.fail_to_open(), ["not_opened"]);
    assert_eq!(ci.run(Err("exit status: 1")), ["check_failed"]);
    assert!(ci.run(Ok("one\n")).is_empty());
    assert!(ci.fail_to_open().is_empty());
}

// Covers: a daily trigger told each day for the one run it is allowed, and a
// busy one told for each run it gets back, or again after a restart
// Owner: pure unit
#[test]
fn a_limit_is_told_as_it_holds_back_a_due_run_and_once_a_day() {
    let daily = TriggerTime::Daily { at: "09:00".into() };
    let first = NOW + 3 * 60;
    let cases = [
        (Some(daily), 1, vec![]),
        (every_minute(), 2, vec![first, first + DAY]),
    ];
    for (when, limit, expected) in cases {
        let mut trigger = trigger(when, None);
        trigger.daily_limit = Some(limit);
        let mut ci = Told::new(trigger);
        let (mut told, mut runs) = (Vec::new(), 0);
        for minute in 1..=2 * DAY / 60 {
            ci.now = NOW + minute * 60;
            ci.book.look(ci.now, &chrono::Utc);
            if !ci.book.undelivered().is_empty() {
                ci.read();
                runs += 1;
            }
            if ci.told() == ["limit"] {
                told.push(ci.now);
            }
            if minute % 45 == 0 {
                ci.restart();
            }
        }
        assert_eq!((told, runs), (expected, 2 * limit), "{limit}");
    }
}

// Covers: a due check that finds the limit reached as it ends not told, and
// a person told by a hook what the answer to their own run says
// Owner: pure unit
#[test]
fn only_a_due_check_tells_the_limit_it_ends_at() {
    let mut trigger = trigger(every_minute(), Some("ci"));
    trigger.daily_limit = Some(1);
    let mut ci = Told::new(trigger);
    ci.now += 60;
    let (Some(Step::Check(due)), _) = ci.book.look(ci.now, &chrono::Utc) else {
        panic!("its check is due");
    };
    let Ok(Step::Check(by_hand)) = ci.book.run("ci", None, MAX_BYTES, ci.now) else {
        panic!("ci has a check");
    };
    ci.book.run("ci", Some("a log"), MAX_BYTES, ci.now).unwrap();
    ci.read();
    for (check, told) in [(by_hand, vec![]), (due, vec!["limit"])] {
        let ended = ci
            .book
            .checked(&check, Ok("new\n".into()), MAX_BYTES, ci.now);
        assert_ne!(ended, Ok(Checked::Waits));
        assert_eq!(ci.told(), told);
    }
}

// Covers: a problem no hook heard yet lost as its trigger is saved again,
// told though the save ended it, or told twice
// Owner: pure unit
#[test]
fn saving_a_trigger_again_keeps_what_is_untold_and_still_a_problem() {
    let folder = |path: &str| TriggerTarget::Workspace { path: path.into() };
    type Edit = fn(&mut Trigger);
    let prompt: Edit = |ci| ci.prompt = "Look again.".into();
    let check: Edit = |ci| ci.check = Some("other".into());
    let more: Edit = |ci| ci.daily_limit = Some(9);
    let elsewhere: Edit = |ci| {
        ci.target = TriggerTarget::Workspace {
            path: "/other".into(),
        }
    };
    let cases = [
        ("check_failed", prompt, true),
        ("check_failed", check, false),
        ("not_opened", prompt, true),
        // Its session still doesn't open.
        ("not_opened", check, true),
        ("not_opened", elsewhere, false),
        ("limit", prompt, true),
        ("limit", more, false),
    ];
    for (at, (kind, edit, kept)) in cases.into_iter().enumerate() {
        let mut trigger = trigger(every_minute(), Some("ci"));
        trigger.target = folder("/work");
        trigger.daily_limit = Some(1);
        let mut ci = Told::new(trigger.clone());
        match kind {
            "check_failed" => ci.fail_check(),
            "not_opened" => {
                trigger.paused = true;
                ci.book.pause("ci", true, By::Person, ci.now).unwrap();
                ci.run(Ok("new\n"));
                let opening = ci.opening();
                ci.book
                    .opened("ci", opening, Opened::Failed("no config".into()), ci.now);
            }
            _ => {
                ci.run(Ok("new\n"));
                ci.read();
                ci.now += 60;
                let (step, _) = ci.book.look(ci.now, &chrono::Utc);
                assert_eq!(step, None);
            }
        }
        assert!(!ci.book.clone().take_held().is_empty(), "{at}");
        edit(&mut trigger);
        ci.book
            .save(
                trigger,
                "/work".into(),
                /*adder*/ None,
                /*printed*/ None,
                ci.now,
            )
            .unwrap();
        let expected = if kept { vec![kind] } else { vec![] };
        assert_eq!(ci.told(), expected, "{at}");
        assert!(ci.told().is_empty(), "{at}");
    }
}
