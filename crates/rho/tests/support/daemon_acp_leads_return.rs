//! A session on Claude Code moves to rho's loop in place: in its role, on what
//! Rho kept of the conversation, with its workers, and there and back again.

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::SessionCancel, AgentRuntime, Client, ErrorCode, JobState, PermissionMode,
    SessionCancelParams, SessionChange, SessionId,
};
use serde_json::{json, Value};

use crate::scripted_host::{Reply, ScriptedHost};

use super::{
    super::{
        acp_sessions::{journaled, on_claude_code, prompt, Part},
        sessions::{settled_job, REPLY},
    },
    configure, end,
    outage::{daemon_in, script_summary, CLAUDES},
    reports::{reports_done, saved_notices, told_kind},
    say,
    switch::{on_rho, switch, switch_to},
    taking_turns, Stage,
};

/// How the lead's instructions start.
const LEADS: &str = "You are a lead. Give each goal to an orchestrator";

/// The summary the host writes.
const HOSTS: &str = "Summary by the model on rho's loop.";

/// A stage whose config names a host's model, which no catalog lists. The
/// fixture answers for it in turns, and the host is asked for the summary of
/// a session that moves to it. It writes [`HOSTS`], or nothing while the
/// returned file exists.
fn with_host() -> (Stage, PathBuf) {
    let stage = Stage::new();
    let silent = stage.root.join("silent");
    let host = {
        let silent = silent.clone();
        ScriptedHost::spawn(&[], move |_| {
            Reply::Text(if silent.exists() { "" } else { HOSTS })
        })
    };
    let config = &stage.sandbox.isolated.config_path;
    let read = std::fs::read_to_string(config).unwrap();
    let on_the_host = read.replace(
        "provider = \"xai\"\nmodel = \"grok-fixture\"\nauth = \"xai-oauth\"",
        "provider = \"mock\"\nmodel = \"mock-model\"\nauth = \"none\"",
    );
    assert_ne!(on_the_host, read, "the fixture's config names its model");
    let table = host.provider_table("mock");
    std::fs::write(config, format!("{on_the_host}\n{table}")).unwrap();
    (stage, silent)
}

/// Switches `session` to the host's model on rho's loop.
async fn back(
    client: &Client,
    session: &SessionId,
) -> Result<PermissionMode, (Option<ErrorCode>, String)> {
    switch_to(client, session, "mock", "mock-model").await
}

/// The records `session`'s file gained from its latest handoff to rho's loop
/// on.
fn since_back(stage: &Stage, session: &SessionId) -> Vec<Value> {
    let mut records = stage.sandbox.session_records(session);
    let to_rho = |record: &Value| {
        record["compaction_facts"]["handoff"]["to"]["runtime"] == json!("rho")
            && record["compaction_facts"]["handoff"]["from"]["runtime"] != json!("rho")
    };
    let at = records
        .iter()
        .rposition(to_rho)
        .unwrap_or_else(|| panic!("no handoff to rho in {records:#?}"));
    let path = stage
        .sandbox
        .session_dir(session)
        .unwrap()
        .join("session.jsonl");
    let tree = rho_sessions::session::read_saved_tree(&stage.sandbox.isolated.rho_home(), &path)
        .unwrap()
        .unwrap();
    let id = serde_json::from_value(records[at]["id"].clone()).unwrap();
    let history = tree.history_at_for_tests(&id).unwrap();
    records[at]["transition"]["snapshot"]["history"] = json!(history);
    records.split_off(at)
}

/// Whether any of `records` holds `text`.
fn hold(records: &[Value], text: &str) -> bool {
    records
        .iter()
        .any(|record| record.to_string().contains(text))
}

