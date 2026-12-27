use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::{
    JobState, PermissionMode, SessionId, Trigger, TriggerHold, TriggerItems, TriggerTarget,
    TriggerTime,
};

use super::{
    super::{
        book::{Book, Checked, Destination, Step},
        limits::{LimitReached, DAY},
        record::{By, NoRoom, Refused},
        run::{Opened, RunTurn},
    },
    item_of, ITEMS, ITEM_CHARS,
};

const NOW: u64 = 1_800_000_000;
const MAX_BYTES: usize = 100_000;

/// The trigger `ci`, which checks each minute and keeps a session for each
/// item.
fn per_item() -> Trigger {
    let target = TriggerTarget::Workspace {
        path: PathBuf::from("/work"),
    };
    let mut trigger = Trigger::new("ci", "Look at it.", target);
    trigger.when = Some(TriggerTime::Every { seconds: 60 });
    trigger.check = Some("ci".to_owned());
    trigger.daily_limit = Some(1_440);
    trigger.per_item = true;
    trigger
}

fn save(book: &mut Book, trigger: Trigger) -> Result<(), Refused> {
    book.save(trigger, "/work".into(), /*adder*/ None, Some(""), NOW)
}

/// One trigger with items, and the time.
struct Items {
    book: Book,
    now: u64,
}

impl Items {
    fn new(daily_limit: u32) -> Self {
        let mut book = Book::default();
        let mut trigger = per_item();
        trigger.daily_limit = Some(daily_limit);
        save(&mut book, trigger).unwrap();
        Self { book, now: NOW }
    }

    /// Its check, a minute later, prints `printed`.
    fn check(&mut self, printed: &str) -> Result<Checked, Refused> {
        self.now += 60;
        let (Some(Step::Check(check)), _) = self.book.look(self.now, &chrono::Utc) else {
            panic!("its check is due");
        };
        self.book.check_ended(&check);
        self.book
            .checked(&check, Ok(printed.to_owned()), MAX_BYTES, self.now)
    }

    fn pipe(&mut self, text: &str, max_bytes: usize) -> Result<Step, Refused> {
        // As the service does, which drops a change that was refused.
        let mut changed = self.book.clone();
        let step = changed.run("ci", Some(text), max_bytes, self.now)?;
        self.book = changed;
        Ok(step)
    }

    /// Opens a session, named after its item, for each run that waits for a
    /// new one. Returns the items of all that waited, in order.
    fn open(&mut self) -> Vec<String> {
        let mut items = Vec::new();
        for run in self.book.undelivered() {
            let session = match &run.to {
                Destination::Session(session) => session.clone(),
                Destination::New { .. } => SessionId::new(run.item.clone()),
            };
            let opening = self.book.opening(&run, self.now).unwrap();
            let opened = Opened::Session(session);
            assert!(self.book.opened("ci", opening, opened, self.now));
            items.push(run.item);
        }
        items
    }

    /// A turn of `session` reads what waits for it, and goes on.
    fn read(&mut self, session: &str) -> Vec<String> {
        let session = SessionId::new(session);
        let runs = self.book.take(&session, self.now);
        self.book.taken(&session, &runs);
        runs.into_iter().map(|run| run.text).collect()
    }

    fn ended(&mut self, session: &str) {
        self.book
            .turn_ended(&SessionId::new(session), &RunTurn::Done);
    }

    fn items(&self) -> TriggerItems {
        let list = self
            .book
            .listed(self.now, &chrono::Utc, |_| Some(JobState::Completed));
        list.triggers[0].items.clone().unwrap()
    }

    fn restart(&mut self) {
        let saved = serde_json::to_string(&self.book).unwrap();
        self.book = serde_json::from_str::<Book>(&saved)
            .unwrap()
            .after_restart();
    }
}

/// What is listed of `total` items, none of which needs a person.
fn items(total: u32, latest: [&str; 3], waiting_lines: u32) -> TriggerItems {
    TriggerItems::new(total, latest.map(str::to_owned).into(), 0, waiting_lines)
}

fn waits(item: &str) -> Result<Checked, Refused> {
    let item = item.to_owned();
    Ok(Checked::Waits { item })
}

// Covers: one item held up by another that is at work or can't open, an item
// opened before one printed ahead of it, and later news to another session
// than its item's, also after a restart
// Owner: pure unit
#[test]
fn each_item_goes_on_in_its_own_session_by_itself() {
    let mut ci = Items::new(1_440);
    let printed = "c urgent\na one\nb one\nc more\n";
    assert_eq!(ci.check(printed), waits("c"));
    let waiting = ci.book.undelivered();
    let stuck = ci.book.opening(&waiting[0], ci.now).unwrap();
    assert_eq!(ci.open(), ["a", "b"]);
    let failed = Opened::Failed("no config".into());
    ci.book.opened("ci", stuck, failed, ci.now);
    assert_eq!(ci.read("a"), ["a one\n"]);

    // `a` works, `c` waits for its next try, and `d` starts beside them.
    assert_eq!(ci.check("d one\na two\n"), waits("d"));
    assert_eq!(ci.open(), ["c", "d", "a"]);
    assert_eq!(ci.read("c"), ["c urgent\nc more\n"]);
    assert_eq!(ci.read("a"), ["a two\n"]);
    assert_eq!(ci.read("b"), ["b one\n"]);
    ci.restart();
    assert_eq!(ci.check("b two\n"), waits("b"));
    let to = &ci.book.undelivered()[1].to;
    assert_eq!(to, &Destination::Session(SessionId::new("b")));
}

