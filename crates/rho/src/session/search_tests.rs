use std::{fs, path::Path};

use pretty_assertions::assert_eq;
use rho_providers::model::{ContentBlock, Message};
use serde_json::{json, Value};
use tempfile::TempDir;

use super::*;
use crate::{
    app::row_locations,
    session::{search_evidence, tree, Session, SessionOrigin},
};

fn caller<'a>(cwd: &'a Path, id: &'a str) -> Caller<'a> {
    Caller {
        id,
        cwd,
        added_dirs: &[],
        bot_chat: None,
    }
}

fn run(root: &Path, cwd: &Path, current: &str, args: Value) -> Value {
    serde_json::from_str(
        &execute(
            root,
            caller(cwd, current),
            serde_json::from_value(args).unwrap(),
            rho_tools::DEFAULT_MAX_OUTPUT_BYTES,
            row_locations,
            &CancellationToken::new(),
        )
        .unwrap(),
    )
    .unwrap()
}

fn ids(value: &Value) -> Vec<&str> {
    value["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|session| session["id"].as_str().unwrap())
        .collect()
}

// Covers: grouping/pagination and byte-budget reduction must not hide omitted
// results or change ordering. Owner: session search response contract.
#[test]
fn paginated_groups_keep_total_and_budget_omissions_visible() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    for _ in 0..3 {
        let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
        session
            .append_message(&Message::user_text("pageword evidence"))
            .unwrap();
    }
    let all = run(
        root.path(),
        cwd.path(),
        "current",
        json!({"action":"search","query":"pageword"}),
    );
    let expected = ids(&all);
    for offset in 0..=expected.len() {
        let page = run(
            root.path(),
            cwd.path(),
            "current",
            json!({"action":"search","query":"pageword","limit":1,"offset":offset}),
        );
        assert_eq!(page["total_sessions"], expected.len());
        assert_eq!(
            ids(&page),
            expected
                .iter()
                .skip(offset)
                .take(1)
                .copied()
                .collect::<Vec<_>>()
        );
    }
    // Derive the test budget from the measured response, not a guessed cap.
    let budget = serde_json::to_string(&all).unwrap().len() * 3 / 4;
    let bounded = execute(
        root.path(),
        caller(cwd.path(), "current"),
        serde_json::from_value(json!({"action":"search","query":"pageword"})).unwrap(),
        budget,
        row_locations,
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(bounded.len() <= budget);
    let bounded: Value = serde_json::from_str(&bounded).unwrap();
    let returned = ids(&bounded).len();
    assert!(returned < expected.len());
    assert_eq!(
        (
            bounded["total_sessions"].clone(),
            bounded["next_offset"].clone()
        ),
        (json!(expected.len()), json!(returned))
    );
}

// Covers: a prior transcript must become searchable after append, replacement,
// partial-tail recovery and deletion without scanning unchanged content. Anchors
// survive appends but reject replacement evidence at the same position.
// Owner: session storage/search integration, not rendering.
#[test]
fn indexed_evidence_tracks_source_changes_without_mutating_transcripts() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    session
        .append_message_with_display(
            &Message::user_text("providersecret"),
            &Message::user_text("cancellation evidence"),
        )
        .unwrap();
    let original = fs::read(session.path()).unwrap();
    let first = run(
        root.path(),
        cwd.path(),
        "current",
        json!({"action":"search","query":"cancellation"}),
    );
    assert_eq!(ids(&first), vec![session.id()]);
    assert_eq!(first["index"]["files_updated"], 1);
    let original_read = json!({"action":"read","session":first["sessions"][0]["session"],
        "anchor":first["sessions"][0]["excerpts"][0]["anchor"]});
    let second = run(
        root.path(),
        cwd.path(),
        "current",
        json!({"action":"search","query":"cancellation"}),
    );
    assert_eq!(first["sessions"], second["sessions"]);
    assert_eq!(second["index"]["bytes_read"], 0);
    assert_eq!(second["index"]["files_checked"], 0);
    assert_eq!(fs::read(session.path()).unwrap(), original);
    assert_eq!(
        ids(&run(
            root.path(),
            cwd.path(),
            "current",
            json!({"action":"search","query":"providersecret"})
        )),
        Vec::<&str>::new()
    );

    session
        .append_message(&Message::assistant_text("E0308 repair"))
        .unwrap();
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(execute(
        root.path(),
        caller(cwd.path(), "current"),
        serde_json::from_value(json!({"action":"search","query":"E0308"})).unwrap(),
        rho_tools::DEFAULT_MAX_OUTPUT_BYTES,
        row_locations,
        &cancelled
    )
    .is_err());
    assert_eq!(
        ids(&run(
            root.path(),
            cwd.path(),
            "current",
            json!({"action":"search","query":"E0308"})
        )),
        vec![session.id()]
    );
    // Appending must keep existing anchors valid, but rewriting the message at
    // the same byte offset must not let an old anchor return different evidence.
    assert_eq!(
        run(root.path(), cwd.path(), "current", original_read.clone())["text"],
        "cancellation evidence"
    );
    let replacement = String::from_utf8(original.clone())
        .unwrap()
        .replace("cancellation evidence", "replacement evidence");
    fs::write(session.path(), replacement).unwrap();
    assert_eq!(
        ids(&run(
            root.path(),
            cwd.path(),
            "current",
            json!({"action":"search","query":"E0308","refresh":true})
        )),
        Vec::<&str>::new()
    );
    assert!(execute(
        root.path(),
        caller(cwd.path(), "current"),
        serde_json::from_value(original_read).unwrap(),
        rho_tools::DEFAULT_MAX_OUTPUT_BYTES,
        row_locations,
        &CancellationToken::new(),
    )
    .is_err());
    let replaced = run(
        root.path(),
        cwd.path(),
        "current",
        json!({"action":"search","query":"replacement"}),
    );
    assert_eq!(ids(&replaced), vec![session.id()]);
    let replacement_read = json!({"action":"read","session":replaced["sessions"][0]["session"],
        "anchor":replaced["sessions"][0]["excerpts"][0]["anchor"]});
    assert_eq!(
        run(root.path(), cwd.path(), "current", replacement_read)["text"],
        "replacement evidence"
    );

    // A record still being written: cut short, without its newline.
    let before = fs::read(session.path()).unwrap();
    session
        .append_message(&Message::user_text("tailneedle"))
        .unwrap();
    let whole = fs::read(session.path()).unwrap();
    fs::write(session.path(), &whole[..before.len() + 40]).unwrap();
    let partial = run(
        root.path(),
        cwd.path(),
        "current",
        json!({"action":"search","query":"tailneedle","refresh":true}),
    );
    assert_eq!(
        (ids(&partial), partial["index"]["omitted_records"].clone()),
        (vec![], json!(1))
    );
    fs::write(session.path(), &whole).unwrap();
    assert_eq!(
        ids(&run(
            root.path(),
            cwd.path(),
            "current",
            json!({"action":"search","query":"tailneedle","refresh":true})
        )),
        vec![session.id()]
    );
    fs::remove_file(session.path()).unwrap();
    assert_eq!(
        ids(&run(
            root.path(),
            cwd.path(),
            "current",
            json!({"action":"search","query":"tailneedle","refresh":true})
        )),
        Vec::<&str>::new()
    );
}