// Covers: a session on Claude Code goes on on rho's loop in its role, however
// it came to Claude Code: a lead with a lead's instructions, one that ran
// Claude Code's own agent as rho's plain one. Claude writes the summary in the
// conversation it had. The session keeps its mode, a turn runs there, and a
// daemon started after a crash finds it there.
// Kills: a session without instructions, one that lost its role or its mode,
// and a summary that knows less than Claude does.
// Owner: daemon runtime switch (runtime_return.rs, open_agent.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_on_claude_code_goes_back_to_rho() {
    for (name, agent) in [
        ("a lead opened there", "lead"),
        ("a lead that switched there", "lead"),
        ("claude's own", "default"),
    ] {
        let (stage, _) = with_host();
        let workspace = stage.sandbox.workspace.clone();
        let (mut first, client) = daemon_in(&stage, "fixed").await;
        let session = match name {
            "a lead opened there" => stage.open_lead(&client).await,
            "a lead that switched there" => {
                let session = on_rho(&stage, &client, "lead").await;
                switch(&client, &session).await.unwrap();
                session
            }
            _ => {
                let mut opening = on_claude_code(
                    &stage.sandbox,
                    stage.environment.clone(),
                    /*parent*/ None,
                );
                opening.setup = taking_turns();
                client
                    .request::<rho_protocol::methods::SessionNew>(&opening)
                    .await
                    .unwrap()
                    .session
            }
        };
        stage.script(1, vec![say("Claude fixed the giraffe."), end()]);
        stage.turn(&client, &session).await;
        script_summary(&stage, 2, /*answers*/ true);

        let mode = back(&client, &session).await;
        let asked_in = journaled(
            &stage.file(2, "jsonl"),
            "session/resume",
            Part::Param("sessionId"),
        );
        let state = stage.turn(&client, &session).await;
        first.kill().unwrap();
        first.wait().unwrap();
        let (_second, client) = daemon_in(&stage, "fixed").await;
        stage.attach(&client, &session).await;
        let again = stage.turn(&client, &session).await;
        let records = since_back(&stage, &session);

        assert_eq!(
            (
                mode,
                asked_in.len(),
                state,
                again,
                stage.listed(&client, &session).await,
                hold(&records, CLAUDES),
                hold(&records, REPLY),
                hold(&records, LEADS),
                stage.turns(&workspace),
            ),
            (
                Ok(PermissionMode::Bypass),
                1,
                JobState::Completed,
                JobState::Completed,
                json!([agent, "rho"]),
                true,
                true,
                agent == "lead",
                2,
            ),
            "{name}; log:\n{}",
            stage.sandbox.isolated.daemon_log()
        );
    }
}

// Covers: Claude can't write the summary, as when it is out of usage: the
// model the session moves to writes it from the prompts and replies. When
// Claude never answered since the session came to it, the summary that brought
// it there still stands, with the message Claude left unanswered.
// Kills: a session stuck on Claude Code for want of usage.
// Owner: runtime handoff (session_runtime/from_agent.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rhos_model_writes_the_summary_claude_cannot() {
    for (answered, writer) in [(true, HOSTS), (false, REPLY)] {
        let (stage, _) = with_host();
        let (_daemon, client) = daemon_in(&stage, "fixed").await;
        let session = on_rho(&stage, &client, "lead").await;
        switch(&client, &session).await.unwrap();
        if answered {
            stage.script(1, vec![say("Claude fixed the giraffe."), end()]);
        } else {
            script_summary(&stage, 1, /*answers*/ false);
        }
        prompt(&client, &session, "Fix the giraffe.", &stage.environment).await;
        settled_job(&stage.sandbox, &client, &session).await;
        script_summary(&stage, 2, /*answers*/ false);

        let mode = back(&client, &session).await;
        let handoff = since_back(&stage, &session)[0].clone();
        let summary = &handoff["compaction_facts"]["handoff"]["summary"];
        let state = stage.turn(&client, &session).await;

        assert_eq!(
            (
                mode,
                summary.as_str().is_some_and(|text| text.contains(writer)),
                hold(std::slice::from_ref(&handoff), "Fix the giraffe.") || answered,
                state,
                stage.listed(&client, &session).await,
            ),
            (
                Ok(PermissionMode::Bypass),
                true,
                true,
                JobState::Completed,
                json!(["lead", "rho"]),
            ),
            "answered: {answered}; {handoff:#}\nlog:\n{}",
            stage.sandbox.isolated.daemon_log()
        );
    }
}

