use std::{path::Path, sync::Arc};

use pretty_assertions::assert_eq;
use rho_protocol::{ErrorCode, SessionEvidenceParams};
use rho_sdk::model::Message;
use serde_json::{json, Value};
use tempfile::TempDir;

use crate::{
    app::{
        daemon_host::{
            jobs::{JobRegistry, JobStore},
            sessions::Sessions,
        },
        pull_requests::ScriptedForge,
    },
    session::{search_index, session_root_in, Session, SessionOrigin},
};

async fn ask(sessions: &Sessions, arguments: Value) -> Result<Value, Option<ErrorCode>> {
    let Value::Object(arguments) = arguments else {
        panic!("arguments are an object")
    };
    let asked = sessions.evidence(SessionEvidenceParams::new(arguments));
    asked
        .await
        .map(|answered| answered.result)
        .map_err(|error| error.error_code())
}

// Covers: a linked machine gets, by search or by the anchor of a passage, a
// session the asked machine's bot, a channel or a subagent had, whatever
// scope it names and also while that bot is off, as here; a limit this rho doesn't know is dropped, or the call is
// passed on to a third machine; and a call given up while the index is first
// built leaves it unbuilt.
// Owner: daemon, what a linked machine reads of its history.
#[tokio::test]
async fn a_linked_machine_reads_only_a_persons_sessions() {
    let home = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    let root = session_root_in(home.path());
    let chat = home.path().join(crate::paths::BOT);
    let channel = chat.join("100");
    std::fs::create_dir_all(&channel).unwrap();
    let save = |cwd: &Path, origin| {
        let session = Session::create_in_root_from(&root, cwd, origin).unwrap();
        let message = Message::user_text("needle");
        session.append_message(&message).unwrap();
        session.id().to_owned()
    };
    let mine = save(project.path(), SessionOrigin::Interactive);
    save(project.path(), SessionOrigin::Subagent);
    save(&chat, SessionOrigin::Daemon);
    save(&channel, SessionOrigin::Daemon);
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let search = json!({"action": "search", "query": "needle"});

    let building = ask(&sessions, search.clone()).await.unwrap();
    assert_eq!(building["index"]["indexing"], json!(true));
    sessions.index_build.finish();

    for scope in ["repo", "current", "all"] {
        let mut search = search.clone();
        search["scope"] = json!(scope);
        let found = ask(&sessions, search).await.unwrap();
        let ids: Vec<_> = found["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|group| group["id"].clone())
            .collect();
        assert_eq!(
            (ids, &found["index"]["indexing"]),
            (vec![json!(mine)], &Value::Null),
            "{scope}"
        );
    }

    let passages: Vec<(String, String, String)> = search_index::open(&root)
        .unwrap()
        .prepare("select f.id, f.key, e.anchor from evidence e join files f on f.key=e.session")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(passages.len(), 4);
    for (id, session, anchor) in passages {
        for scope in ["current", "all"] {
            let read = json!({
                "action": "read", "session": session, "anchor": anchor, "scope": scope,
            });
            let read = ask(&sessions, read).await;
            assert_eq!(read.is_ok(), id == mine, "{id} in {scope}: {read:?}");
        }
    }

    for (key, value) in [("machine", json!("*")), ("written_by", json!("matt"))] {
        let mut search = search.clone();
        search["scope"] = json!("all");
        search[key] = value;
        let refused = ask(&sessions, search).await;
        assert_eq!(refused, Err(Some(ErrorCode::InvalidParams)), "{key}");
    }
}