// Covers: items that each have a limit of their own, or more runs than it as
// several wait to be counted; lines without room lost or not shown; and a run
// counted again for a line that joins it
// Owner: pure unit
#[test]
fn all_items_share_one_daily_limit() {
    let mut ci = Items::new(3);
    assert_eq!(ci.check("a 1\nb 1\n"), waits("a"));
    ci.open();
    let home = SessionId::new("a");
    let runs = ci.book.take(&home, ci.now);
    // `a`'s turn has its run, so this is the next; `b` has yet to read its.
    assert_eq!(ci.check("c 1\na 2\na 3\nb 2\nd 1\n"), waits("c"));
    assert_eq!(ci.items(), items(3, ["c", "b", "a"], 3));
    ci.book.taken(&home, &runs);
    assert_eq!(ci.read("b"), ["b 1\nb 2\n"]);
    ci.open();
    assert_eq!(ci.read("c"), ["c 1\n"]);
    for session in ["a", "b", "c"] {
        ci.ended(session);
    }
    let until = NOW + 60 + DAY;
    let limit = LimitReached::Runs { limit: 3, until };
    assert_eq!(ci.check("a 2\na 3\nd 1\n"), Err(limit.into()));
    let list = ci.book.listed(ci.now, &chrono::Utc, |_| None);
    assert_eq!(list.triggers[0].held, Some(TriggerHold::Limit { until }));
    assert_eq!(list.triggers[0].items, Some(items(3, ["c", "b", "a"], 3)));

    ci.now = until;
    assert_eq!(ci.check("a 2\na 3\nd 1\n"), waits("a"));
    assert_eq!(ci.items(), items(4, ["d", "a", "c"], 0));

    // Turns have both runs, and what comes next is counted once those end.
    let mut ci = Items::new(3);
    ci.check("a 1\nb 1\n").unwrap();
    ci.open();
    for item in ["a", "b"] {
        ci.book.take(&SessionId::new(item), ci.now);
    }
    assert_eq!(ci.check("a 2\nb 2\n"), waits("a"));
    assert_eq!(ci.items().waiting_lines, 1);
}

// Covers: an item at work forgotten for a new one, or the wrong one of those
// that are quiet; and a new one that has no session told as sent
// Owner: pure unit
#[test]
fn the_item_quiet_for_longest_makes_room_for_a_new_one() {
    let mut ci = Items::new(1_440);
    let items: Vec<String> = (0..ITEMS).map(|item| format!("k{item}")).collect();
    let lines: String = items.iter().map(|item| format!("{item} 1\n")).collect();
    ci.check(&lines).unwrap();
    ci.open();
    assert_eq!(ci.check("new 1\n"), Err(Refused::NoRoom(NoRoom::Sessions)));
    assert_eq!(ci.items().waiting_lines, 1);
    // `k2` read last, and `k0` still works.
    for (at, item) in ["k0", "k1", "k2"].into_iter().enumerate() {
        ci.now += at as u64;
        ci.read(item);
    }
    ci.ended("k2");
    ci.ended("k1");
    assert_eq!(ci.check("new 1\n"), waits("new"));
    ci.check("k2 2\nk0 2\n").unwrap();
    let to: Vec<_> = ci
        .book
        .undelivered()
        .into_iter()
        .map(|run| run.to)
        .collect();
    let session = |id| Destination::Session(SessionId::new(id));
    assert_eq!(to[1..], [session("k2"), session("k0")]);
    assert!(!ci.book.may_go_to(&SessionId::new("k1")));
}