// Covers: a session goes to Claude Code, back and there again: Claude starts
// afresh from the new summary, and what it did the first time is kept.
// Kills: a second stay that resumes the first one's conversation, and one that
// deletes the only record of it.
// Owner: daemon runtime switch (acp_turns/settings.rs, engine_change.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_goes_there_and_back_again() {
    let (stage, _) = with_host();
    let (_daemon, client) = daemon_in(&stage, "fixed").await;
    let session = stage.open_lead(&client).await;
    stage.script(1, vec![say("The first stay."), end()]);
    stage.turn(&client, &session).await;
    script_summary(&stage, 2, /*answers*/ true);
    back(&client, &session).await.unwrap();
    stage.turn(&client, &session).await;

    let mode = switch(&client, &session).await;
    stage.script(3, vec![say("The second stay."), end()]);
    let state = stage.turn(&client, &session).await;

    let opened = |method| journaled(&stage.file(3, "jsonl"), method, Part::Param("cwd")).len();
    let folder = stage.sandbox.session_dir(&session).unwrap();
    let journal = |agent: &str| {
        std::fs::read_to_string(folder.join(agent).join("events.jsonl")).unwrap_or_default()
    };
    assert_eq!(
        (
            mode,
            state,
            (opened("session/new"), opened("session/resume")),
            journal("agent-1").contains("The first stay."),
            journal("agent").contains("The second stay."),
            stage.listed(&client, &session).await,
        ),
        (
            Ok(PermissionMode::Bypass),
            JobState::Completed,
            (1, 0),
            true,
            true,
            json!(["lead", "claude-cli"]),
        ),
        "log:\n{}",
        stage.sandbox.isolated.daemon_log()
    );
}

