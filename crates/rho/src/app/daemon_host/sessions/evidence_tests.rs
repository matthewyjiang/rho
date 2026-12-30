use std::{path::Path, sync::Arc};

use pretty_assertions::assert_eq;
use rho_protocol::{ErrorCode, SessionEvidenceParams};
use rho_sdk::{model::Message, CancellationToken};
use serde_json::{json, Value};
use tempfile::TempDir;

use crate::app::daemon_host::{
    jobs::{JobRegistry, JobStore},
    sessions::Sessions,
};
use rho_pull_requests::ScriptedForge;
use rho_sessions::{
    app::row_locations,
    session::{search, session_root_in, Session, SessionOrigin},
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
// scope it names; or a limit this rho doesn't know is dropped, or the call is
// passed on to a third machine.
// Owner: daemon, what a linked machine reads of its history.
#[tokio::test]
async fn a_linked_machine_reads_only_a_persons_sessions() {
    let home = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    let root = session_root_in(home.path());
    let chat = home.path().join(rho_bot::paths::BOT);
    let channel = chat.join("100");
    std::fs::create_dir_all(&channel).unwrap();
    let save = |cwd: &Path, origin| {
        let session = Session::create_in_root_from(&root, cwd, origin).unwrap();
        let message = Message::user_text("needle");
        session.append_message(&message).unwrap();
        (session.id().to_owned(), cwd.to_owned())
    };
    let saved = [
        save(project.path(), SessionOrigin::Interactive),
        save(project.path(), SessionOrigin::Subagent),
        save(&chat, SessionOrigin::Daemon),
        save(&channel, SessionOrigin::Daemon),
    ];
    let mine = saved[0].0.clone();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let search = json!({"action": "search", "query": "needle"});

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

    let passages = saved.map(|(id, cwd)| {
        let found = search::execute(
            &root,
            search::Caller {
                id: &id,
                cwd: &cwd,
                added_dirs: &[],
                bot_chat: None,
            },
            serde_json::from_value(
                json!({"action": "search", "query": "needle", "scope": "current"}),
            )
            .unwrap(),
            /*max_output_bytes*/ 10_000,
            row_locations,
            &CancellationToken::new(),
        );
        let found: Value = serde_json::from_str(&found.unwrap()).unwrap();
        let anchor = found["matches"][0]["anchor"].clone();
        (id, found["session"].clone(), anchor)
    });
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