// Covers: an existing derived cache must rebuild positional anchors once rather
// than preserve unsafe handles through the unchanged-file shortcut.
// Owner: session search cache migration.
#[test]
fn positional_anchor_cache_rebuilds_once() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    session
        .append_message(&Message::user_text("migrationneedle"))
        .unwrap();
    let args = json!({"action":"search","query":"migrationneedle"});
    let original = run(root.path(), cwd.path(), "current", args.clone());
    {
        let connection = Connection::open(root.path().join("search.sqlite3")).unwrap();
        // The table layout is unchanged; v1 differs in its cached anchor format.
        connection
            .execute_batch("update evidence set anchor='10:0'; pragma user_version=1;")
            .unwrap();
    }
    let migrated = run(root.path(), cwd.path(), "current", args.clone());
    assert_eq!(migrated["sessions"], original["sessions"]);
    assert_eq!(migrated["index"]["files_updated"], 1);
    assert_eq!(migrated["index"]["reconciled"], true);
    let warm = run(root.path(), cwd.path(), "current", args);
    assert_eq!(warm["index"]["files_checked"], 0);
    assert_eq!(warm["index"]["bytes_read"], 0);
}

// Covers: explicit refresh must repair scope after Git metadata changes without
// rereading unchanged transcripts. Owner: session search integration.
#[test]
fn refresh_resolves_scope_again_for_unchanged_transcripts() {
    let root = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    let cwd = project.path().join("nested");
    fs::create_dir(&cwd).unwrap();
    let session = Session::create_in_root(root.path(), &cwd).unwrap();
    session
        .append_message(&Message::user_text("scopechange"))
        .unwrap();
    let original = run(
        root.path(),
        &cwd,
        "current",
        json!({"action":"search","query":"scopechange"}),
    );
    assert_eq!(ids(&original), vec![session.id()]);
    let git = project.path().join(".git");
    let admin = TempDir::new().unwrap();
    let metadata = admin.path().join("metadata");
    let moved_metadata = admin.path().join("moved");
    for change in ["init", "remove", "link", "move"] {
        match change {
            "init" => fs::create_dir(&git).unwrap(),
            "remove" => fs::remove_dir(&git).unwrap(),
            "link" => {
                fs::create_dir(&metadata).unwrap();
                fs::write(&git, format!("gitdir: {}", metadata.display())).unwrap();
            }
            "move" => {
                fs::rename(&metadata, &moved_metadata).unwrap();
                fs::write(&git, format!("gitdir: {}", moved_metadata.display())).unwrap();
            }
            _ => unreachable!(),
        }
        for scope in ["repo", "worktree"] {
            let result = run(
                root.path(),
                &cwd,
                "current",
                json!({"action":"search","query":"scopechange","scope":scope,"refresh":true}),
            );
            assert_eq!(ids(&result), vec![session.id()]);
            assert_eq!(result["index"]["bytes_read"], 0);
            let read = run(
                root.path(),
                &cwd,
                "current",
                json!({"action":"read","session":original["sessions"][0]["session"],"anchor":original["sessions"][0]["excerpts"][0]["anchor"],"scope":scope}),
            );
            assert_eq!(read["text"], "scopechange");
        }
    }
}