// Covers: a worker that works on while its lead goes back to rho's loop: its
// report, made in the middle of the switch, wakes the lead there once, and the
// next worker opens on rho's loop.
// Kills: a report told to the load the switch ended, one told twice, and
// workers that still go to Claude Code.
// Owner: daemon runtime switch (peer_links.rs, open.rs, choices.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workers_report_reaches_a_lead_that_goes_back_once() {
    let (stage, _) = with_host();
    let sandbox = &stage.sandbox;
    let (_daemon, client) = daemon_in(&stage, "tool-call").await;
    let folder = stage.folder("worker-work");
    let lead = on_rho(&stage, &client, "lead").await;
    let on_claude = SessionChange::StartedSessionRuntime {
        runtime: AgentRuntime::ClaudeCli,
        model: None,
    };
    configure(&client, &lead, on_claude).await.unwrap();
    let starts = |folder: &std::path::Path| {
        json!({"id": "start", "name": "sessions", "arguments": {"action": "new",
            "workspace": folder, "agent": "pr-worker", "prompt": "Own the change."}})
    };
    sandbox
        .prompt_tool_call_with_environment(
            &client,
            &lead,
            &starts(&folder),
            stage.environment.clone(),
        )
        .await;
    settled_job(sandbox, &client, &lead).await;
    switch(&client, &lead).await.unwrap();
    stage.script(1, vec![say("Waiting."), end()]);
    stage.turn(&client, &lead).await;

    let (mode, ()) = tokio::join!(back(&client, &lead), async {
        sandbox
            .poll_until("Claude to be asked for the summary", async || {
                (stage.turns(&sandbox.workspace) == 2).then_some(())
            })
            .await;
        stage.script_in(&folder, 1, reports_done());
        sandbox
            .poll_until("the worker to report", async || {
                let jobs = client
                    .request::<rho_protocol::methods::JobList>(
                        &rho_protocol::JobListParams::default(),
                    )
                    .await
                    .unwrap()
                    .jobs;
                jobs.iter()
                    .any(|job| {
                        job.session.as_ref().is_some_and(|id| *id != lead)
                            && job.state == JobState::Completed
                    })
                    .then_some(())
            })
            .await;
        script_summary(&stage, 2, /*answers*/ true);
    });
    let notices = sandbox
        .poll_until("the lead to be told", async || {
            let notices = saved_notices(sandbox, &lead);
            (!notices.is_empty()).then_some(notices)
        })
        .await;
    settled_job(sandbox, &client, &lead).await;
    let next = stage.folder("next-work");
    sandbox
        .prompt_tool_call_with_environment(
            &client,
            &lead,
            &starts(&next),
            stage.environment.clone(),
        )
        .await;
    settled_job(sandbox, &client, &lead).await;

    let told = told_kind(&notices.join("\n"));
    let of_the_worker = saved_notices(sandbox, &lead)
        .iter()
        .filter(|notice| notice.contains(&told[0].0))
        .count();
    assert_eq!(
        (mode, told.len(), of_the_worker, stage.turns(&next),),
        (Ok(PermissionMode::Bypass), 1, 1, 0),
        "{notices:#?}; log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: what refuses or stops the way back leaves the session on Claude
// Code as it was, where its next turn resumes: a session nobody wrote to, a
// model of another agent's, a summary nobody can write, and a person's stop.
// Kills: a half-moved session, and one no turn runs on any more.
// Owner: daemon runtime switch (runtime_return.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_can_not_go_back_stays_on_claude_code() {
    let (stage, silent) = with_host();
    let sandbox = &stage.sandbox;
    let (_daemon, client) = daemon_in(&stage, "fixed").await;
    let session = stage.open_lead(&client).await;
    let unprompted = back(&client, &session).await;
    stage.script(1, vec![say("Claude fixed the giraffe."), end()]);
    stage.turn(&client, &session).await;
    let to_another = switch_to(&client, &session, "antigravity", "default").await;

    script_summary(&stage, 2, /*answers*/ false);
    std::fs::write(&silent, "").unwrap();
    let nobody = back(&client, &session).await;

    let (stopped, ()) = tokio::join!(back(&client, &session), async {
        sandbox
            .poll_until("Claude to be asked for the summary", async || {
                (stage.turns(&sandbox.workspace) == 3).then_some(())
            })
            .await;
        client
            .request::<SessionCancel>(&SessionCancelParams::new(session.clone()))
            .await
            .expect("the session stops");
    });
    script_summary(&stage, 3, /*answers*/ false);
    stage.script(4, vec![end()]);
    let state = stage.turn(&client, &session).await;

    let code = |refused: Result<PermissionMode, (Option<ErrorCode>, String)>| {
        refused.expect_err("the session stays").0
    };
    assert_eq!(
        (
            code(unprompted),
            code(to_another),
            code(nobody),
            code(stopped),
            state,
            journaled(
                &stage.file(4, "jsonl"),
                "session/resume",
                Part::Param("cwd")
            )
            .len(),
            stage.listed(&client, &session).await,
        ),
        (
            Some(ErrorCode::InvalidParams),
            Some(ErrorCode::InvalidParams),
            Some(ErrorCode::HandoffFailed),
            Some(ErrorCode::HandoffFailed),
            JobState::Completed,
            1,
            json!(["lead", "claude-cli"]),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session goes back in the closest stricter mode when rho's loop
// can't run its own, here Auto with no classifier configured, and its tree
// can't go on from a point only Claude Code can.
// Kills: a mode that gets looser on the way, and Claude's time rewound into
// on rho's loop, which has only half of it.
// Owner: daemon runtime switch (from_agent.rs, session_runtime/tree.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_goes_back_in_no_looser_mode() {
    let (stage, _) = with_host();
    let (_daemon, client) = daemon_in(&stage, "fixed").await;
    let session = stage.open_lead(&client).await;
    stage.script(1, vec![say("Claude fixed the giraffe."), end()]);
    stage.turn(&client, &session).await;
    let auto = SessionChange::PermissionMode {
        mode: PermissionMode::Auto,
    };
    configure(&client, &session, auto).await.unwrap();
    script_summary(&stage, 2, /*answers*/ true);

    let mode = back(&client, &session).await;
    let of_claude = stage
        .sandbox
        .session_records(&session)
        .iter()
        .find_map(|record| record["id"].as_str().filter(|_| record["kind"] == "commit"))
        .map(str::to_owned)
        .expect("the file holds a node of Claude's");
    let node = SessionChange::SelectNode {
        node: rho_protocol::TreeNodeId::new(of_claude),
    };
    let rewound = configure(&client, &session, node).await.map(|_| ());

    assert_eq!(
        (mode, rewound),
        (
            Ok(PermissionMode::AllowEdits),
            Err(Some(ErrorCode::InvalidParams)),
        ),
        "log:\n{}",
        stage.sandbox.isolated.daemon_log()
    );
}
