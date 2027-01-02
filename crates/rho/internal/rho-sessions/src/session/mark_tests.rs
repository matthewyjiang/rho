use std::{fs, path::Path};

use pretty_assertions::assert_eq;
use rusqlite::params;
use tempfile::TempDir;

use super::super::{
    persistence::{session_dir_in_root, test_transcript},
    SessionSummary,
};
use super::*;

const ID: &str = "11111111-2222-4333-8444-555555555555";

/// When the transcripts here were last saved: long before any test runs,
/// so a mark that moved `updated_at` to its own time would show.
const SAVED_AT: u64 = 1_700_000_000;

/// Saves session [`ID`] in `cwd` under `root`, its transcript holding
/// `prompts`, last saved at `saved_at`.
fn save(root: &Path, cwd: &Path, saved_at: u64, prompts: &[&str]) {
    let dir = session_dir_in_root(root, cwd);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(format!("{SAVED_AT}_{ID}.jsonl")),
        test_transcript(cwd, ID, saved_at, prompts),
    )
    .unwrap();
}

/// The one session saved in `cwd` under `root`, as a list reports it.
fn listed(root: &Path, cwd: &Path) -> SessionSummary {
    let sessions = Session::list_in_root_for_test(root, cwd).unwrap();
    let [session] = <[_; 1]>::try_from(sessions).expect("one session is saved");
    session
}

/// Asks for `asked` as session [`ID`]'s mark; `None` clears it.
fn mark(root: &Path, cwd: &Path, asked: Option<NewMark>) -> Change {
    arrange(root, &workspace_key(cwd), ID, |before, now| match asked {
        Some(mark) => mark.on(before, now),
        None => Arranged {
            mark: None,
            ..before
        },
    })
    .unwrap()
}

/// A session marked `mark` that nobody moved.
fn unmoved(mark: Option<SessionMark>) -> Arranged {
    Arranged { mark, place: None }
}

// Covers: a mark is saved with the session and listed with it; setting,
// replacing and clearing it leave everything else the list reports as it
// was, `updated_at` above all, which clients compare a done mark with; a
// later save of the transcript moves `updated_at` and keeps the mark; and
// the store stamps the time a mark is set, on its own clock, taking only a
// snooze's end from the caller. A mark written to the transcript, or lost
// to a re-summary, fails here. Owner: session store.
#[test]
fn a_mark_is_listed_and_leaves_the_rest_of_the_session_as_it_was() {
    let (root, cwd) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (root, cwd) = (root.path(), cwd.path());
    save(root, cwd, SAVED_AT, &["first"]);
    let saved = listed(root, cwd);

    let done = mark(root, cwd, Some(NewMark::Done));
    let Some(SessionMark::Done { at }) = done.after.mark else {
        panic!("the session is marked done, not {:?}", done.after);
    };
    let marked = listed(root, cwd);
    let snoozed = mark(
        root,
        cwd,
        Some(NewMark::Snoozed {
            until: SAVED_AT + 60,
        }),
    );
    save(root, cwd, SAVED_AT + 500, &["first", "second"]);
    let saved_again = listed(root, cwd);
    let cleared = mark(root, cwd, None);
    let unmarked = listed(root, cwd);

    let snooze = Some(SessionMark::Snoozed {
        until: SAVED_AT + 60,
    });
    let later = SessionSummary {
        // `test_transcript` stamps the header it rewrites with the save's
        // time too.
        created_at: SAVED_AT + 500,
        updated_at: SAVED_AT + 500,
        message_count: 2,
        last_user_message: Some("second".into()),
        ..saved.clone()
    };
    assert_eq!(
        (
            (saved.updated_at, saved.mark, at > SAVED_AT),
            (done.before, marked),
            snoozed,
            saved_again,
            cleared,
            unmarked,
        ),
        (
            (SAVED_AT, None, true),
            (
                unmoved(None),
                SessionSummary {
                    mark: done.after.mark.clone(),
                    ..saved
                }
            ),
            Change {
                before: done.after,
                after: unmoved(snooze.clone()),
            },
            SessionSummary {
                mark: snooze.clone(),
                ..later.clone()
            },
            Change {
                before: unmoved(snooze),
                after: unmoved(None),
            },
            later,
        )
    );
}

// Covers: a pinned session's place that an earlier Rho saved in its mark lost
// as this one reads the session, or as it marks it; and, once it keeps the
// place beside the mark, a later move by that earlier Rho, which still saves
// it in the mark, passed over for the place from before.
// Owner: session store.
#[test]
fn a_place_an_earlier_rho_saved_in_the_mark_is_the_sessions() {
    let (root, cwd) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (root, cwd) = (root.path(), cwd.path());
    save(root, cwd, SAVED_AT, &["first"]);
    listed(root, cwd);
    let mut places = Vec::new();
    let mut expected = Vec::new();

    for at in [SAVED_AT, SAVED_AT + 60] {
        let place = Place::since(at, ID);
        let earlier = serde_json::json!({"kind": "pinned", "at": SAVED_AT, "place": place});
        (open_index(root).unwrap().lock().unwrap())
            .execute("update sessions set mark = ?1", [earlier.to_string()])
            .unwrap();
        places.push(listed(root, cwd).place);
        mark(root, cwd, Some(NewMark::Done));
        places.push(listed(root, cwd).place);
        expected.extend([Some(place.clone()), Some(place)]);
    }

    assert_eq!(places, expected);
}