// Covers: a session first indexed while its folder's disk doesn't answer is
// found from its repository once the disk does, though its transcript never
// changes again; until then its scope is only a guess.
// Owner: session storage/search integration.
#[cfg(unix)]
#[test]
fn a_scope_guessed_while_a_disk_is_away_is_resolved_once_it_answers() {
    let root = TempDir::new().unwrap();
    let disks = TempDir::new().unwrap();
    let project = disks.path().canonicalize().unwrap().join("project");
    // A link to itself fails every look, but not as something missing does.
    std::os::unix::fs::symlink(&project, &project).unwrap();
    let session = Session::create_in_root(root.path(), &project.join("nested")).unwrap();
    session
        .append_message(&Message::user_text("awayscope"))
        .unwrap();
    let search = |scope: &str| {
        let args = json!({"action":"search","query":"awayscope","scope":scope});
        let found = run(root.path(), &project, "current", args);
        ids(&found).len()
    };

    let away = (search("all"), search("repo"));
    fs::remove_file(&project).unwrap();
    fs::create_dir_all(project.join(".git")).unwrap();
    fs::create_dir(project.join("nested")).unwrap();

    assert_eq!((away, search("repo")), ((1, 0), 1));
}

// Covers: refresh and transcript reindexing must retain known scope after a
// worktree disappears, including when an unrelated parent repo survives.
// Owner: session storage/search integration.
#[test]
fn refresh_preserves_scope_for_deleted_workspaces() {
    for nested in [false, true] {
        let root = TempDir::new().unwrap();
        let project = TempDir::new().unwrap();
        let parent = TempDir::new().unwrap();
        fs::create_dir(project.path().join(".git")).unwrap();
        if nested {
            fs::create_dir(parent.path().join(".git")).unwrap();
        }
        let linked = parent.path().join("linked");
        let cwd = linked.join("nested");
        fs::create_dir_all(&cwd).unwrap();
        let admin = project.path().join(".git/worktrees/linked");
        fs::create_dir_all(&admin).unwrap();
        fs::write(admin.join("commondir"), "../..").unwrap();
        fs::write(linked.join(".git"), format!("gitdir: {}", admin.display())).unwrap();
        let session = Session::create_in_root(root.path(), &cwd).unwrap();
        session
            .append_message(&Message::user_text("deletedscope"))
            .unwrap();
        let args = json!({"action":"search","query":"deletedscope","refresh":true});
        let original = run(root.path(), project.path(), "current", args.clone());
        assert_eq!(ids(&original), vec![session.id()]);
        let expected_scope = (
            linked.canonicalize().unwrap(),
            project.path().join(".git").canonicalize().unwrap(),
        );
        fs::remove_dir_all(&linked).unwrap();
        for changed in [false, true] {
            if changed {
                session
                    .append_message(&Message::assistant_text("appended evidence"))
                    .unwrap();
            }
            let result = run(root.path(), project.path(), "current", args.clone());
            assert_eq!(result["sessions"], original["sessions"]);
            assert_eq!(result["index"]["files_updated"], usize::from(changed));
            if !changed {
                assert_eq!(result["index"]["bytes_read"], 0);
            }
            let connection = Connection::open(root.path().join("search.sqlite3")).unwrap();
            let stored = connection
                .query_row("select worktree,repo from files", [], |row| {
                    Ok((
                        std::path::PathBuf::from(row.get::<_, String>(0)?),
                        std::path::PathBuf::from(row.get::<_, String>(1)?),
                    ))
                })
                .unwrap();
            assert_eq!(stored, expected_scope);
            assert!(ids(&run(root.path(), parent.path(), "current", args.clone())).is_empty());
        }
    }
}

