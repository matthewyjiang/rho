use std::{
    collections::{HashMap, HashSet},
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

use pretty_assertions::assert_eq;
use rho_sdk::model::Message;

use super::{
    find_in_root, list_in_root, owned_in_root, reconcile_when_due, retain_listable,
    top_after_in_root, CatalogError, CatalogPage, Cursor, DEFAULT_PAGE_SIZE,
};
use crate::session::{
    index, layout::session_dir_in_root, Session as StoredSession, SessionOrigin, SessionProvenance,
    SessionSummary, SessionTarget,
};

fn summary(id: &str, cwd: &Path, updated_at: u64, message_count: u64) -> SessionSummary {
    SessionSummary {
        id: id.to_owned(),
        path: cwd.join(format!("{id}.jsonl")),
        cwd: cwd.to_path_buf(),
        created_at: 0,
        updated_at,
        message_count,
        title: Some(format!("title {id}")),
        first_user_message: None,
        last_user_message: None,
        added_dirs: Vec::new(),
        origin: None,
        agent: None,
        started_by: None,
        runs_on: None,
        mark: None,
        place: None,
    }
}

/// The first page of the sessions saved in `cwd` under `root`, none of whose
/// worktrees the daemon removed.
fn list(root: &Path, cwd: Option<&Path>) -> Result<CatalogPage, CatalogError> {
    list_in_root(root, cwd, None, DEFAULT_PAGE_SIZE, &HashMap::new())
}

/// A session saved in `cwd` under `root` with one user message, so it is
/// listed; its id.
fn saved_session(root: &Path, cwd: &Path) -> String {
    let saved = StoredSession::create_in_root(root, cwd).unwrap();
    saved
        .append_message(&Message::user_text("list me"))
        .unwrap();
    saved.id().to_owned()
}

// Covers: a client that follows next_cursor, as Zed's thread import does
// through ACP's session/list, or any daemon client through
// rho/session/list, must see every resumable session exactly once, newest
// first, even when a page boundary splits sessions saved in the same
// second, or one id saved in two workspaces; empty sessions and sessions in
// deleted workspaces must not be offered, but one whose own worktree the
// daemon removed must, as attach adds it back.
// Owner: session catalog paging
#[test]
fn following_cursors_lists_each_resumable_session_once() {
    let size = DEFAULT_PAGE_SIZE.get();
    let root = tempfile::tempdir().unwrap();
    let (first, second) = (root.path().join("a"), root.path().join("b"));
    std::fs::create_dir(&first).unwrap();
    std::fs::create_dir(&second).unwrap();
    let gone = root.path().join("deleted-workspace");
    let summary = |id: &str, cwd: &Path, updated_at, messages| SessionSummary {
        path: root
            .path()
            .join("files")
            .join(format!("{id}{updated_at}{}", cwd.ends_with("b"))),
        ..summary(id, cwd, updated_at, messages)
    };
    let mut saved = (0..size * 2 + 1)
        .map(|n| summary(&format!("{n:04}"), &first, 10_000 - n as u64 / 3, 2))
        .collect::<Vec<_>>();
    // The last entry of page one, saved again in the second workspace, so
    // the first page ends between the two.
    let twin = summary(&saved[size - 1].id, &second, saved[size - 1].updated_at, 2);
    saved.insert(size, twin);
    saved.push(summary("pruned", &gone, 1, 2));
    // The daemon removed what the orphan's id worked in, but elsewhere.
    let pruned = HashMap::from([
        ("pruned".to_owned(), gone.clone()),
        ("orphan".to_owned(), root.path().join("elsewhere")),
        ("empty-pruned".to_owned(), gone.clone()),
    ]);
    let mut store = saved.clone();
    store.push(summary("empty", &first, 20_000, 0));
    store.push(summary("orphan", &gone, 20_000, 2));
    store.push(summary("empty-pruned", &gone, 20_000, 0));
    store.reverse();
    // Fills the index, before the rows below stand in for saved sessions.
    list(root.path(), None).unwrap();
    let index = index::open_index(root.path()).unwrap();
    for row in &store {
        std::fs::create_dir_all(row.path.parent().unwrap()).unwrap();
        std::fs::write(&row.path, "").unwrap();
        index
            .lock()
            .unwrap()
            .execute(
                "insert into sessions
                    (workspace_key, id, cwd, path, created_at, updated_at, message_count)
                 values (?3, ?1, ?3, ?2, 0, ?4, ?5)",
                (
                    &row.id,
                    row.path.to_str().unwrap(),
                    row.cwd.to_str().unwrap(),
                    row.updated_at as i64,
                    row.message_count as i64,
                ),
            )
            .unwrap();
    }

    let mut listed = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let next = list_in_root(
            root.path(),
            None,
            cursor.as_deref(),
            DEFAULT_PAGE_SIZE,
            &pruned,
        )
        .unwrap();
        pages += 1;
        listed.extend(
            next.sessions
                .into_iter()
                .map(|summary| (summary.id, summary.cwd)),
        );
        match next.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }

    let expected = saved
        .iter()
        .map(|summary| (summary.id.clone(), summary.cwd.clone()))
        .collect::<Vec<_>>();
    assert_eq!((pages, listed), (3, expected));
}

