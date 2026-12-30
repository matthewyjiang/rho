use std::{fs, path::Path};

use pretty_assertions::assert_eq;
use rho_providers::model::Message;
use rho_sdk::CancellationToken;
use rusqlite::params;

use super::{
    clear_leftovers, clear_text, clear_words, empty_logs, leftovers_are_cleared, pending,
    record_delete, text_is_cleared, words_are_due, MERGE_PERIOD, QUIET,
};
use crate::{
    app::row_locations,
    drafts::{DraftMessage, DraftOwner, DraftStore},
    paths::drafts_database_path,
    session::{
        delete::delete_target_in_roots,
        index,
        persistence::ResolvedSession,
        search_index::{self, older},
        session_root_in, DeleteOptions, Session, SessionOrigin, SessionTarget,
    },
};

/// A Rho home with the session index, the search index and the drafts.
struct Home {
    _dir: tempfile::TempDir,
    sessions: std::path::PathBuf,
    drafts: std::path::PathBuf,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = rho_other_agents::paths::canonicalize(dir.path()).unwrap();
        fs::create_dir(home.join("work")).unwrap();
        Self {
            sessions: session_root_in(&home),
            drafts: drafts_database_path(&home),
            _dir: dir,
        }
    }

    fn cwd(&self) -> std::path::PathBuf {
        self.sessions.with_file_name("work")
    }

    /// Saves session `id`, which says and keeps unsent only its needle.
    fn save(&self, id: &str) {
        self.save_saying(id, &[needle(id)]);
    }

    fn save_saying(&self, id: &str, messages: &[String]) {
        let session = Session::create_with_id_in_root(
            &self.sessions,
            &self.cwd(),
            id,
            None,
            SessionOrigin::Interactive.into(),
        )
        .unwrap();
        for text in messages {
            session.append_message(&Message::user_text(text)).unwrap();
        }
        self.refresh();
        let unsent = DraftMessage {
            text: needle(id),
            ..DraftMessage::default()
        };
        DraftStore::open(&self.drafts)
            .unwrap()
            .save(&DraftOwner::session(id), &unsent, "a", &[])
            .unwrap();
    }

    fn refresh(&self) {
        search_index::refresh(
            &mut search_index::open(&self.sessions).unwrap(),
            &self.sessions,
            /*reconcile*/ true,
            row_locations,
            &CancellationToken::new(),
        )
        .unwrap();
    }

    fn delete(&self, id: &str) {
        let subagents = self.sessions.with_file_name("subagents");
        let target = SessionTarget::new(id, self.cwd());
        delete_target_in_roots(
            &self.sessions,
            &subagents,
            &target,
            &DeleteOptions::default(),
        )
        .unwrap();
    }

    fn folder(&self, id: &str) -> std::path::PathBuf {
        let found = crate::session::persistence::SessionStore::new(&self.sessions, &self.cwd())
            .resolve(id)
            .unwrap();
        found.path.parent().unwrap().to_owned()
    }

    /// The databases, by name, that hold `text` on disk, logs included.
    fn holding(&self, text: &str) -> Vec<String> {
        let mut holding: Vec<_> = [self.sessions.as_path(), self.drafts.parent().unwrap()]
            .into_iter()
            .flat_map(|folder| fs::read_dir(folder).unwrap())
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_file() && holds(path, text))
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        holding.sort();
        holding
    }

    /// Clears the text of what is pending, as the daemon does; the id of
    /// each it cleared, if it was deleted.
    fn clear_texts(&self) -> Vec<Option<String>> {
        let gone = pending(&self.sessions).unwrap().gone;
        gone.iter()
            .filter(|gone| {
                let is_cleared = clear_text(&self.sessions, gone).unwrap();
                if is_cleared {
                    text_is_cleared(&self.sessions, gone).unwrap();
                }
                is_cleared
            })
            .map(|gone| gone.deleted().map(Into::into))
            .collect()
    }

    /// How many sessions something is still to clear of.
    fn entries(&self) -> usize {
        let db = index::open_index(&self.sessions).unwrap();
        let connection = db.lock().unwrap();
        connection
            .query_row("select count(*) from to_clear", [], |row| row.get(0))
            .unwrap()
    }
}

/// The text of session `id`, which no path holds. The index cuts an ending
/// off a word, as the last letter of "needle", so it has none.
fn needle(id: &str) -> String {
    format!("{id}zq7")
}

fn holds(path: &Path, text: &str) -> bool {
    let bytes = fs::read(path).unwrap();
    bytes
        .windows(text.len())
        .any(|found| found == text.as_bytes())
}