// Covers: default repo isolation, explicit expansion, same-worktree ordering and
// current-session exclusion must also apply to focused reads; a session that
// is not person-facing, such as a `rho run`'s, stays out of every scope but
// its own current one.
#[test]
fn scope_and_current_exclusion_apply_to_search_and_read() {
    let root = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    let other = TempDir::new().unwrap();
    fs::create_dir(project.path().join(".git")).unwrap();
    let linked = TempDir::new().unwrap();
    let admin = project.path().join(".git/worktrees/linked");
    fs::create_dir_all(&admin).unwrap();
    fs::write(admin.join("commondir"), "../..").unwrap();
    fs::write(
        linked.path().join(".git"),
        format!("gitdir: {}", admin.display()),
    )
    .unwrap();
    let sessions = [project.path(), linked.path(), other.path()].map(|cwd| {
        let session = Session::create_in_root(root.path(), cwd).unwrap();
        session
            .append_message(&Message::user_text("scopeword"))
            .unwrap();
        session
    });
    let current = Session::create_in_root(root.path(), project.path()).unwrap();
    current
        .append_message(&Message::user_text("scopeword"))
        .unwrap();
    let hidden = Session::create_with_id_in_root(
        root.path(),
        project.path(),
        "scripted-run",
        None,
        SessionOrigin::Run.into(),
    )
    .unwrap();
    hidden
        .append_message(&Message::user_text("scopeword"))
        .unwrap();
    let own = run(
        root.path(),
        project.path(),
        hidden.id(),
        json!({"action":"search","query":"scopeword","scope":"current"}),
    );
    assert_eq!(own["total_matches"], json!(1));
    for (scope, expected) in [
        ("repo", vec![sessions[0].id(), sessions[1].id()]),
        ("worktree", vec![sessions[0].id()]),
    ] {
        let result = run(
            root.path(),
            project.path(),
            current.id(),
            json!({"action":"search","query":"scopeword","scope":scope}),
        );
        assert_eq!(ids(&result), expected);
    }
    let all = run(
        root.path(),
        project.path(),
        current.id(),
        json!({"action":"search","query":"scopeword","scope":"all"}),
    );
    assert_eq!(all["sessions"].as_array().unwrap().len(), 3);
    let foreign = all["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == sessions[2].id())
        .unwrap();
    let args = json!({"action":"read","session":foreign["session"],"anchor":foreign["excerpts"][0]["anchor"]});
    let mut narrow = args.clone();
    narrow["scope"] = json!("repo");
    assert!(execute(
        root.path(),
        caller(project.path(), current.id()),
        serde_json::from_value(narrow).unwrap(),
        rho_tools::DEFAULT_MAX_OUTPUT_BYTES,
        row_locations,
        &CancellationToken::new()
    )
    .is_err());
    // A hit reads as it is, whichever repository it is from.
    assert_eq!(
        run(root.path(), project.path(), current.id(), args)["text"],
        "scopeword"
    );
    let local = &all["sessions"][0];
    let args = json!({"action":"read","session":local["session"],"anchor":local["excerpts"][0]["anchor"],"scope":"all"});
    assert!(execute(
        root.path(),
        caller(project.path(), sessions[0].id()),
        serde_json::from_value(args).unwrap(),
        rho_tools::DEFAULT_MAX_OUTPUT_BYTES,
        row_locations,
        &CancellationToken::new()
    )
    .is_err());
}

// Covers: scope current must reach only this session's saved turns (e.g. ones
// compaction summarized away), page its matching messages rather than one
// two-excerpt group, keep a repeated turn as its own hit, and allow reads.
// Owner: session search contract.
#[test]
fn current_scope_pages_only_this_sessions_messages() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let prior = Session::create_in_root(root.path(), cwd.path()).unwrap();
    prior
        .append_message(&Message::user_text("noteword prior"))
        .unwrap();
    let current = Session::create_in_root(root.path(), cwd.path()).unwrap();
    // The last note repeats the first in a later turn.
    let notes = ["noteword one", "noteword two", "noteword one"];
    for note in notes {
        current.append_message(&Message::user_text(note)).unwrap();
    }
    let search = |offset: usize| {
        run(
            root.path(),
            cwd.path(),
            current.id(),
            json!({"action":"search","query":"noteword","scope":"current","limit":2,"offset":offset}),
        )
    };
    let texts = |page: &Value| {
        page["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|excerpt| excerpt["text"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let (first, second) = (search(0), search(2));
    assert_eq!(
        (
            first["total_matches"].clone(),
            first["next_offset"].clone(),
            second["next_offset"].clone()
        ),
        (json!(3), json!(2), Value::Null)
    );
    let mut found = [texts(&first), texts(&second)].concat();
    found.sort();
    let mut expected = notes.map(str::to_owned).to_vec();
    expected.sort();
    assert_eq!(found, expected);
    let read = json!({"action":"read","session":first["session"],
        "anchor":first["matches"][0]["anchor"],"scope":"current"});
    assert_eq!(
        run(root.path(), cwd.path(), current.id(), read.clone())["text"],
        first["matches"][0]["text"]
    );
    // The same handle stays invisible to every other scope.
    for scope in ["repo", "all"] {
        let mut read = read.clone();
        read["scope"] = json!(scope);
        assert!(execute(
            root.path(),
            caller(cwd.path(), current.id()),
            serde_json::from_value(read).unwrap(),
            rho_tools::DEFAULT_MAX_OUTPUT_BYTES,
            row_locations,
            &CancellationToken::new()
        )
        .is_err());
    }
}

// Covers: a date limit must go by each message's own time in every scope, with
// counts and paging that match; a message without a time must not vanish, a
// text said again shows its later time, and an empty result says that the
// dates narrowed it.
// Owner: session search contract.
#[test]
fn dates_limit_a_search_by_each_messages_own_time() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    for text in [
        "dateword first",
        "dateword second",
        "dateword third",
        "dateword undated",
        "echoword",
        "echoword",
    ] {
        session.append_message(&Message::user_text(text)).unwrap();
    }
    let search = |current: &str, args: Value| {
        let mut all = json!({"action":"search","query":"dateword"});
        all.as_object_mut()
            .unwrap()
            .extend(args.as_object().unwrap().clone());
        run(root.path(), cwd.path(), current, all)
    };
    search("other", json!({}));
    let index = search_index::open(root.path()).unwrap();
    for (which, text, day) in [
        ("min", "dateword first", Some(18)),
        ("min", "dateword second", Some(19)),
        ("min", "dateword third", Some(20)),
        ("min", "dateword undated", None),
        ("min", "echoword", Some(18)),
        ("max", "echoword", Some(20)),
    ] {
        let noon = day.map(|day| {
            let date = chrono::NaiveDate::from_ymd_opt(2026, 12, day).unwrap();
            let noon = date.and_hms_opt(12, 0, 0).unwrap();
            noon.and_local_timezone(Local).unwrap().timestamp()
        });
        let update = format!(
            "update evidence set saved_at=?1
             where rowid=(select {which}(rowid) from evidence where text=?2)"
        );
        index.execute(&update, params![noon, text]).unwrap();
    }
    let saved = |excerpts: &Value| {
        let mut saved = excerpts
            .as_array()
            .unwrap()
            .iter()
            .map(|excerpt| excerpt["saved"].as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        saved.sort();
        saved
    };
    let noon = |day: u32| Some(format!("2026-12-{day} 12:00"));
    for (dates, expected) in [
        (json!({}), vec![None, noon(18), noon(19), noon(20)]),
        (
            json!({"since":"2026-12-19"}),
            vec![None, noon(19), noon(20)],
        ),
        (
            json!({"until":"2026-12-19"}),
            vec![None, noon(18), noon(19)],
        ),
        (
            json!({"since":"2026-12-19","until":"2026-12-19"}),
            vec![None, noon(19)],
        ),
    ] {
        let mut own = dates.clone();
        own["scope"] = json!("current");
        let own = search(session.id(), own);
        assert_eq!(own["total_matches"], expected.len(), "{dates}");
        assert_eq!(saved(&own["matches"]), expected, "{dates}");
        let prior = search("other", dates.clone());
        assert_eq!(
            prior["sessions"][0]["matching_messages"],
            expected.len(),
            "{dates}"
        );
    }
    index
        .execute("delete from evidence where saved_at is null", [])
        .unwrap();
    // Said on the 18th and again on the 20th: it shows the later time.
    let again = search("other", json!({"query":"echoword"}));
    assert_eq!(saved(&again["sessions"][0]["excerpts"]), vec![noon(20)]);
    let past_the_end = search("other", json!({"since":"2026-12-19","offset":5}));
    assert_eq!(past_the_end["total_sessions"], 1);
    let late = search("other", json!({"since":"2026-12-21","scope":"all"}));
    assert_eq!(late["total_sessions"], 0);
    assert!(late["hint"].is_string());
}

// Covers: Unicode paging and error evidence must survive compaction envelopes;
// offsets need to expand the actual match rather than the start of a huge log.
#[test]
fn focused_read_preserves_errors_and_expands_unicode_match_windows() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    let text = format!("{} E0308 {}\0tail", "é🚀 ".repeat(200), "尾".repeat(800));
    // The model's copy is not what the transcript shows.
    let shown = serde_json::from_value::<Message>(
        json!({"ToolResult":{"id":"call","ok":false,"content":text}}),
    )
    .unwrap();
    session
        .append_message_with_display(&Message::user_text("envelopesecret"), &shown)
        .unwrap();
    let found = run(
        root.path(),
        cwd.path(),
        "current",
        json!({"action":"search","query":"E0308"}),
    );
    let group = &found["sessions"][0];
    let excerpt = &group["excerpts"][0];
    let mut args =
        json!({"action":"read","session":group["session"],"anchor":excerpt["anchor"],"chars":317});
    let mut reconstructed = String::new();
    loop {
        let page = run(root.path(), cwd.path(), "current", args.clone());
        assert_eq!(page["role"], "tool_error");
        reconstructed.push_str(page["text"].as_str().unwrap());
        if page["next_start"].is_null() {
            break;
        }
        args["start"] = page["next_start"].clone();
    }
    assert_eq!(reconstructed, text);
    assert_eq!(
        excerpt["text"],
        text.chars()
            .skip(excerpt["start"].as_u64().unwrap() as usize)
            .take(320)
            .collect::<String>()
    );
    assert_eq!(
        ids(&run(
            root.path(),
            cwd.path(),
            "current",
            json!({"action":"search","query":"envelopesecret"})
        )),
        Vec::<&str>::new()
    );
}

// Covers: display evidence must keep roles and visible omissions, and must
// not index the sessions tool's own calls and results (which would make every
// later search find its predecessors) or rows a load adds, which no saved row
// holds, nor partial calls replay does not show. A reused call id belongs to
// its latest call, and text holds no highlight markers. One table owns
// extraction.
#[test]
fn display_rows_preserve_roles_and_visible_omissions() {
    let message = |value: Value| serde_json::from_value::<Message>(value).unwrap();
    let call = |id: &str, name: &str| json!({"ToolCall":{"id":id,"name":name,"arguments":{}}});
    let result = |id: &str, content: &str| {
        message(json!({"ToolResult":{"id":id,"ok":true,"content":content}}))
    };
    let image = json!({"Image":{"data":"","mime_type":"image/png"}});
    let saved = [
        message(json!({"EnrichedAssistant":{"content":[{"Text":"answer"}, image]}})),
        message(json!({"Assistant":[call("s1", "sessions")]})),
        message(json!({"Assistant":[{"Text":"note"}, call("s2", "sessions"), call("b1", "bash")]})),
        result("s1", "out"),
        result("s2", "out"),
        result("b1", "out"),
        // A later call that reuses a sessions call's id has its own results.
        message(json!({"Assistant":[call("s1", "bash")]})),
        result("s1", "reused"),
        // Highlight markers in text would hide a match's highlight.
        Message::user_text("foo\u{1f}bar\u{1e}"),
        // Replay shows an aborted reply's content, not its partial calls.
        Message::AbortedAssistant(std::sync::Arc::new(rho_sdk::model::AbortedAssistant {
            content: vec![ContentBlock::Text("partial".into())],
            tool_calls: vec![rho_sdk::model::PartialToolCall {
                id: Some("p1".into()),
                name: Some("bash".into()),
                arguments: "{\"command\":\"partialneedle\"}".into(),
            }],
            ..Default::default()
        })),
    ];
    let node = tree::NodeId::from_string("node").unwrap();
    let mut rows = saved
        .into_iter()
        .enumerate()
        .map(|(row, message)| tree::ProjectedMessage {
            in_turn: true,
            message_origin: None,
            output: None,
            origin: Some(tree::DisplayRowOrigin {
                node: node.clone(),
                row,
            }),
            message,
            saved_at: Some(7_000),
            key: None,
            turn_end: None,
            settled: None,
            subagent: None,
        })
        .collect::<Vec<_>>();
    rows.push(tree::ProjectedMessage {
        in_turn: true,
        message_origin: None,
        output: None,
        origin: None,
        message: Message::user_text("added by the load"),
        saved_at: None,
        key: None,
        turn_end: None,
        settled: None,
        subagent: None,
    });
    let locations = vec![None; rows.len()];

    assert_eq!(
        search_evidence::extract(&rows, locations)
            .into_iter()
            .map(|evidence| (
                evidence.role,
                evidence.text,
                evidence.omitted_blocks,
                evidence.saved_at
            ))
            .collect::<Vec<_>>(),
        vec![
            ("assistant", "answer".into(), 1, Some(7)),
            ("assistant", "note\ntool_call bash {}".into(), 0, Some(7)),
            ("tool_result", "out".into(), 0, Some(7)),
            ("assistant", "tool_call bash {}".into(), 0, Some(7)),
            ("tool_result", "reused".into(), 0, Some(7)),
            ("user", "foo bar ".into(), 0, Some(7)),
            ("assistant_aborted", "partial".into(), 0, Some(7)),
        ]
    );
}

#[cfg(unix)]
#[test]
fn symlinked_transcripts_cannot_disclose_files_outside_session_storage() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    session
        .append_message(&Message::user_text("outsideneedle"))
        .unwrap();
    let outside = cwd.path().join("private.jsonl");
    fs::rename(session.path(), &outside).unwrap();
    std::os::unix::fs::symlink(&outside, session.path()).unwrap();
    let result = run(
        root.path(),
        cwd.path(),
        "current",
        json!({"action":"search","query":"outsideneedle","scope":"all"}),
    );
    assert_eq!(
        (ids(&result), result["index"]["skipped_files"].clone()),
        (vec![], json!(1))
    );
}

