use std::{collections::BTreeSet, num::NonZeroUsize};

use pretty_assertions::assert_eq;
use rho_providers::model::Message;
use rho_sdk::CancellationToken;
use rusqlite::params;
use serde_json::{json, Value};
use tempfile::TempDir;

use super::*;
use crate::{
    app::row_locations,
    session::{
        index::RootSpelling,
        search::{execute, Caller},
        search_evidence, search_index, search_page,
        search_refresh::{turns_of, up_to_date},
        Session,
    },
};

/// The index of an older rho in session root `root`, of the sessions that the
/// new one holds.
pub(in crate::session) fn index_as_an_older_rho(root: &Path) {
    let older = Connection::open(path(root)).unwrap();
    older
        .execute_batch(
            "pragma journal_mode=wal; pragma user_version=10;
             create table files (
                 key text primary key, path text not null, id text not null,
                 cwd text not null, worktree text not null, repo text not null,
                 size integer not null, stamp text not null, omitted integer not null,
                 person_facing integer not null, bot text);
             create table pending (path text primary key, attempts integer not null);
             create table evidence (
                 rowid integer primary key,
                 session text not null references files(key) on delete cascade,
                 anchor text not null, role text not null, text text not null,
                 omitted integer not null, at_kind text, at_id text, saved_at integer,
                 unique(session, anchor));
             create virtual table evidence_fts using fts5(
                 text, content='evidence', content_rowid='rowid', tokenize='porter unicode61');
             create trigger evidence_insert after insert on evidence begin
                 insert into evidence_fts(rowid,text) values(new.rowid,new.text);
             end;
             create trigger evidence_delete after delete on evidence begin
                 insert into evidence_fts(evidence_fts,rowid,text) values('delete',old.rowid,old.text);
             end;",
        )
        .unwrap();
    let new = search_index::database_path(root);
    older
        .execute("attach ?1 as new", [new.to_string_lossy()])
        .unwrap();
    let columns = "key,path,id,cwd,worktree,repo,size,stamp,omitted,person_facing,bot";
    older
        .execute_batch(&format!(
            "insert into files select {columns} from new.files"
        ))
        .unwrap();
    let sessions: Vec<(String, String)> = older
        .prepare("select key,path from files")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    for (key, path) in sessions {
        for said in search_evidence::read(Path::new(&path)).unwrap() {
            older
                .execute(
                    "insert into evidence(session,anchor,role,text,omitted,saved_at)
                     values(?1,?2,?3,?4,0,?5)",
                    params![key, said.anchor, said.role, said.text, said.saved_at],
                )
                .unwrap();
        }
    }
}

// Covers: searches during the first build, hours on a large store, that miss
// what the older index holds, find a session twice or as it was, or show text
// that is no longer in its transcript; and an older index that stays after it.
// Owner: the index of an older rho.
#[test]
fn searches_find_what_the_older_index_holds_until_the_new_one_is_built() {
    let (home, project) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let root = home.path().join("sessions");
    let ask = |arguments: Value| -> Value {
        let answered = execute(
            &root,
            Caller {
                id: "current",
                cwd: project.path(),
                added_dirs: &[],
                bot_chat: None,
            },
            serde_json::from_value(arguments).unwrap(),
            rho_tools::DEFAULT_MAX_OUTPUT_BYTES,
            row_locations,
            &CancellationToken::new(),
        );
        serde_json::from_str(&answered.unwrap()).unwrap()
    };
    let search = json!({"action":"search","query":"needle","scope":"all"});
    let texts = |found: &Value| -> BTreeSet<(String, String)> {
        let sessions = found["sessions"].as_array().unwrap().iter();
        sessions
            .flat_map(|session| {
                let id = session["id"].as_str().unwrap().to_owned();
                let excerpts = session["excerpts"].as_array().unwrap().iter();
                excerpts.map(move |said| (id.clone(), said["text"].as_str().unwrap().to_owned()))
            })
            .collect()
    };
    let [unread, read, away] = ["unread", "read", "away"].map(|name| {
        let session = Session::create_in_root(&root, project.path()).unwrap();
        let said = Message::user_text(format!("needle {name}"));
        session.append_message(&said).unwrap();
        session
    });
    ask(search.clone());
    index_as_an_older_rho(&root);
    read.append_message(&Message::assistant_text("needle again"))
        .unwrap();
    ask(search.clone());
    std::fs::remove_file(away.path()).unwrap();
    let new = search_index::open(&root).unwrap();
    new.execute("delete from files where id<>?1", [read.id()])
        .unwrap();
    new.execute("delete from cursor", []).unwrap();
    let said = |session: &Session, text: &str| (session.id().to_owned(), text.to_owned());
    let all = BTreeSet::from([
        said(&unread, "needle unread"),
        said(&read, "needle read"),
        said(&read, "needle again"),
    ]);

    // The first build under way, for which no search waits.
    let turns = turns_of(RootSpelling::of(&root).stored_root());
    let building = turns.lock().unwrap();
    let found = ask(search.clone());
    assert_eq!(texts(&found), all);
    assert_eq!(found["total_sessions"], 3);
    let past_the_end = ask(json!({
        "action":"search","query":"needle","scope":"all","offset":5}));
    assert_eq!(past_the_end["total_sessions"], 3);
    let hit = found["sessions"].as_array().unwrap().iter();
    let hit = hit.clone().find(|hit| hit["id"] == unread.id()).unwrap();
    let anchor = &hit["excerpts"][0]["anchor"];
    let whole = ask(json!({"action":"read","session":hit["session"],"anchor":anchor}));
    assert_eq!(whole["text"], "needle unread");
    let listed = search_page::listed(&root, None, &Default::default()).unwrap();
    let (connection, _) = up_to_date(
        &root,
        /*reconcile*/ false,
        row_locations,
        &CancellationToken::new(),
    )
    .unwrap();
    let request = search_page::check(search_page::SearchRequest {
        query: "need",
        cwd: None,
        cursor: None,
        limit: NonZeroUsize::MIN.saturating_add(9),
    });
    let page = search_page::search(&connection, listed, request.unwrap()).unwrap();
    let hits = page.hits.iter().flat_map(|hit| {
        let id = &hit.summary.id;
        hit.excerpts
            .iter()
            .map(|said| (id.clone(), said.text.clone()))
    });
    assert_eq!(hits.collect::<BTreeSet<_>>(), all);
    drop((connection, building));

    assert_eq!(texts(&ask(search)), all);
    let left = ["search.sqlite3", "search.sqlite3-wal", "search.sqlite3-shm"];
    assert_eq!(left.map(|name| root.join(name).exists()), [false; 3]);
}