// Covers: after a delete is cleared, no database or log of one holds a byte
// of the session's text, also once an earlier merge left one segment, while a
// kept session's stays searchable; the clearing says so only then, so a
// daemon that ends before it goes on.
// Owner: clearing deleted sessions.
#[test]
fn a_cleared_delete_leaves_no_text() {
    let home = Home::new();
    let stopping = CancellationToken::new();
    home.save("kept");
    clear_leftovers(&home.sessions, &stopping).unwrap();
    leftovers_are_cleared(&home.sessions).unwrap();
    assert!(!pending(&home.sessions).unwrap().leftovers);

    for id in ["first", "second", "third"] {
        home.save(id);
        assert_ne!(home.holding(&needle(id)), Vec::<String>::new(), "{id}");
        home.delete(id);
        assert_eq!(home.clear_texts(), [Some(id.into())]);
        assert_eq!(home.entries(), 1, "{id}");
        clear_words(&home.sessions, &stopping).unwrap();
        empty_logs(&home.sessions).unwrap();
        assert_eq!(home.holding(&needle(id)), Vec::<String>::new(), "{id}");
        assert_eq!(home.entries(), 0, "{id}");
    }

    let kept: usize = search_index::open(&home.sessions)
        .unwrap()
        .query_row(
            "select count(*) from evidence where evidence match 'keptzq7'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept, 1);
}

// Covers: a deleted session's text left in the index of an older rho, which
// searches still read while the new one is built, or words of it left once
// that is done. Owner: clearing deleted sessions.
#[test]
fn a_cleared_delete_leaves_no_text_in_an_older_index() {
    let home = Home::new();
    for name in ["gone", "kept"] {
        home.save(name);
    }
    older::tests::index_as_an_older_rho(&home.sessions);
    let new = search_index::open(&home.sessions).unwrap();
    let cursor: (String, i64) = new
        .query_row("select * from cursor", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap();
    new.execute("delete from cursor", []).unwrap();
    let older = rusqlite::Connection::open(older::path(&home.sessions)).unwrap();

    home.delete("gone");
    assert_eq!(home.clear_texts(), [Some("gone".into())]);
    let clear = || clear_leftovers(&home.sessions, &CancellationToken::new()).unwrap();
    clear();
    let left: String = older
        .query_row("select group_concat(text) from evidence", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(left, needle("kept"), "searches still read it");
    drop(older);
    new.execute(
        "insert into cursor values(?1,?2)",
        params![cursor.0, cursor.1],
    )
    .unwrap();
    clear();
    empty_logs(&home.sessions).unwrap();

    assert_eq!(home.holding(&needle("gone")), Vec::<String>::new());
}

/// `count` different words.
fn words(count: usize) -> String {
    (0..count).map(|word| format!(" a{word}")).collect()
}

// Covers: a merge others write between two steps of still takes every word of
// a deleted session with it.
// Owner: clearing deleted sessions.
#[test]
fn a_merge_ends_though_others_write() {
    let home = Home::new();
    // Enough words before the deleted one that the first steps of one page
    // do not get to it.
    home.save_saying("kept", &[words(4_000)]);
    home.save("deleted");
    home.delete("deleted");
    assert_eq!(home.clear_texts(), [Some("deleted".into())]);

    let search = search_index::open(&home.sessions).unwrap();
    let mut others = ["one", "two"].into_iter();
    search_index::merge_words(&search, /*pages*/ 1, || {
        for id in others.by_ref() {
            home.save(id);
        }
        Ok(())
    })
    .unwrap();

    assert_eq!(others.next(), None, "the merge took more than one step");
    empty_logs(&home.sessions).unwrap();
    assert_eq!(home.holding(&needle("deleted")), Vec::<String>::new());
}

/// Merges the words of `home` in steps of `pages`.
fn merge(home: &Home, pages: i64) {
    let search = search_index::open(&home.sessions).unwrap();
    search_index::merge_words(&search, pages, || Ok(())).unwrap();
}

/// Deletes session `id` and merges in steps of `pages`: none of it is left.
fn assert_merge_clears(home: &Home, id: &str, pages: i64) {
    home.delete(id);
    assert_eq!(home.clear_texts(), [Some(id.into())]);
    merge(home, pages);
    empty_logs(&home.sessions).unwrap();
    assert_eq!(home.holding(&needle(id)), Vec::<String>::new(), "{id}");
}

// Covers: the mark that a word was deleted, which holds the word, left in a
// small index, whose segments FTS5 has on one level.
// Owner: clearing deleted sessions.
#[test]
fn a_merge_of_a_small_index_keeps_no_mark_of_a_deleted_word() {
    let home = Home::new();
    // More than a page of the index, then less.
    for (id, count) in [("long", 1_500), ("short", 0)] {
        home.save_saying(id, &[format!("{}{}", needle(id), words(count))]);
        // So that the mark comes to a segment of its own.
        merge(&home, search_index::MERGE_PAGES);
        assert_merge_clears(&home, id, search_index::MERGE_PAGES);
    }
}

// Covers: such a mark left by a merge of several steps, where earlier merges
// put what is kept above all that came since, also with more saved after it.
// Owner: clearing deleted sessions.
#[test]
fn a_merge_in_steps_keeps_no_mark_of_a_deleted_word() {
    let home = Home::new();
    // FTS5 moves segments by their size: more is kept than deleted.
    home.save_saying("kept", &[words(700)]);
    for (id, saved_after) in [("first", None), ("second", None), ("third", Some("larger"))] {
        home.save_saying(id, &[format!("{}{}", needle(id), words(300))]);
        if let Some(larger) = saved_after {
            home.save_saying(larger, &[words(700)]);
        }
        assert_merge_clears(&home, id, /*pages*/ 1);
    }
}

// Covers: such a mark left where almost all was deleted: levels stay empty
// above the few segments, and the merge's first step makes the index small.
// Owner: clearing deleted sessions.
#[test]
fn a_merge_of_an_index_that_shrank_keeps_no_mark_of_a_deleted_word() {
    let home = Home::new();
    home.save_saying("kept", &[words(1)]);
    // Pages for a merge in steps of so many, then for many of one word.
    let pages = 5;
    home.save_saying("large", &[words(1_500)]);
    merge(&home, pages);
    assert_merge_clears(&home, "large", pages);
    let repeated = " again".repeat(20_000);
    home.save_saying("last", &[format!("{}{repeated}", needle("last"))]);
    assert_merge_clears(&home, "last", pages);
}

// Covers: a deleted session copied back, its transcript last, loses nothing
// to the clearing, which goes on for as long as its words wait; and its files
// being away after that is no delete.
// Owner: clearing deleted sessions.
#[test]
fn a_restored_session_is_no_longer_a_deleted_one() {
    let home = Home::new();
    home.save("restored");
    let folder = home.folder("restored");
    let transcript = fs::read(folder.join("session.jsonl")).unwrap();
    home.delete("restored");
    assert_eq!(home.clear_texts(), [Some("restored".into())]);

    fs::create_dir_all(folder.join("recall")).unwrap();
    assert_eq!(home.clear_texts(), []);
    assert!(folder.join("recall").is_dir());

    fs::write(folder.join("session.jsonl"), transcript).unwrap();
    index::reconcile_all_workspaces(&home.sessions).unwrap();
    fs::rename(&folder, home.cwd().join("elsewhere")).unwrap();
    index::reconcile_all_workspaces(&home.sessions).unwrap();
    assert_eq!(home.clear_texts(), [None]);
}

// Covers: a session whose files are away counts as gone but not as deleted,
// and no longer as gone once they are back; neither does one whose delete was
// named and then refused. Otherwise a moved folder or a home not mounted
// costs a session its job, and with it its limit.
// Owner: clearing deleted sessions.
#[test]
fn only_a_delete_counts_as_one() {
    let home = Home::new();
    home.save("away");
    let folder = home.folder("away");
    let elsewhere = home.cwd().join("elsewhere");
    fs::rename(&folder, &elsewhere).unwrap();
    home.refresh();
    index::reconcile_all_workspaces(&home.sessions).unwrap();
    assert_eq!(pending(&home.sessions).unwrap().gone.len(), 1);

    fs::rename(&elsewhere, &folder).unwrap();
    assert_eq!((home.clear_texts(), home.entries()), (vec![], 0));

    record_delete(
        &home.sessions,
        &ResolvedSession {
            id: "away".into(),
            cwd: home.cwd(),
            path: folder.join("session.jsonl"),
        },
    )
    .unwrap();
    assert_eq!((home.clear_texts(), home.entries()), (vec![], 0));

    // The entry went, so moving the folder now is no delete.
    index::reconcile_all_workspaces(&home.sessions).unwrap();
    fs::rename(&folder, &elsewhere).unwrap();
    index::reconcile_all_workspaces(&home.sessions).unwrap();
    assert_eq!(home.clear_texts(), [None]);
}

// Covers: a merge, which rewrites gigabytes on a large index, runs neither
// after every pause in a day of deletes nor never when they don't pause; and
// a restart keeps both times, as the caller reads them from the index.
// Owner: clearing deleted sessions.
#[test]
fn words_wait_for_a_pause_and_a_day_between_merges() {
    let (quiet, day) = (QUIET.as_secs(), MERGE_PERIOD.as_secs());
    let now = 100 * day;
    let recently = Some(now - day + 1);
    // (label, when sessions were deleted, last merge, due)
    let cases = [
        ("nothing", vec![], None, false),
        ("pause, first merge", vec![now - quiet], None, true),
        ("pause, a day on", vec![now - quiet], Some(now - day), true),
        ("pause, too soon", vec![now - quiet], recently, false),
        ("no pause", vec![now - quiet, now - 1], None, false),
        ("no pause for a day", vec![now - day, now - 1], None, true),
        ("a clock set back", vec![now + day], Some(now + day), true),
    ];
    for (label, deleted, last, due) in cases {
        assert_eq!(words_are_due(now, &deleted, last), due, "{label}");
    }
}