// Covers: searches through two names of one home must find a session once,
// with what was saved through the other name, also when an older Rho indexed
// it under the name it was given (#2660).
// Owner: session search index.
#[cfg(unix)]
#[test]
fn a_session_is_found_once_through_either_name_of_the_home() {
    use crate::session::{search_page, session_root_in};

    let base = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let home = base.path().canonicalize().unwrap().join("home");
    fs::create_dir(&home).unwrap();
    let link = home.with_file_name("link");
    std::os::unix::fs::symlink(&home, &link).unwrap();
    let roots = [&home, &link].map(|home| session_root_in(home));
    let session = Session::create_in_root(&roots[1], cwd.path()).unwrap();
    // The agent's tool, which does not list first, then the daemon's search.
    let found = |word: &str| {
        let tool = roots.each_ref().map(|root| {
            let found = run(
                root,
                cwd.path(),
                "current",
                json!({"action":"search","query":word,"scope":"all"}),
            );
            ids(&found).len()
        });
        let daemon = roots.each_ref().map(|root| {
            let request = search_page::SearchRequest {
                query: word,
                cwd: None,
                cursor: None,
                limit: std::num::NonZeroUsize::MIN,
            };
            let listed = search_page::listed(root, None, &Default::default()).unwrap();
            let index = search_index::open(root).unwrap();
            search_page::search(&index, listed, search_page::check(request).unwrap())
                .unwrap()
                .total
        });
        (tool, daemon)
    };

    for word in ["firstneedle", "secondneedle"] {
        session.append_message(&Message::user_text(word)).unwrap();
        crate::session::index::sync_session_file(&roots[1], cwd.path(), session.path()).unwrap();
        assert_eq!(found(word), ([1, 1], [1, 1]), "{word}");
    }

    let [stored, linked] = roots
        .each_ref()
        .map(|root| root.join(session.path().strip_prefix(&roots[1]).unwrap()));
    let [stored, linked] = [&stored, &linked].map(|path| path.to_str().unwrap());
    let search = search_index::open(&roots[0]).unwrap();
    // An older Rho's search left the session under the link, alone or beside
    // the stored name, and no journal entry names it any more.
    for alone in [false, true] {
        for copy in [
            "insert into files select 'older', ?1, id, cwd, worktree, repo, size, stamp,
                 omitted, person_facing, bot from files where path=?2",
            "insert into evidence(session,anchor,role,text,omitted,at_kind,at_id,saved_at)
                 select 'older', e.anchor, e.role, e.text, e.omitted, e.at_kind, e.at_id,
                 e.saved_at from evidence e join files f on f.key=e.session
                 where f.path=?2 and ?1<>?2",
        ] {
            assert!(search.execute(copy, [linked, stored]).unwrap() > 0);
        }
        if alone {
            search
                .execute("delete from files where path=?1", [stored])
                .unwrap();
        }
        assert_eq!(
            found("secondneedle"),
            ([1, 1], [1, 1]),
            "left by an older rho, alone: {alone}"
        );
    }

    // An older Rho saved it under the link, which the check behind a list
    // sets right.
    let index = crate::session::index::open_index(&roots[0]).unwrap();
    for change in [
        "update sessions set path=?1 where path=?2",
        "delete from search_changes where path=?2 and ?1<>?2",
    ] {
        let changed = index.lock().unwrap().execute(change, [linked, stored]);
        assert_eq!(changed.unwrap(), 1, "{change}");
    }
    search
        .execute("delete from files where path=?1", [stored])
        .unwrap();
    crate::session::index::reconcile_all_workspaces(&roots[0]).unwrap();
    assert_eq!(
        found("secondneedle"),
        ([1, 1], [1, 1]),
        "saved by an older rho"
    );
}

