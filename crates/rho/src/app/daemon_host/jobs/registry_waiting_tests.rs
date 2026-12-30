use pretty_assertions::assert_eq;
use tempfile::TempDir;

use rho_protocol::PromptedBy;

use super::*;
use crate::app::daemon_host::jobs::{
    JobStore, StarterNotice, TurnEnd, TurnRecord, WordChange, WorkLeft,
};
use rho_sessions::caller_context::CallerContext;

const NOW: u64 = 1_000_000;

fn items(names: impl IntoIterator<Item = String>) -> Vec<WaitingItem> {
    names
        .into_iter()
        .map(|name| WaitingItem {
            id: WaitingItemId::for_tests(&name),
            title: Some(name),
        })
        .collect()
}

fn named<const N: usize>(names: [&str; N]) -> Vec<WaitingItem> {
    items(names.map(str::to_owned))
}

// Covers: a client alerts once for each `newest_at_ms`, so it must move for
// a new item alone: not for one answered, written again, back after it was
// gone, or found by a reload, and never back with the clock
// Owner: job registry (pure)
#[test]
fn only_a_new_item_moves_the_newest_time_and_never_back() {
    let steps = [
        ("first", named(["a"]), Found::New, NOW, (1, NOW)),
        ("written again", named(["a"]), Found::New, NOW + 5, (1, NOW)),
        (
            "a new one",
            named(["a", "b"]),
            Found::New,
            NOW + 9,
            (2, NOW + 9),
        ),
        (
            "one answered",
            named(["a"]),
            Found::New,
            NOW + 10,
            (1, NOW + 9),
        ),
        (
            "it counts again",
            named(["a", "b"]),
            Found::New,
            NOW + 11,
            (2, NOW + 9),
        ),
        (
            "reloaded",
            named(["b", "z"]),
            Found::Again,
            NOW + 12,
            (2, NOW + 9),
        ),
        (
            "a clock set back",
            named(["c"]),
            Found::New,
            5,
            (1, NOW + 10),
        ),
    ];
    let mut state = WaitingOnSurfaces::default();
    for (step, waiting, found, now, (count, newest)) in steps {
        let _ = state.update(&waiting, found, Pushes::Off, now);
        assert_eq!(state.wire(), Some(JobWaiting::new(count, newest)), "{step}");
    }
    let _ = state.update(&[], Found::New, Pushes::Off, NOW + 20);
    assert_eq!(state.wire(), None);

    // A session from before the daemon counted: its items need a time.
    let mut older = WaitingOnSurfaces::default();
    let grace = older.update(&named(["a"]), Found::Again, Pushes::On, NOW);
    assert_eq!(
        (grace, older.wire()),
        (Grace::No, Some(JobWaiting::new(1, NOW)))
    );
}

// Covers: a careless agent must not flood the phone: any number of items
// at once send one push, and new ids every turn send no other until the
// person comes back, which a client with the session on screen as each
// turn ends is not
// Owner: job registry (pure)
#[test]
fn one_push_goes_until_the_person_comes_back() {
    let mut state = WaitingOnSurfaces::default();
    let fifty = items((0..50).map(|n| format!("q{n}")));
    let mut sent = Vec::new();
    assert_eq!(
        state.update(&fifty, Found::New, Pushes::On, NOW),
        Grace::Began
    );
    sent.extend(state.end_grace(/*send*/ true));
    assert_eq!(state.push_ended(Reach::Device), Grace::No);
    for turn in 1..=20 {
        let now = NOW + turn * 60_000;
        let waiting = items([format!("turn {turn}")]);
        let grace = state.update(&waiting, Found::New, Pushes::On, now);
        assert_eq!(grace, Grace::No, "turn {turn}");
        sent.extend(state.end_grace(/*send*/ true));
        state.person_saw(now, now + 300);
    }
    assert_eq!(sent, ["q0 (and 49 more)"]);

    let back = NOW + 21 * 60_000 + IN_VIEW_MS;
    state.person_saw(NOW + 21 * 60_000, back);
    let known = state.update(&fifty, Found::New, Pushes::On, back);
    let new = state.update(&named(["new"]), Found::New, Pushes::On, back);
    assert_eq!((known, new), (Grace::No, Grace::Began));
    assert_eq!(state.end_grace(/*send*/ true), Some("new".to_owned()));
}