// Covers: a client that puts workers under the session that started them needs
// the rows a person sees at once with the first page, even below more workers
// than a page holds: the later main rows that are not put away, and the starters
// of that page and of sessions at work, each as its own page has it; and none
// when a page can't hold them all.
// Owner: session catalog paging
#[test]
fn the_first_page_brings_the_top_sessions_of_later_ones() {
    let home = tempfile::tempdir().unwrap();
    let (root, cwd) = (home.path().join("sessions"), home.path().join("a"));
    std::fs::create_dir_all(&cwd).unwrap();
    // Fills the index, before the rows below stand in for saved sessions.
    list(&root, None).unwrap();
    let index = index::open_index(&root).unwrap();
    for (age, (id, agent, starter, mark, origin)) in [
        ("solo", "default", "", "", "daemon"),
        ("worker-1", "default", "middle", "", "daemon"),
        ("worker-2", "default", "solo", "", "daemon"),
        ("worker-3", "default", "solo", "", "daemon"),
        ("worker-4", "default", "script", "", "daemon"),
        ("worker-5", "default", "solo", "", "daemon"),
        ("script", "default", "", "", "run"),
        ("resting", "default", "of-resting", "", "daemon"),
        ("started-lead", "lead", "solo", "", "daemon"),
        ("pinned-worker", "default", "solo", "pinned", "daemon"),
        ("orphan", "default", "script", "", "daemon"),
        ("put-away", "default", "", "done", "daemon"),
        ("middle", "default", "bottom", "", "daemon"),
        ("at-work", "default", "of-working", "", "daemon"),
        ("of-working", "default", "solo", "", "daemon"),
        ("of-resting", "default", "solo", "", "daemon"),
        ("bottom", "default", "solo", "", "daemon"),
    ]
    .into_iter()
    .enumerate()
    {
        let path = home.path().join(id);
        std::fs::write(&path, "").unwrap();
        let starter = Some(starter).filter(|id| !id.is_empty());
        let agent = serde_json::json!({"read_at": [0, 0], "agent": agent, "started_by": starter});
        let row = (
            id,
            cwd.to_str().unwrap(),
            path.to_str().unwrap(),
            1000 - age as i64,
            agent.to_string(),
            (!mark.is_empty()).then(|| format!(r#"{{"kind":"{mark}","at":5000}}"#)),
            format!("\"{origin}\""),
        );
        let insert = "insert into sessions (workspace_key, id, cwd, path, created_at, updated_at,
                          message_count, agent_starter, mark, origin)
                      values (?2, ?1, ?2, ?3, 0, ?4, 2, ?5, ?6, ?7)";
        index.lock().unwrap().execute(insert, row).unwrap();
    }

    let limit = NonZeroUsize::new(6).unwrap();
    let mut pages: Vec<CatalogPage> = Vec::new();
    loop {
        let cursor = pages
            .last()
            .map(|page| page.next_cursor.as_deref().unwrap());
        let page = list_in_root(&root, None, cursor, limit, &HashMap::new()).unwrap();
        let is_last = page.next_cursor.is_none();
        pages.push(page);
        if is_last {
            break;
        }
    }

    let at_work = HashSet::from([rho_sdk::SessionId::from_string("at-work").unwrap()]);
    let top = |page, limit| {
        top_after_in_root(&root, page, &at_work, None, limit, &HashMap::new()).unwrap()
    };
    let short = NonZeroUsize::new(4).unwrap();
    let page = list_in_root(&root, None, None, short, &HashMap::new()).unwrap();
    assert_eq!(top(&page, short), []);
    let (first, last) = (top(&pages[0], limit), top(&pages[2], limit));
    let listed: Vec<_> = pages.into_iter().flat_map(|page| page.sessions).collect();
    let row = |id: &str| listed.iter().find(|row| row.id == id).unwrap().clone();
    let expected = ["started-lead", "orphan", "middle", "of-working", "bottom"];
    let expected = expected.map(row).to_vec();
    assert_eq!((listed.len(), first, last), (16, expected, vec![]));
}

// Covers: a list must not wait for a look at every session's file, which took
// minutes on a slow disk, or for a writer of the index; yet a session whose row
// was never written, as by a process killed while it saved, is listed once a
// reconcile ran, and an index that lacks most sessions, as after it was
// deleted, is filled before the first list rather than taken for complete.
// Owner: session catalog
#[test]
fn a_list_reads_only_the_index_once_it_was_filled() {
    let root = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let cwd = rho_other_agents::paths::canonicalize(folder.path()).unwrap();
    let ids = || {
        let page = list(root.path(), None).unwrap();
        let mut ids: Vec<_> = page.sessions.into_iter().map(|row| row.id).collect();
        ids.sort();
        ids
    };
    let first = saved_session(root.path(), &cwd);
    let index = index::open_index(root.path()).unwrap();
    let forget = |id: &str| {
        let db = index.lock().unwrap();
        db.execute("delete from sessions where id = ?1", [id])
            .unwrap();
    };
    forget(&first);
    // One saved before anything listed the new index.
    let saved_since = saved_session(root.path(), &cwd);
    let of_new_index = ids();
    let copied_in = saved_session(root.path(), &cwd);
    forget(&copied_in);
    let writer = rusqlite::Connection::open(root.path().join("index.sqlite3")).unwrap();
    writer.execute_batch("begin immediate").unwrap();
    let before = ids();
    drop(writer);
    index::reconcile_all_workspaces(root.path()).unwrap();
    let sorted = |mut ids: Vec<String>| {
        ids.sort();
        ids
    };
    let known = sorted(vec![first, saved_since]);
    let all = sorted([known.clone(), vec![copied_in]].concat());
    assert_eq!([of_new_index, before, ids()], [known.clone(), known, all]);
}

// Covers: a home that moved, was listed there and moved back must not list
// empty, though its index was filled under this name before.
// Owner: session catalog
#[cfg(unix)]
#[test]
fn a_home_that_moved_away_and_back_lists_its_sessions() {
    let base = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let cwd = rho_other_agents::paths::canonicalize(folder.path()).unwrap();
    let [home, away] = ["home", "away"].map(|name| base.path().join(name));
    let saved = saved_session(&home, &cwd);
    let ids = |root: &Path| -> Vec<_> {
        let page = list(root, None).unwrap();
        page.sessions.into_iter().map(|row| row.id).collect()
    };

    let before = ids(&home);
    std::fs::rename(&home, &away).unwrap();
    let moved = ids(&away);
    std::fs::rename(&away, &home).unwrap();

    assert_eq!(
        [before, moved, ids(&home)],
        [(); 3].map(|()| vec![saved.clone()])
    );
}

// Covers: a page must not offer a session whose file is gone, but show the next
// one in its place; and a workspace is listed from its transcripts when the
// index can't be read.
// Owner: session catalog against the session store
#[test]
fn a_page_is_filled_past_a_deleted_file_and_without_an_index() {
    let root = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let cwd = rho_other_agents::paths::canonicalize(folder.path()).unwrap();
    for id in ["deleted", "kept"] {
        saved(root.path(), &cwd, id, SessionOrigin::Daemon.into());
    }
    let index = index::open_index(root.path()).unwrap();
    let change = |sql| index.lock().unwrap().execute_batch(sql).unwrap();
    list(root.path(), None).unwrap();
    change("update sessions set updated_at = 100 + (id = 'deleted')");
    let first = || {
        let one = std::num::NonZeroUsize::MIN;
        let page = list_in_root(root.path(), Some(&cwd), None, one, &HashMap::new()).unwrap();
        let ids: Vec<_> = page.sessions.iter().map(|row| row.id.clone()).collect();
        let deleted = page.sessions.into_iter().next().map(|row| row.path);
        ((ids.join(" "), page.next_cursor.is_some()), deleted)
    };
    let (before, path) = first();
    std::fs::remove_file(path.unwrap()).unwrap();
    let (after, _) = first();
    change("drop table sessions");
    let (without_an_index, _) = first();

    let kept = ("kept".to_owned(), false);
    assert_eq!(
        [before, after, without_an_index],
        [("deleted".to_owned(), true), kept.clone(), kept]
    );
}

// Covers: a session looked up by id is the one the list shows, not a copy whose
// workspace is gone, a script's, or one with nothing saved; and one whose row
// was never written, or lacks its later saves, is found by its file. A title is
// that of the copy in the workspace asked for.
// Owner: session catalog (lookup by id)
#[test]
fn a_lookup_by_id_finds_what_the_list_shows_or_lacks() {
    let root = tempfile::tempdir().unwrap();
    let (here, gone) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let cwd = rho_other_agents::paths::canonicalize(here.path()).unwrap();
    let gone_dir = rho_other_agents::paths::canonicalize(gone.path()).unwrap();
    for id in ["twin", "unwritten", "behind"] {
        saved(root.path(), &cwd, id, SessionOrigin::Daemon.into());
    }
    for id in ["twin", "lost"] {
        saved(root.path(), &gone_dir, id, SessionOrigin::Daemon.into());
    }
    saved(root.path(), &cwd, "script", SessionOrigin::Run.into());
    drop(gone);
    list(root.path(), None).unwrap();
    let index = index::open_index(root.path()).unwrap();
    let change = |sql| index.lock().unwrap().execute_batch(sql).unwrap();
    change("update sessions set title = cwd where id = 'twin'");

    let found = ["twin", "unwritten", "behind", "lost", "script", "twi"].map(|id| {
        change("delete from sessions where id = 'unwritten'");
        change("update sessions set message_count = 0, file_size = 1 where id = 'behind'");
        find_in_root(root.path(), id).unwrap()
    });
    let listed = list(root.path(), None).unwrap().sessions;
    let shown = |id: &str| listed.iter().find(|row| row.id == id).cloned();
    assert!(listed.len() == 3, "{listed:?}");
    let [twin, unwritten, behind] = ["twin", "unwritten", "behind"].map(shown);
    assert_eq!(found, [twin, unwritten, behind, None, None, None]);
    let titles = [&gone_dir, &cwd].map(|cwd| index::title(root.path(), cwd, "twin").unwrap());
    let text = |path: &Path| Some(path.to_str().unwrap().to_owned());
    assert_eq!(titles, [text(&gone_dir), text(&cwd)]);
}

// Covers: the look at the files behind a list runs again once its rest is over,
// or a save lost its row, and not before; one at a time; and soon after one
// failed. It makes no index, as `--no-save` leaves no file.
// Owner: session catalog (repair behind a list)
#[test]
fn a_look_behind_a_list_runs_when_it_is_due() {
    let root = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let cwd = rho_other_agents::paths::canonicalize(folder.path()).unwrap();
    let (due, row_missed, start) = (Mutex::new(None), AtomicBool::new(false), Instant::now());
    let at = |seconds| start + Duration::from_secs(seconds);
    let look = |seconds| reconcile_when_due(root.path(), &due, &row_missed, at(seconds));
    look(0).unwrap();
    assert!(!index::database_path(root.path()).exists());

    let id = saved_session(root.path(), &cwd);
    let index = index::open_index(root.path()).unwrap();
    // Whether a look at `seconds` finds the session, whose row is lost.
    let finds = |seconds| {
        let db = || index.lock().unwrap();
        db().execute("delete from sessions", []).unwrap();
        look(seconds).unwrap();
        let ids = "select count(*) from sessions where id = ?1";
        db().query_row(ids, [&id], |row| row.get::<_, i64>(0))
            .unwrap()
            == 1
    };
    const HOUR: u64 = 3600;
    let first = finds(0);
    let resting = finds(1);
    row_missed.store(true, Ordering::Relaxed);
    let after_a_lost_row = finds(2);
    let resting_again = finds(3);
    let under_way = due.lock().unwrap();
    let beside_another = finds(HOUR);
    drop(under_way);
    let rested = finds(HOUR);
    assert_eq!(
        [
            first,
            resting,
            after_a_lost_row,
            resting_again,
            beside_another,
            rested
        ],
        [true, false, true, false, false, true]
    );

    index
        .lock()
        .unwrap()
        .execute_batch("drop table sessions")
        .unwrap();
    assert!(look(2 * HOUR).is_err());
    assert_eq!(*due.lock().unwrap(), Some(at(2 * HOUR + 60)));
}

// Covers: a cursor Rho did not issue must fail rather than restart the walk
// at the first page, which would loop a paging client.
// Owner: session catalog paging
#[test]
fn a_foreign_cursor_is_unknown() {
    for cursor in ["", "page-2", "later/0001", "[1, \"0001\"]"] {
        assert_eq!(Cursor::parse(cursor), None, "{cursor}");
    }
}

// Covers: the ids the catalog lists from a real store must be the ids that
// open, and a session with nothing saved stays hidden as in /resume.
// Owner: session catalog against the session store
#[test]
fn listed_store_sessions_open_by_their_listed_id() {
    let root = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    // As a session names its workspace, which is how the catalog looks it up.
    let cwd = rho_other_agents::paths::canonicalize(workspace.path()).unwrap();
    let saved_id = saved_session(root.path(), &cwd);
    drop(StoredSession::create_in_root(root.path(), &cwd).unwrap());

    let listed = list(root.path(), Some(&cwd)).unwrap().sessions;

    assert_eq!(
        listed
            .iter()
            .map(|summary| (summary.id.clone(), summary.cwd.clone()))
            .collect::<Vec<_>>(),
        vec![(saved_id.clone(), PathBuf::from(&cwd))]
    );
    let (opened, _) =
        StoredSession::open_by_id_in_root(root.path(), &listed[0].cwd, &listed[0].id).unwrap();
    let display: Vec<_> = opened
        .active_display_history()
        .unwrap()
        .into_iter()
        .map(|row| row.message)
        .collect();
    assert_eq!(
        (opened.id(), display),
        (saved_id.as_str(), vec![Message::user_text("list me")])
    );
}

// Covers: a workspace named through a symlink lists the sessions saved in
// the directory it resolves to, as `rho/session/new` canonicalizes the
// workspace it saves under; a path that resolves nowhere lists none and
// leaves no session directory behind.
// Owner: session catalog against the session store
#[cfg(unix)]
#[test]
fn a_workspace_lists_by_its_canonical_path() {
    let root = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let cwd = workspace.path().canonicalize().unwrap();
    let saved_id = saved_session(root.path(), &cwd);
    let links = tempfile::tempdir().unwrap();
    let link = links.path().join("workspace-link");
    std::os::unix::fs::symlink(&cwd, &link).unwrap();
    let missing = links.path().join("missing");

    let through_link = list(root.path(), Some(&link))
        .unwrap()
        .sessions
        .into_iter()
        .map(|summary| (summary.id, summary.cwd))
        .collect::<Vec<_>>();
    let nowhere = list(root.path(), Some(&missing)).unwrap();

    assert_eq!(
        (
            through_link,
            nowhere.sessions,
            nowhere.next_cursor,
            session_dir_in_root(root.path(), &missing).exists()
        ),
        (vec![(saved_id, cwd)], Vec::new(), None, false)
    );
}

// Covers: a session whose folder can't be looked at, as on a disk whose
// server is gone, is not known to be deleted, so it stays listed with its
// added directories, also in the list of that folder alone; a link to it,
// which can't be resolved to where they are saved, is an error rather than an
// empty list.
// Owner: session catalog against the session store
#[cfg(unix)]
#[test]
fn a_session_whose_folder_cannot_be_looked_at_stays_listed() {
    let root = tempfile::tempdir().unwrap();
    let disks = tempfile::tempdir().unwrap();
    // A link to itself fails every look, but not as something missing does.
    let failing = disks.path().join("failing");
    std::os::unix::fs::symlink(&failing, &failing).unwrap();
    let cwd = failing.join("project");
    let id = saved_session(root.path(), &cwd);
    let mut with_added = summary("added", &cwd, 1, 1);
    with_added.added_dirs = vec![failing.join("added"), disks.path().join("gone")];

    let ids = |cwd| {
        let listed = list(root.path(), cwd).unwrap();
        listed.sessions.into_iter().map(|row| row.id).collect()
    };
    let (all, alone): (Vec<_>, Vec<_>) = (ids(None), ids(Some(cwd.as_path())));
    let link = disks.path().join("link");
    std::os::unix::fs::symlink(&cwd, &link).unwrap();
    let through_link = list(root.path(), Some(&link));
    assert!(matches!(through_link, Err(CatalogError::Store(_))));
    let mut with_added = vec![with_added];
    retain_listable(&mut with_added, &HashMap::new());

    assert_eq!(
        (all, alone, &with_added[0].added_dirs),
        (vec![id.clone()], vec![id], &vec![failing.join("added")])
    );
}

/// A session saved as `id` in `cwd` under `root` with `provenance` and one
/// user message, so it is listed when its listing shows it.
fn saved(root: &Path, cwd: &Path, id: &str, provenance: SessionProvenance) {
    let saved = StoredSession::create_with_id_in_root(root, cwd, id, None, provenance).unwrap();
    saved
        .append_message(&Message::user_text("list me"))
        .unwrap();
}

// Covers: a session's owned sessions list as its subagents' and forks', in
// any workspace, even one since removed, and one with no message yet, as
// deleting the owner deletes them all; but not theirs, nor sessions it
// started, which person lists show; an owner nothing is saved under is
// none.
// Owner: session catalog (owned listing)
#[test]
fn an_owner_lists_the_sessions_it_owns_and_no_others() {
    let root = tempfile::tempdir().unwrap();
    let (here, there, gone) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let here = rho_other_agents::paths::canonicalize(here.path()).unwrap();
    let there = rho_other_agents::paths::canonicalize(there.path()).unwrap();
    let gone_dir = rho_other_agents::paths::canonicalize(gone.path()).unwrap();
    let owner = SessionTarget::new("owner", &here);
    let subagent = SessionTarget::new("subagent", &here);
    let owned_by = |origin, parent: &SessionTarget| SessionProvenance {
        origin,
        parent: Some(parent.clone()),
        started_by: None,
    };
    saved(root.path(), &here, "owner", SessionOrigin::Daemon.into());
    saved(
        root.path(),
        &here,
        "subagent",
        owned_by(SessionOrigin::Subagent, &owner),
    );
    saved(
        root.path(),
        &there,
        "fork",
        owned_by(SessionOrigin::Fork, &owner),
    );
    saved(
        root.path(),
        &gone_dir,
        "worktree",
        owned_by(SessionOrigin::Subagent, &owner),
    );
    saved(
        root.path(),
        &here,
        "nested",
        owned_by(SessionOrigin::Subagent, &subagent),
    );
    let started = SessionProvenance {
        origin: SessionOrigin::Daemon,
        parent: None,
        started_by: Some("owner".to_owned()),
    };
    saved(root.path(), &here, "started", started);
    saved(root.path(), &here, "other", SessionOrigin::Daemon.into());
    // A child saved before its first message.
    StoredSession::create_with_id_in_root(
        root.path(),
        &here,
        "empty",
        None,
        owned_by(SessionOrigin::Subagent, &owner),
    )
    .unwrap();
    drop(gone);

    let mut owned = owned_in_root(root.path(), "owner", None, DEFAULT_PAGE_SIZE)
        .unwrap()
        .expect("the owner is saved")
        .sessions
        .into_iter()
        .map(|summary| (summary.id, summary.cwd))
        .collect::<Vec<_>>();
    owned.sort();
    let unknown = owned_in_root(root.path(), "nobody", None, DEFAULT_PAGE_SIZE).unwrap();

    assert_eq!(
        (owned, unknown),
        (
            vec![
                ("empty".to_owned(), here.clone()),
                ("fork".to_owned(), there.clone()),
                ("subagent".to_owned(), here.clone()),
                ("worktree".to_owned(), gone_dir.clone()),
            ],
            None
        )
    );
}
