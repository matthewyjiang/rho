//! What a daemon session records about a compaction after it commits: the
//! follow-up figures of its compaction report, which `/info` shows as
//! "After run", and the usage ledger's follow-up columns.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::SessionReportRead, CompactionReread, CompactionStatus, ContentBlock, SessionEvent,
    SessionReport, SessionReportData, SessionReportParams,
};
use serde_json::{json, Value};

use super::sessions::{settled_job, through_codemode, Follower, Sandbox};

/// The prompt size the fixture provider reports for its first request; each
/// later request reports one more.
const PROMPT_TOKENS: u64 = 4_000;

// Covers: after `/compact` in a daemon session, its compaction report says
// the size the provider reports for the first request after it (not one
// from before),
// once the one-step turn that sent it ends; the tool calls that follow, one
// of them a repeat of a read the compaction removed, count in the re-read
// window, and reach the usage ledger when the daemon stops with that window
// still open (#1908).
// Owner: session runtime compaction follow-up, through the real daemon.
#[tokio::test]
async fn a_daemon_session_records_what_follows_a_compaction() {
    let sandbox = Sandbox::new();
    std::fs::write(sandbox.workspace.join("notes.txt"), "notes\n".repeat(2_000)).unwrap();
    std::fs::write(sandbox.workspace.join("other.txt"), "other\n").unwrap();
    let mut command = sandbox.rho("tool-call");
    command.env(
        "RHO_AUTOMATION_TEST_PROMPT_TOKENS",
        PROMPT_TOKENS.to_string(),
    );
    let (mut daemon, client) = sandbox.spawn_daemon(command, &[]).await;
    let session = sandbox.new_session(&client).await;
    let read = |id: &str, path: &str| {
        json!({"id": id, "name": "read_file", "arguments": {"path": path}}).to_string()
    };
    let prompt = async |texts: &[String]| {
        for text in texts {
            sandbox.prompt_text(&client, &session, text).await.unwrap();
            settled_job(&sandbox, &client, &session).await;
        }
    };
    let after_run = async || {
        let report = client
            .request::<SessionReportRead>(&SessionReportParams::new(
                session.clone(),
                SessionReport::Compaction,
            ))
            .await
            .unwrap()
            .report;
        let SessionReportData::Compaction(report) = report else {
            panic!("not a typed compaction report: {report:?}");
        };
        report
            .last_run
            .map(|run| (run.next_prompt_tokens, run.reread))
    };

    // Requests 0 and 1 read the file and reply; 2 writes the summary; 3
    // answers the plain prompt in one step.
    prompt(&[
        read("first-read", "notes.txt"),
        "/compact".to_owned(),
        "after the compaction".to_owned(),
    ])
    .await;
    let after_prompt = after_run().await;
    prompt(&[
        read("repeated-read", "notes.txt"),
        read("other-read", "other.txt"),
    ])
    .await;
    let after_calls = after_run().await;
    let stop = sandbox
        .rho("tool-call")
        .args(["daemon", "stop"])
        .status()
        .unwrap();
    assert!(stop.success(), "log:\n{}", sandbox.isolated.daemon_log());
    daemon.wait().unwrap();
    let ledger =
        rusqlite::Connection::open(sandbox.isolated.rho_home().join("usage.sqlite3")).unwrap();
    let followed = ledger
        .prepare(
            "SELECT trigger, next_prompt_tokens, reread_window, reread_tool_calls,
                    reread_repeated, reread_tracked
             FROM compaction_events",
        )
        .unwrap()
        .query_map([], |row| {
            Ok(json!([
                row.get::<_, String>(0)?,
                row.get::<_, Option<u64>>(1)?,
                row.get::<_, Option<u32>>(2)?,
                row.get::<_, Option<u32>>(3)?,
                row.get::<_, Option<u32>>(4)?,
                row.get::<_, Option<u32>>(5)?,
            ]))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<Value>>>()
        .unwrap();

    let reread = |tool_calls, repeated| CompactionReread {
        window_tool_calls: 24,
        tool_calls,
        repeated,
        tracked: 1,
    };
    assert_eq!(
        (after_prompt, after_calls, followed),
        (
            Some((Some(PROMPT_TOKENS + 3), Some(reread(0, 0)))),
            Some((Some(PROMPT_TOKENS + 3), Some(reread(2, 1)))),
            vec![json!(["manual", PROMPT_TOKENS + 3, 24, 2, 1, 1])]
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// What `events` show of the conversation, in order.
fn shown(events: &[(rho_protocol::Seq, SessionEvent)]) -> Vec<String> {
    let mut shown: Vec<String> = Vec::new();
    for (_, event) in events {
        let entry = match event {
            SessionEvent::UserMessage { content, .. } => match content.as_slice() {
                [ContentBlock::Text { text }] => format!("user: {text}"),
                content => format!("user: {content:?}"),
            },
            SessionEvent::ToolCall(call) => {
                let arguments = call.raw_input.as_ref();
                let Some(path) = arguments.and_then(|input| input["path"].as_str()) else {
                    continue;
                };
                format!("read: {path}")
            }
            SessionEvent::Compaction {
                status: CompactionStatus::Completed { .. },
                ..
            } => "compaction".to_owned(),
            SessionEvent::AgentMessageChunk { text, .. } => format!("agent: {text}"),
            _ => continue,
        };
        if shown.last() != Some(&entry) {
            shown.push(entry);
        }
    }
    shown
}

// Covers: after a compaction part way through a turn, the checklist it
// restates for the model shows in the transcript as a message of the person,
// or the turn's later steps aren't saved until it ends, so a daemon that dies
// in it loses them.
// Owner: session runtime turn persistence, through the real daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_goes_on_past_the_checklist_a_compaction_restates() {
    let sandbox = Sandbox::new();
    sandbox.set_config(
        "bypass",
        // The fourth read must cross the wait bound (64.8%) so the
        // next step answers the restatement, not the original message.
        "[compaction]\ncompact_threshold_percent = 63\ncompact_target_percent = 45\n",
    );
    std::fs::write(
        sandbox.isolated.rho_home().join("models.toml"),
        "[models.\"xai/grok-fixture\"]\nusable_context_window = 120000\n",
    )
    .unwrap();
    std::fs::write(sandbox.workspace.join("big.txt"), "notes\n".repeat(9_000)).unwrap();
    std::fs::write(sandbox.workspace.join("after.txt"), "only in the file\n").unwrap();
    let release = sandbox.workspace.join("release");
    let read =
        |id: &str, path: &str| json!({"id": id, "name": "read_file", "arguments": {"path": path}});
    // The restated checklist is the input the fixture's third step answers.
    // A checklist set in a script leaves no `todo` call to keep, so each
    // compaction restates it.
    let script = json!({"script": [
        [read("big-1", "big.txt"), read("big-2", "big.txt"), read("big-3", "big.txt"), {"reply": "read"}],
        [
            through_codemode("list", "todo", json!({"todos": [{"content": "step", "status": "pending"}]})),
            read("big-4", "big.txt"),
        ],
        [read("after", "after.txt"), {"hold_reply": release}, {"reply": "done"}],
    ]})
    .to_string();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let session = sandbox.new_session(&client).await;
    sandbox
        .prompt_text(&client, &session, &script)
        .await
        .unwrap();
    settled_job(&sandbox, &client, &session).await;
    sandbox
        .prompt_text(&client, &session, "go on")
        .await
        .unwrap();
    let held = sandbox.workspace.join("release.held");
    sandbox
        .poll_until("the step after the compaction", async || {
            held.exists().then_some(())
        })
        .await;

    // As a daemon that dies here leaves the file.
    let export = sandbox.workspace.join("export.json");
    let exported = sandbox
        .rho("tool-call")
        .args(["sessions", "export", session.as_str(), "--output"])
        .arg(&export)
        .status()
        .unwrap();
    assert!(exported.success());
    let saved_step = std::fs::read_to_string(&export)
        .unwrap()
        .contains("only in the file");
    std::fs::write(&release, "").unwrap();
    settled_job(&sandbox, &client, &session).await;
    drop(client);
    let stop = sandbox
        .rho("tool-call")
        .args(["daemon", "stop"])
        .status()
        .unwrap();
    assert!(stop.success(), "log:\n{}", sandbox.isolated.daemon_log());
    daemon.wait().unwrap();
    let (_daemon, _client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let (mut follower, attached) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    for _ in 0..attached.replay_events {
        follower.read_until(|_| true).await;
    }

    assert_eq!(
        (saved_step, shown(&follower.events)),
        (
            true,
            vec![
                format!("user: {script}"),
                "read: big.txt".to_owned(),
                "agent: read".to_owned(),
                "user: go on".to_owned(),
                "read: big.txt".to_owned(),
                "compaction".to_owned(),
                "read: after.txt".to_owned(),
                "agent: done".to_owned(),
            ]
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