// Covers: the push says what still waits of what began within the grace
// period: nothing for items answered by then, though an older one waits or
// the turn leaves them there, but all of a board that went and came back
// Owner: job registry (pure)
#[test]
fn a_grace_period_sends_only_what_began_in_it_and_still_waits() {
    let all = named(["old", "a", "b"]);
    let without_a = named(["old", "b"]);
    let old = named(["old"]);
    /// What waits next, and whether the person acts on the session then.
    type Step<'a> = (&'a [WaitingItem], bool);
    let cases: [(&str, &[Step], Option<&str>); 6] = [
        ("still there", &[(&all, false)], Some("a (and 1 more)")),
        ("one answered", &[(&without_a, true)], Some("b")),
        ("all answered", &[(&old, true)], None),
        (
            "answered, and left there",
            &[(&without_a, true), (&all, false)],
            Some("b"),
        ),
        ("all removed", &[(&[], false)], None),
        (
            "built again",
            &[(&[], false), (&all, false)],
            Some("a (and 1 more)"),
        ),
    ];
    for (case, steps, question) in cases {
        let mut state = WaitingOnSurfaces::default();
        let _ = state.update(&old, Found::New, Pushes::Off, NOW);
        let began = state.update(&named(["old", "a"]), Found::New, Pushes::On, NOW + 1);
        let joined = state.update(&all, Found::New, Pushes::On, NOW + 2);
        assert_eq!((began, joined), (Grace::Began, Grace::No), "{case}");
        for (waiting, acts) in steps {
            let _ = state.update(waiting, Found::New, Pushes::On, NOW + 3);
            if *acts {
                state.person_came();
            }
        }

        let mut put_away = state.clone();
        assert_eq!(put_away.end_grace(/*send*/ false), None, "{case}");
        let next = put_away.update(&named(["next"]), Found::New, Pushes::On, NOW + 4);
        assert_eq!(next, Grace::Began, "{case}: one not sent holds back none");
        let sent = state.end_grace(/*send*/ true);
        assert_eq!(sent.as_deref(), question, "{case}");
    }
}

