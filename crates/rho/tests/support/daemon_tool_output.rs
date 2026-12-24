//! Tool output on demand through a real daemon: a client that asks leaves a
//! finished call's large items out of its live events, reads them by ref,
//! and keeps reading those the session saved across a daemon restart.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionAttachQueried, SessionToolOutput},
    Client, ClientError, DaemonNotification, DeferredKind, ErrorCode, Notifications,
    SessionAttachParams, SessionAttachQuery, SessionEvent, SessionId, SessionToolOutputParams,
    ToolContent, ToolOutputDeferral, ToolOutputGone, ToolOutputRef, ToolStatus,
};
use serde_json::json;

use super::sessions::{settled_job, Sandbox, DEADLINE};

/// The fixture that makes the tool calls a prompt names.
const MODE: &str = "tool-call";

/// What the client defers: items of 1 KiB or more.
fn deferral() -> ToolOutputDeferral {
    ToolOutputDeferral::new(1024)
}

/// A file far larger than [`deferral`]'s items, so its read and its write's diff
/// are deferred.
fn large_text() -> String {
    (0..400)
        .map(|line| format!("line {line} of the large file\n"))
        .collect()
}

/// Follows `session` while the client lives, leaving `deferral`'s items
/// out; the replay's length.
async fn follow(
    sandbox: &Sandbox,
    session: &SessionId,
    deferral: Option<ToolOutputDeferral>,
) -> (Client, Notifications, u64) {
    let (client, notifications) = sandbox.connect_following().await;
    let mut query = SessionAttachQuery::new(SessionAttachParams {
        session: session.clone(),
        after: None,
        environment: sandbox.client_environment(),
        setup: Default::default(),
    });
    if let Some(deferral) = deferral {
        query = query.with_defer_tool_output(deferral);
    }
    let answer = client
        .request::<SessionAttachQueried>(&query)
        .await
        .unwrap();
    (client, notifications, answer.response.replay_events)
}

/// The refs of the deferred items in the `count` events `notifications`
/// replays.
async fn replayed_refs(notifications: &mut Notifications, count: u64) -> Vec<ToolOutputRef> {
    let mut refs = Vec::new();
    for _ in 0..count {
        let content = loop {
            let notification = tokio::time::timeout(DEADLINE, notifications.recv())
                .await
                .expect("the daemon sends the replay")
                .expect("the connection stays open");
            match notification {
                DaemonNotification::SessionEvent(params) => break params.event,
                _ => continue,
            }
        };
        if let SessionEvent::ToolCall(update) = content {
            refs.extend(
                update
                    .content
                    .into_iter()
                    .flatten()
                    .filter_map(|item| match item {
                        ToolContent::Deferred(item) => Some(item.item),
                        _ => None,
                    }),
            );
        }
    }
    refs
}

/// Whether `content` carries any deferred item.
fn any_deferred(content: &[ToolContent]) -> bool {
    content
        .iter()
        .any(|item| matches!(item, ToolContent::Deferred(_)))
}

/// The content of the next finished tool call `notifications` carries.
async fn finished_call(notifications: &mut Notifications) -> Vec<ToolContent> {
    loop {
        let notification = tokio::time::timeout(DEADLINE, notifications.recv())
            .await
            .expect("the daemon sends the call")
            .expect("the connection stays open");
        let DaemonNotification::SessionEvent(params) = notification else {
            continue;
        };
        if let SessionEvent::ToolCall(update) = params.event {
            if update.status == Some(ToolStatus::Completed) {
                return update.content.unwrap_or_default();
            }
        }
    }
}