// Covers: agents searching at once must get an answer that says it may be
// behind, not an error, while another search refreshes the index. Owner:
// sessions tool lookup.
#[test]
fn a_busy_index_answers_and_says_it_may_be_behind() {
    let busy =
        rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY), None);

    let answered = or_behind(Err(busy.into())).unwrap();

    assert_eq!(
        serde_json::to_value(answered).unwrap()["may_miss_recent"],
        true
    );
    assert!(or_behind(Err(anyhow::anyhow!("sessions indexing cancelled"))).is_err());
}

// Covers: bots sharing a Discord channel finding or reading each other's
// histories, including by replaying a valid local anchor over a link.
// Owner: session storage/search integration.
#[test]
fn private_chat_only_reads_its_own_copy_of_a_shared_channel() {
    use crate::paths::BotRoot;

    let home = TempDir::new().unwrap();
    let root = home.path().join("sessions");
    fs::create_dir_all(&root).unwrap();
    let bots = [
        BotRoot::Legacy,
        BotRoot::Named(uuid::Uuid::new_v4()),
        BotRoot::Named(uuid::Uuid::new_v4()),
    ]
    .map(|bot| {
        let chat = bot.folder(home.path());
        let channel = chat.join("100");
        fs::create_dir_all(&channel).unwrap();
        let [current, history] = [&chat, &channel].map(|cwd| {
            let session = Session::create_in_root(&root, cwd).unwrap();
            session
                .append_message(&Message::user_text("sharedneedle"))
                .unwrap();
            session.id().to_owned()
        });
        (chat, current, history)
    });
    let search = json!({"action":"search", "query":"sharedneedle", "scope":"all"});
    let linked = |args: &Value| {
        for_linked(
            &mut search_index::open(&root).unwrap(),
            &root,
            serde_json::from_value(args.clone()).unwrap(),
            Refresh::default(),
            &CancellationToken::new(),
        )
    };
    for (chat, current, history) in &bots {
        let found = run(&root, chat, current, search.clone());
        assert_eq!(ids(&found), [history.as_str()]);
        let group = &found["sessions"][0];
        let read = json!({
            "action":"read", "scope":"all", "session":group["session"],
            "anchor":group["excerpts"][0]["anchor"],
        });
        assert!(run(&root, chat, current, read.clone())["note"].is_string());
        for (other, id, _) in &bots {
            if id != current {
                let result = execute(
                    &root,
                    caller(other, id),
                    serde_json::from_value(read.clone()).unwrap(),
                    rho_tools::DEFAULT_MAX_OUTPUT_BYTES,
                    row_locations,
                    &CancellationToken::new(),
                );
                assert!(result.is_err());
            }
        }
        assert!(linked(&read).is_err());
    }
    assert!(ids(&linked(&search).unwrap()).is_empty());

    // A v8 cache would classify named workspaces as ordinary sessions. Even
    // a linked request before the first local refresh must not see them.
    let (chat, current, history) = &bots[1];
    {
        let connection = search_index::open(&root).unwrap();
        connection
            .execute("update files set bot=null where id=?1", [history])
            .unwrap();
        connection.pragma_update(None, "user_version", 8).unwrap();
    }
    assert!(ids(&linked(&search).unwrap()).is_empty());
    assert_eq!(ids(&run(&root, chat, current, search)), [history.as_str()]);
}