// Covers: an item going on in a session opened for another folder, agent or
// mode; items forgotten by a change that opens nothing else; and an item that a
// turn begun before the change brings back
// Owner: pure unit
#[test]
fn a_changed_trigger_forgets_its_items() {
    type Edit = fn(&mut Trigger);
    let cases: [(Edit, bool); 5] = [
        (|ci| ci.prompt = "Look again.".into(), true),
        (|ci| ci.when = None, true),
        (|ci| ci.agent = Some("reviewer".into()), false),
        (|ci| ci.permission_mode = Some(PermissionMode::Plan), false),
        (
            |ci| {
                ci.target = TriggerTarget::Workspace {
                    path: "/other".into(),
                }
            },
            false,
        ),
    ];
    for (at, (edit, kept)) in cases.into_iter().enumerate() {
        let mut ci = Items::new(1_440);
        ci.check("a 1\nb 1\n").unwrap();
        ci.open();
        ci.read("a");
        let b = SessionId::new("b");
        let runs = ci.book.take(&b, ci.now);
        let mut trigger = per_item();
        edit(&mut trigger);
        save(&mut ci.book, trigger).unwrap();
        ci.book.taken(&b, &runs);
        ci.pipe("a 2\nb 2\n", MAX_BYTES).unwrap();
        let to = ci.book.undelivered().into_iter().map(|run| run.to);
        let same = to.map(|to| matches!(to, Destination::Session(_)));
        assert_eq!(same.collect::<Vec<_>>(), [kept; 2], "{at}");
    }
}

// Covers: news to a deleted session, a run lost with it, and a trigger deleted
// or paused by one item's session
// Owner: pure unit
#[test]
fn a_deleted_session_forgets_only_its_item() {
    let mut ci = Items::new(1_440);
    ci.check("a 1\nb 1\n").unwrap();
    ci.open();
    ci.read("a");
    ci.read("b");
    let a = SessionId::new("a");
    assert!(!ci.book.belongs_to("ci", &a));
    assert!(ci.book.may_go_to(&a));
    ci.check("a 2\n").unwrap();
    ci.book.forget(&a, ci.now);
    let waiting = ci.book.undelivered();
    assert!(
        matches!(&waiting[..], [run] if matches!(run.to, Destination::New { .. })),
        "{waiting:?}"
    );
}

// Covers: part of a piped text sent and the rest lost without a word
// Owner: pure unit
#[test]
fn a_piped_text_is_sent_whole_or_not_at_all() {
    let mut ci = Items::new(2);
    let step = |item: &str| {
        Ok(Step::Waits {
            name: "ci".into(),
            item: item.into(),
        })
    };
    assert_eq!(ci.pipe("\n \n", MAX_BYTES), Ok(Step::Nothing));
    assert_eq!(ci.pipe("a 1\nb 1\n", 8), step("a"));
    let before = ci.book.clone();
    let too_long = NoRoom::Size { max_bytes: 11 };
    assert_eq!(ci.pipe("a 2\n", 11), Err(Refused::NoRoom(too_long)));
    let limited = ci.pipe("a 2\nc 1\n", MAX_BYTES);
    assert!(
        matches!(limited, Err(Refused::NoRoom(NoRoom::Limit(_)))),
        "{limited:?}"
    );
    assert_eq!(ci.book, before);
    // Both wait already, so more for them counts for nothing.
    assert_eq!(ci.pipe("b 2\na 2\n", 16), step("b"));
    ci.open();
    assert_eq!(ci.read("a"), ["a 1\na 2\n"]);
}

// Covers: a run counted at each check while its session has yet to read it,
// which uses up the day; and one whose session closed never tried again
// Owner: pure unit
#[test]
fn a_run_that_waits_for_its_session_counts_once() {
    let mut ci = Items::new(2);
    ci.check("a 1\n").unwrap();
    ci.open();
    for _ in 0..5 {
        assert_eq!(ci.check("a 1\n"), Ok(Checked::Nothing));
    }
    ci.book.forget(&SessionId::new("a"), ci.now);
    assert_eq!(ci.check("a 1\n"), waits("a"));
    ci.open();
    assert_eq!(ci.read("a"), ["a 1\n"]);
}

// Covers: a trigger with items that could never open a session, never run, or
// run for all of them only once
// Owner: pure unit
#[test]
fn items_need_new_sessions_and_a_check_to_run_by_themselves() {
    let home = SessionId::new("home");
    let mut in_one = per_item();
    in_one.target = TriggerTarget::Session {
        session: home.clone(),
    };
    let mut no_check = per_item();
    no_check.check = None;
    let mut once = per_item();
    once.when = Some(TriggerTime::Once {
        at: None,
        every_seconds: Some(60),
    });
    let mut by_hand = no_check.clone();
    by_hand.when = None;
    for (trigger, expected) in [
        (in_one, Err(Refused::ItemsInOneSession(home))),
        (no_check, Err(Refused::NoItems)),
        (once, Err(Refused::Once)),
        (by_hand, Ok(false)),
    ] {
        assert_eq!(Book::default().admit(&trigger, By::Person), expected);
    }
}

// Covers: a title that steers a terminal or has no end
// Owner: pure unit
#[test]
fn an_item_is_the_first_word_made_fit_to_show() {
    let long = "x".repeat(ITEM_CHARS + 1);
    for (line, item) in [
        ("  T-1\tfailed", "T-1"),
        ("a\u{1b}[2Kb c", r"a\u{1b}[2Kb"),
        (&long, &long[1..]),
    ] {
        assert_eq!(item_of(line), item);
    }
}