/// The ref of the deferred `kind` item in `content`.
fn deferred(content: &[ToolContent], kind: DeferredKind) -> ToolOutputRef {
    content
        .iter()
        .find_map(|item| match item {
            ToolContent::Deferred(item) if item.kind == kind => Some(item.item.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("a deferred {kind:?} in {content:?}"))
}

/// What `rho/session/tool_output` answers for `items`: the items, or the
/// error's code and the refs it names gone.
async fn read(
    sandbox: &Sandbox,
    session: &SessionId,
    items: &[&ToolOutputRef],
) -> Result<Vec<ToolContent>, (Option<ErrorCode>, Option<ToolOutputGone>)> {
    let (client, _notifications) = sandbox.connect_following().await;
    let params = SessionToolOutputParams::new(
        session.clone(),
        items.iter().map(|item| (*item).clone()).collect(),
    );
    match client.request::<SessionToolOutput>(&params).await {
        Ok(answer) => Ok(answer.items.into_iter().map(|item| item.content).collect()),
        Err(ClientError::Rpc { error, .. }) => Err((
            error.error_code(),
            error.data.map(|data| serde_json::from_value(data).unwrap()),
        )),
        Err(other) => panic!("could not read tool output: {other}"),
    }
}

// Covers: a client that asks gets a finished call's large items as refs on
// its live stream, while one that did not ask gets them whole, and reads
// them back whole, the read of a file and the whole-file diff of a write;
// after a daemon restart, a reset replays the read under the ref the live
// event carried, which still reads, while the diff, which only live events
// show, is `ToolOutputGone` naming its ref. A client on a thin link would
// otherwise receive every output whole, or hold refs a restart silently
// broke.
// Owner: daemon tool output by ref (`session_events/deferred.rs`,
// `sessions/tool_output.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deferred_output_reads_by_ref_across_a_restart() {
    let sandbox = Sandbox::new();
    let large = large_text();
    std::fs::write(sandbox.workspace.join("read.txt"), &large).unwrap();
    let client = sandbox.start_daemon(MODE).await;
    let session = sandbox.new_session(&client).await;
    let (follower, mut notifications, _) = follow(&sandbox, &session, Some(deferral())).await;
    let (plain, mut whole, _) = follow(&sandbox, &session, /*deferral*/ None).await;

    let write = json!({
        "id": "write",
        "name": "write",
        "arguments": {"path": "written.txt", "content": large},
    });
    sandbox
        .prompt_text(&client, &session, &write.to_string())
        .await
        .unwrap();
    let diff = deferred(&finished_call(&mut notifications).await, DeferredKind::Diff);
    let mut plain_deferred = any_deferred(&finished_call(&mut whole).await);
    settled_job(&sandbox, &client, &session).await;
    let read_file = json!({
        "id": "read",
        "name": "read_file",
        "arguments": {"path": "read.txt"},
    });
    sandbox
        .prompt_text(&client, &session, &read_file.to_string())
        .await
        .unwrap();
    let text = deferred(&finished_call(&mut notifications).await, DeferredKind::Text);
    plain_deferred |= any_deferred(&finished_call(&mut whole).await);
    settled_job(&sandbox, &client, &session).await;
    let live = read(&sandbox, &session, &[&text, &diff]).await.unwrap();
    drop((client, follower, plain));

    let stop = sandbox.rho(MODE).args(["daemon", "stop"]).status().unwrap();
    assert!(stop.success(), "log:\n{}", sandbox.isolated.daemon_log());
    sandbox.start_daemon(MODE).await;
    let saved = read(&sandbox, &session, &[&text]).await;
    let (_reset, mut notifications, count) = follow(&sandbox, &session, Some(deferral())).await;
    let replayed = replayed_refs(&mut notifications, count).await;
    let gone = read(&sandbox, &session, &[&text, &diff]).await;

    let read_text = |content: &[ToolContent]| match &content[0] {
        ToolContent::Text { text } => text.contains("line 399 of the large file"),
        _ => false,
    };
    assert_eq!(
        (
            plain_deferred,
            replayed.contains(&text),
            live.len(),
            read_text(&live),
            matches!(&live[1], ToolContent::Diff { new_text, .. } if *new_text == large),
            saved.as_deref().map(read_text),
            gone,
        ),
        (
            false,
            true,
            2,
            true,
            true,
            Ok(true),
            Err((
                Some(ErrorCode::ToolOutputGone),
                Some(ToolOutputGone::new(vec![diff.clone()])),
            )),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