// Covers: the bot's chat that can't find what was said in its channels, or
// takes it for its person's words; the chat or a channel found by any other
// session's search
// Owner: session storage/search integration.
#[test]
fn only_the_bots_chat_finds_its_channels() {
    let home = TempDir::new().unwrap();
    let root = home.path().join("sessions");
    let chat = home.path().join(crate::paths::BOT);
    let channel = chat.join("100");
    let project = TempDir::new().unwrap();
    fs::create_dir_all(&channel).unwrap();
    fs::create_dir_all(&root).unwrap();
    let [in_chat, in_channel, in_project] = [&chat, &channel, project.path()].map(|cwd| {
        let session = Session::create_in_root(&root, cwd).unwrap();
        session
            .append_message(&Message::user_text("botneedle"))
            .unwrap();
        session.id().to_owned()
    });
    let search = |cwd: &Path, current: &str, scope: Value| {
        let mut args = json!({"action": "search", "query": "botneedle"});
        args["scope"] = scope;
        run(&root, cwd, current, args)
    };

    // It searches everything though its request names a narrower scope.
    let found = search(&chat, &in_chat, json!("repo"));
    let mut expected = [in_channel.as_str(), in_project.as_str()];
    expected.sort_unstable();
    let mut ids = ids(&found);
    ids.sort_unstable();
    assert_eq!(ids, expected);
    for group in found["sessions"].as_array().unwrap() {
        let read = json!({
            "action": "read", "session": group["session"],
            "anchor": group["excerpts"][0]["anchor"],
        });
        let read = run(&root, &chat, &in_chat, read);
        let of_others = group["id"] == in_channel.as_str();
        assert_eq!(group["note"].is_string(), of_others);
        assert_eq!(read["note"], group["note"]);
    }

    for scope in ["repo", "worktree", "all"] {
        let found = search(&channel, &in_channel, json!(scope));
        assert!(
            !super::tests::ids(&found).contains(&in_chat.as_str()),
            "{scope}"
        );
        let found = search(project.path(), &in_project, json!(scope));
        assert_eq!(super::tests::ids(&found), [""; 0], "{scope}");
    }
}