// Covers: a session nothing is saved under has no mark to change, which
// the daemon answers as `SessionNotFound`. Owner: session store.
#[test]
fn a_missing_session_has_no_mark_to_change() {
    let (root, cwd) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (root, cwd) = (root.path(), cwd.path());
    save(root, cwd, SAVED_AT, &["first"]);

    let missing = arrange(root, &workspace_key(cwd), "no-such-session", |it, _| it)
        .map_err(|error| error.is::<NoSessionFound>());

    assert_eq!(missing.map(|_| ()), Err(true));
}

// Covers: a mark this Rho cannot read, as a later Rho may save, reads as
// none rather than failing the list for every session beside it, and
// clearing it removes it, though it read as none already.
// Owner: session store.
#[test]
fn an_unreadable_mark_reads_as_none_and_can_be_cleared() {
    let (root, cwd) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (root, cwd) = (root.path(), cwd.path());
    save(root, cwd, SAVED_AT, &["first"]);
    let saved = listed(root, cwd);
    let column = || {
        let index = open_index(root).unwrap();
        let index = index.lock().unwrap();
        index
            .query_row("select mark from sessions where id = ?1", [ID], |row| {
                row.get::<_, Option<String>>(0)
            })
            .unwrap()
    };
    let newer = r#"{"kind":"archived","at":1}"#;
    open_index(root)
        .unwrap()
        .lock()
        .unwrap()
        .execute(
            "update sessions set mark = ?1 where id = ?2",
            params![newer, ID],
        )
        .unwrap();

    let read = (listed(root, cwd), column());
    mark(root, cwd, None);

    assert_eq!((read, column()), ((saved, Some(newer.to_owned())), None));
}

// Covers: a session the person snoozed or is done with sends no push for
// what waits in it, but one whose snooze ended, or that went on since it
// was done, by a save or by a turn that has saved nothing yet, does; only
// the one that is done is not woken for a lost background task, since
// nothing wakes a snoozed one for it later
// Owner: session store
#[test]
fn a_session_is_put_away_until_its_snooze_ends_or_it_goes_on() {
    let (home, cwd) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (root, cwd) = (session_root_in(home.path()), cwd.path());
    save(&root, cwd, SAVED_AT, &["first"]);
    listed(&root, cwd);
    let later = unix_timestamp_secs() + 1_000;
    // (mark, last turn moved at, put away, done)
    let cases = [
        (None, SAVED_AT, false, false),
        (Some(NewMark::Pinned), SAVED_AT, false, false),
        (Some(NewMark::Snoozed { until: later }), later, true, false),
        (
            Some(NewMark::Snoozed { until: SAVED_AT }),
            SAVED_AT,
            false,
            false,
        ),
        (Some(NewMark::Done), SAVED_AT, true, true),
        (Some(NewMark::Done), later, false, false),
    ];
    for (asked, moved_at, put_away, done) in cases {
        mark(&root, cwd, asked.clone());
        assert_eq!(
            (
                Session::is_put_away(home.path(), ID, moved_at, None).unwrap(),
                Session::is_done(home.path(), ID, moved_at).unwrap(),
            ),
            (put_away, done),
            "{asked:?} moved at {moved_at}"
        );
    }
}

// Covers: a session's mark and `updated_at` are read each time its work may be
// over. A save that waits for a slow disk holds the index's write connection,
// and must not hold that read up; the read still sees the mark saved last.
// Owner: session marks.
#[test]
fn a_mark_is_read_while_a_save_is_under_way() {
    let (root, cwd) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    save(root.path(), cwd.path(), SAVED_AT, &["prompt"]);
    listed(root.path(), cwd.path());
    let made = mark(root.path(), cwd.path(), Some(NewMark::Done))
        .after
        .mark;
    assert!(made.is_some());

    let index = open_index(root.path()).unwrap();
    let saving = index.lock().unwrap();
    let (read, answer) = std::sync::mpsc::channel();
    let (sessions, key) = (root.path().to_owned(), workspace_key(cwd.path()));
    std::thread::spawn(move || read.send(super::listed(&sessions, &key, ID).unwrap()));
    // A failure bound: a read that waits for the save never comes.
    let answer = answer.recv_timeout(std::time::Duration::from_secs(30));
    drop(saving);

    assert_eq!(answer.ok(), Some(Some((made, SAVED_AT))));
}

// Covers: a session whose work is over shows as done, as of its last
// activity at the earliest, also one a person marked or put back before, or
// snoozed until before then; not one they pinned, put back since, or snoozed
// past then, which comes back as its snooze ends. Until then their mark shows
// as it is.
// Owner: session store
#[test]
fn a_finished_session_shows_as_done_unless_the_person_set_it_apart() {
    use SessionMark::{Done, Kept, Pinned, Snoozed};
    const ACTIVE_AT: u64 = 1_030;
    let finished = Some(1_000_500);
    let done = Some(Done { at: ACTIVE_AT });
    let pinned = Some(Pinned { at: 900 });
    let cases = [
        (None, done.clone()),
        (Some(Done { at: 900 }), done.clone()),
        (Some(Kept { at: 999 }), done.clone()),
        (Some(Kept { at: 1_000 }), Some(Kept { at: 1_000 })),
        (Some(Snoozed { until: 999 }), done),
        (
            Some(Snoozed { until: 1_001 }),
            Some(Snoozed { until: 1_001 }),
        ),
        (pinned.clone(), pinned),
    ];
    for (saved, expected) in cases {
        assert_eq!(
            SessionMark::shown(saved.clone(), finished, ACTIVE_AT),
            expected
        );
        assert_eq!(SessionMark::shown(saved.clone(), None, ACTIVE_AT), saved);
    }
}