// Covers: a push that reached no device must not silence the session, and
// what happens while one is sent must neither be lost nor flood: what began
// to wait meanwhile gets one push of its own, the lost item none
// Owner: job registry (pure)
#[test]
fn a_push_holds_back_the_next_only_once_it_reached_a_device() {
    #[derive(Debug)]
    enum Step {
        Shows(&'static str),
        PersonComes,
    }
    use Step::{PersonComes, Shows};
    // What happens during the send, how it ends, what that begins, and what
    // the next push says once "next" waits too.
    let cases: [(&[Step], Reach, Grace, Option<&str>); 8] = [
        (&[], Reach::Nobody, Grace::No, Some("next")),
        (
            &[Shows("b")],
            Reach::Nobody,
            Grace::Began,
            Some("b (and 1 more)"),
        ),
        (
            &[Shows("b"), PersonComes],
            Reach::Nobody,
            Grace::No,
            Some("next"),
        ),
        (
            &[PersonComes, Shows("b"), PersonComes],
            Reach::Nobody,
            Grace::No,
            Some("next"),
        ),
        (&[], Reach::Device, Grace::No, None),
        (&[Shows("b")], Reach::Device, Grace::No, None),
        (
            &[Shows("b"), PersonComes],
            Reach::Device,
            Grace::No,
            Some("next"),
        ),
        (
            &[PersonComes, Shows("b")],
            Reach::Device,
            Grace::Began,
            Some("b (and 1 more)"),
        ),
    ];
    for (during, reach, begins, question) in cases {
        let case = format!("{during:?}, reached {reach:?}");
        let mut state = WaitingOnSurfaces::default();
        let mut shown = vec!["a".to_owned()];
        let mut show = |state: &mut WaitingOnSurfaces, name: Option<&str>| {
            shown.extend(name.map(str::to_owned));
            state.update(&items(shown.clone()), Found::New, Pushes::On, NOW)
        };
        assert_eq!(show(&mut state, None), Grace::Began, "{case}");
        assert_eq!(state.end_grace(/*send*/ true).as_deref(), Some("a"));
        for step in during {
            match step {
                Shows(name) => assert_eq!(show(&mut state, Some(name)), Grace::No, "{case}"),
                PersonComes => assert!(state.person_came(), "{case}"),
            }
        }
        assert_eq!(state.push_ended(reach), begins, "{case}");
        let _ = show(&mut state, Some("next"));
        let sent = state.end_grace(/*send*/ true);
        assert_eq!(sent.as_deref(), question, "{case}");
    }
}

// Covers: a client with the session on screen says so once per turn, and its
// word of one turn's end may come after the next turn started, as when a
// worker's report waited: it must not let another push go, but one that
// comes later must
// Owner: job registry
#[test]
fn a_client_that_sees_the_last_turn_end_during_the_next_is_no_one_back() {
    let home = TempDir::new().unwrap();
    let registry = JobRegistry::open(JobStore::open(home.path()).unwrap());
    let session = rho_sdk::SessionId::new();
    let job = JobId::generate();
    let record = JobRecord::new_session(job.clone(), home.path().to_owned(), session.clone());
    registry.register(record).unwrap();
    let start = || {
        let turn = TurnRecord {
            prompted_by: Some(PromptedBy::Agent),
            ..TurnRecord::starting(/*key*/ None)
        };
        registry
            .start_turn(&job, turn, CallerContext::ROOT)
            .unwrap();
    };
    let show = |name| registry.set_waiting(&job, &named([name]), Found::New, Pushes::On);
    start();
    let first = show("a");
    assert!(registry.end_grace(&job, /*send*/ true).is_some());
    assert_eq!(registry.push_ended(&job, Reach::Device), Grace::No);
    let (starter, word) = (StarterNotice::Nothing, WordChange::Keep);
    registry
        .end_turn(
            &job,
            TurnEnd::Completed,
            /*outcome*/ None,
            starter,
            word,
            WorkLeft::Nothing,
        )
        .unwrap();
    start();

    let started = registry.get(&job).unwrap().updated_at * 1_000;
    registry.see_at(&session, started + 300);
    let after_its_word = show("b");
    registry.see_at(&session, started + IN_VIEW_MS);
    let after_opening = show("c");

    assert_eq!(
        [first, after_its_word, after_opening],
        [Grace::Began, Grace::No, Grace::Began]
    );
}

// Covers: a person's message that waits in the queue lets one more push go
// as they send it, not again as its turn starts, when they may be long gone
// Owner: job registry
#[test]
fn a_queued_message_counts_as_its_person_coming_back_once() {
    let home = TempDir::new().unwrap();
    let registry = JobRegistry::open(JobStore::open(home.path()).unwrap());
    let job = JobId::generate();
    let session = rho_sdk::SessionId::new();
    registry
        .register(JobRecord::new_session(
            job.clone(),
            home.path().to_owned(),
            session,
        ))
        .unwrap();
    let show_and_push = |name| {
        let grace = registry.set_waiting(&job, &named([name]), Found::New, Pushes::On);
        registry.end_grace(&job, /*send*/ true);
        let _ = registry.push_ended(&job, Reach::Device);
        grace
    };

    let first = show_and_push("a");
    registry.person_queued(&job);
    let sent = show_and_push("b");
    let starting = TurnRecord::starting(/*key*/ None);
    let turn = TurnRecord {
        prompted_by: Some(PromptedBy::Person),
        waited_as: vec![starting.id.clone()],
        ..starting
    };
    registry
        .start_turn(&job, turn, CallerContext::ROOT)
        .unwrap();
    let started = show_and_push("c");

    assert_eq!(
        [first, sent, started],
        [Grace::Began, Grace::Began, Grace::No]
    );
}

// Covers: the job must not grow with every id an agent makes up, nor take
// for new what waits now, and more items at once than it remembers must
// settle rather than count as new in every turn
// Owner: job registry (pure)
#[test]
fn what_it_remembers_is_bounded_and_keeps_what_waits() {
    let mut state = WaitingOnSurfaces::default();
    for turn in 0..(REMEMBERED * 3) as u64 {
        let waiting = items(["standing".to_owned(), format!("turn {turn}")]);
        let _ = state.update(&waiting, Found::New, Pushes::Off, NOW + turn);
    }
    assert_eq!(state.known.len(), REMEMBERED);
    assert!(state.known.contains(&WaitingItemId::for_tests("standing")));

    let too_many = items((0..REMEMBERED * 2).map(|n| format!("many {n}")));
    let _ = state.update(&too_many, Found::New, Pushes::Off, NOW * 2);
    let settled = state.clone();
    let _ = state.update(&too_many, Found::New, Pushes::Off, NOW * 3);
    assert_eq!(state, settled);
    assert_eq!(state.known.len(), REMEMBERED);

    // Nor within one grace period, however long.
    let mut due = WaitingOnSurfaces::default();
    for call in 0..(REMEMBERED * 3) as u64 {
        let _ = due.update(
            &items([format!("call {call}")]),
            Found::New,
            Pushes::On,
            NOW,
        );
    }
    let ItemsPush::Due(due) = due.push else {
        panic!("the grace period runs");
    };
    assert_eq!(due.len(), REMEMBERED);
}

// Covers: what waits, and a push due for it, must outlive the daemon, but
// not the session, of two ends of one grace period only one may send, and a
// daemon that stops while it sends must not leave the session silent
// Owner: job registry
#[test]
fn a_later_daemon_knows_what_waits_and_what_push_is_due() {
    let home = TempDir::new().unwrap();
    let open = || JobRegistry::open(JobStore::open(home.path()).unwrap());
    let session = rho_sdk::SessionId::new();
    let job = JobId::generate();
    let earlier = open();
    // Its worktree is on disk, so the job outlives a delete.
    let record = JobRecord {
        worktree: Some(rho_protocol::SessionWorktree {
            branch: "own".to_owned(),
            path: home.path().to_owned(),
            origin: home.path().to_owned(),
        }),
        ..JobRecord::new_session(job.clone(), home.path().to_owned(), session.clone())
    };
    earlier.register(record).unwrap();
    let began = earlier.set_waiting(&job, &named(["a"]), Found::New, Pushes::On);
    let waiting = earlier.get(&job).unwrap().waiting.wire();
    drop(earlier);

    let later = open();
    assert_eq!(began, Grace::Began);
    assert_eq!(later.get(&job).unwrap().waiting.wire(), waiting);
    assert_eq!(later.graces_left_open(), std::slice::from_ref(&job));
    let due = later.end_grace(&job, /*send*/ true);
    assert_eq!(due.map(|due| due.question), Some("a".to_owned()));
    assert_eq!(later.end_grace(&job, /*send*/ true), None);

    // This one stops while it sends: what began to wait since is due, and
    // what it was sending is not again.
    let during = later.set_waiting(&job, &named(["a", "b"]), Found::New, Pushes::On);
    assert_eq!(during, Grace::No);
    drop(later);
    let last = open();
    assert_eq!(last.graces_left_open(), std::slice::from_ref(&job));
    let due = last.end_grace(&job, /*send*/ true);
    assert_eq!(due.map(|due| due.question), Some("b".to_owned()));

    last.forget_sessions(&[&session]).unwrap();
    assert_eq!(
        open().get(&job).unwrap().waiting,
        WaitingOnSurfaces::default()
    );
}
