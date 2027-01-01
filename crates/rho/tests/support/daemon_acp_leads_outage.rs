//! A lead leaves rho's loop for Claude Code because its model is out of
//! usage or can't be reached: Claude writes the summary, and a turn that
//! only waits to ask the old model again goes on after the switch.

use std::{
    future::Future,
    path::{Path, PathBuf},
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionCancel, SessionNewQueried, SessionPrompt},
    Client, ContentBlock, ErrorCode, JobState, ModelRef, PermissionMode, SessionCancelParams,
    SessionChange, SessionEvent, SessionId, SessionNewParams, SessionNewQuery, SessionPromptParams,
    SessionSetup, SystemPrompt, SystemPromptMode,
};
use serde_json::{json, Value};

use super::{
    super::{
        acp_sessions::{journaled, prompt, Part},
        sessions::{settled_job, Follower, REPLY},
    },
    configure, end,
    reports::{saved_notices, told_kind},
    say,
    switch::{on_rho, opened_on_rho, switch},
    taking_turns,
    workers::starts_a_subagent,
    Stage,
};

/// What Claude answers when it is asked for the summary.
pub(super) const CLAUDES: &str = "Summary by Claude: remember ZEBRA.";

/// The file whose content says how the old model's provider refuses every
/// request while it exists.
pub(super) fn outage(stage: &Stage) -> PathBuf {
    stage.root.join("outage")
}

/// Starts a daemon whose fixture provider follows [`outage`].
async fn daemon(stage: &Stage) -> (std::process::Child, Client) {
    daemon_in(stage, "fixed").await
}

/// [`daemon`] with the fixture in `mode`.
pub(super) async fn daemon_in(stage: &Stage, mode: &str) -> (std::process::Child, Client) {
    let mut command = stage.sandbox.rho(mode);
    command.env("RHO_AUTOMATION_TEST_OUTAGE", outage(stage));
    stage.sandbox.spawn_daemon(command, &[]).await
}

/// Scripts process `turn` as the one asked for the summary, which speaks
/// ACP v1 with rho: it answers [`CLAUDES`], or can't open a session.
pub(super) fn script_summary(stage: &Stage, turn: usize, answers: bool) {
    let option = |value: &str| json!({"value": value, "name": value});
    let answer = json!([[
        {"step": "update", "update": {
            "sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": CLAUDES},
        }},
        {"step": "stop", "reason": "end_turn"},
    ]]);
    let mut script = json!({
        "modes": ["default", "plan", "bypassPermissions"],
        "config_options": [{
            "id": "model", "name": "model", "category": "model", "type": "select",
            "currentValue": "haiku", "options": [option("default"), option("haiku")],
        }],
        "turns": answer,
        // In the conversation the session had.
        "resumed_turns": answer,
    });
    if !answers {
        script["new_session_error"] = json!("Claude is down too");
        script["wants_sign_in_at"] = json!("session/resume");
    }
    let staged = stage.file(turn, "staged");
    std::fs::write(&staged, script.to_string()).unwrap();
    std::fs::rename(staged, stage.file(turn, "json")).unwrap();
}

/// How many prompts process `turn` got.
fn prompts(journal: &Path) -> usize {
    journaled(journal, "session/prompt", Part::Param("prompt")).len()
}

/// Prompts `session` with `text` while the old model is out of usage, until
/// its turn waits to ask again.
async fn waits_to_retry(stage: &Stage, client: &Client, session: &SessionId, text: &str) {
    std::fs::write(outage(stage), "usage").unwrap();
    until_retry(
        stage,
        session,
        prompt(client, session, text, &stage.environment),
    )
    .await;
}

/// Runs `starts`, then waits until `session`'s turn waits to ask again.
async fn until_retry(stage: &Stage, session: &SessionId, starts: impl Future<Output = ()>) {
    let (mut follower, _) =
        Follower::attach_with_setup(&stage.sandbox, session, Vec::new(), None, taking_turns())
            .await;
    starts.await;
    follower
        .read_until(|event| matches!(event, SessionEvent::ProviderRetry { .. }))
        .await;
    follower.leave().await;
}

// Covers: a session leaves a model that can't write its summary, for want of
// usage or of a connection: the Claude model it moves to writes it from the
// conversation, without tools, and the next turn starts from that summary.
// Kills: a switch that needs the old model, so nobody out of usage can go.
// Owner: runtime handoff (claude_summary_model.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_writes_the_summary_the_old_model_cannot() {
    for refused in ["usage", "unreachable"] {
        let stage = Stage::new();
        script_summary(&stage, 1, /*answers*/ true);
        stage.script(2, vec![end()]);
        let (_daemon, client) = daemon(&stage).await;
        let session = on_rho(&stage, &client, "lead").await;
        std::fs::write(outage(&stage), refused).unwrap();

        let mode = switch(&client, &session).await;
        stage.turn(&client, &session).await;

        let workspace = &stage.sandbox.workspace;
        let asked = stage.prompt_of(workspace, 1).await;
        let tools = journaled(&stage.file(1, "jsonl"), "session/new", Part::Param("_meta"))
            .pop()
            .map(|meta| meta["claudeCode"]["options"]["tools"].clone());
        let given = stage.prompt_of(workspace, 2).await;
        assert_eq!(
            (
                mode,
                asked.contains(REPLY),
                tools,
                std::fs::read_to_string(stage.file(1, "model")).unwrap(),
                given.contains(CLAUDES),
                stage.listed(&client, &session).await,
            ),
            (
                Ok(PermissionMode::Bypass),
                true,
                Some(json!([])),
                "haiku".to_owned(),
                true,
                json!(["lead", "claude-cli"]),
            ),
            "{refused}; log:\n{}",
            stage.sandbox.isolated.daemon_log()
        );
    }
}

// Covers: a switch does not wait out a turn that only waits to ask the old
// model again: it ends the wait, and Claude gets the prompt the old model
// never answered, once and by itself, after the summary.
// Kills: a switch stuck behind the wait, and a prompt lost with the turn.
// Owner: daemon runtime switch (make_way.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_switch_takes_a_prompt_that_waits_for_usage_along() {
    let stage = Stage::new();
    script_summary(&stage, 1, /*answers*/ true);
    stage.script(2, vec![say("Fixed."), end()]);
    let (_daemon, client) = daemon(&stage).await;
    let session = on_rho(&stage, &client, "lead").await;
    waits_to_retry(&stage, &client, &session, "Fix the giraffe.").await;

    let mode = switch(&client, &session).await;
    let given = stage.prompt_of(&stage.sandbox.workspace, 2).await;
    let state = settled_job(&stage.sandbox, &client, &session).await.state;

    assert_eq!(
        (
            mode,
            given.contains(CLAUDES),
            given.matches("Fix the giraffe.").count(),
            state,
            prompts(&stage.file(2, "jsonl")),
            stage.turns(&stage.sandbox.workspace),
        ),
        (
            Ok(PermissionMode::Bypass),
            true,
            1,
            JobState::Completed,
            1,
            2,
        ),
        "{given}\nlog:\n{}",
        stage.sandbox.isolated.daemon_log()
    );
}

// Covers: when nobody can write the summary the switch fails, and the turn
// whose wait it ended goes on on rho's loop by itself.
// Kills: a failed switch that leaves the person's prompt cut short.
// Owner: daemon runtime switch (make_way.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_whose_switch_failed_goes_on_on_rho() {
    let stage = Stage::new();
    let (_daemon, client) = daemon(&stage).await;
    let session = on_rho(&stage, &client, "lead").await;
    waits_to_retry(&stage, &client, &session, "Fix the giraffe.").await;

    let (refused, ()) = tokio::join!(switch(&client, &session), async {
        // The old model answers again by the time Claude can't.
        stage
            .sandbox
            .poll_until("Claude to be asked for the summary", async || {
                (stage.turns(&stage.sandbox.workspace) == 1).then_some(())
            })
            .await;
        std::fs::remove_file(outage(&stage)).unwrap();
        script_summary(&stage, 1, /*answers*/ false);
    });
    let job = stage
        .sandbox
        .poll_until("the turn to go on", async || {
            let job = stage.job(&client, &session).await;
            (job.state == JobState::Completed).then_some(job)
        })
        .await;
    let saved = |text: &str| {
        let records = stage.sandbox.session_records(&session);
        let holds = |record: &&Value| record.to_string().contains(text);
        records.iter().any(|record| holds(&record))
    };

    assert_eq!(
        (
            refused.map_err(|(code, _)| code),
            job.state,
            saved("Fix the giraffe."),
            stage.listed(&client, &session).await,
            stage.turns(&stage.sandbox.workspace),
        ),
        (
            Err(Some(ErrorCode::HandoffFailed)),
            JobState::Completed,
            true,
            json!(["lead", "rho"]),
            1,
        ),
        "log:\n{}",
        stage.sandbox.isolated.daemon_log()
    );
}

// Covers: a daemon that dies in the middle of a switch that ended a turn's
// wait leaves the session on rho's loop, and the next one has the turn go on
// there once a client attaches.
// Kills: a mark kept only in memory, so a crash loses the person's prompt.
// Owner: daemon runtime switch (make_way.rs, jobs/registry.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_cut_for_a_switch_outlives_the_daemon() {
    let stage = Stage::new();
    let (mut first, client) = daemon(&stage).await;
    let session = on_rho(&stage, &client, "lead").await;
    waits_to_retry(&stage, &client, &session, "Fix the giraffe.").await;

    let (_, ()) = tokio::join!(lost(&client, &session), async {
        stage
            .sandbox
            .poll_until("Claude to be asked for the summary", async || {
                (stage.turns(&stage.sandbox.workspace) == 1).then_some(())
            })
            .await;
        first.kill().unwrap();
        first.wait().unwrap();
    });
    // Lets the run the killed daemon left end.
    script_summary(&stage, 1, /*answers*/ false);
    std::fs::remove_file(outage(&stage)).unwrap();
    let (_second, client) = daemon(&stage).await;
    let (follower, _) =
        Follower::attach_with_setup(&stage.sandbox, &session, Vec::new(), None, taking_turns())
            .await;
    let state = settled_job(&stage.sandbox, &client, &session).await.state;
    follower.leave().await;

    assert_eq!(
        (state, stage.listed(&client, &session).await),
        (JobState::Completed, json!(["lead", "rho"])),
        "log:\n{}",
        stage.sandbox.isolated.daemon_log()
    );
}

/// [`switch`], from a daemon that dies before it answers.
async fn lost(client: &Client, session: &SessionId) {
    let change = SessionChange::Model {
        model: ModelRef {
            provider: "claude-code".to_owned(),
            model: "haiku".to_owned(),
        },
        auth: None,
        setup: false,
    };
    configure(client, session, change)
        .await
        .expect_err("the daemon died");
}

// Covers: a turn at work, here in a tool call, ends by itself before the
// switch applies, and nothing goes on after it.
// Kills: a switch that cuts every turn short.
// Owner: daemon runtime switch (make_way.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_at_work_ends_before_the_switch() {
    let stage = Stage::new();
    let client = stage.sandbox.start_daemon("tool-call").await;
    let session = on_rho(&stage, &client, "lead").await;
    let blocked = json!([{
        "id": "blocked", "name": "bash",
        "arguments": {"command": "touch began; while [ ! -e go ]; do sleep 0.02; done; echo worked"},
    }]);
    let workspace = &stage.sandbox.workspace;
    prompt(&client, &session, &blocked.to_string(), &stage.environment).await;
    stage
        .sandbox
        .poll_until("the tool to run", async || {
            workspace.join("began").exists().then_some(())
        })
        .await;

    let (mode, ()) = tokio::join!(switch(&client, &session), async {
        stage
            .sandbox
            .poll_until("the switch to queue", async || {
                let refused = client
                    .request::<SessionPrompt>(&SessionPromptParams {
                        author: rho_protocol::PromptAuthor::Person,
                        session: session.clone(),
                        content: vec![ContentBlock::Text { text: "?".into() }],
                        timeout_ms: None,
                        environment: stage.environment.clone(),
                        idempotency_key: None,
                        grant: None,
                    })
                    .await
                    .expect_err("the session is busy");
                refused.to_string().contains("switching").then_some(())
            })
            .await;
        std::fs::write(workspace.join("go"), "").unwrap();
    });

    let records = stage.sandbox.session_records(&session);
    assert_eq!(
        (
            mode,
            records
                .iter()
                .any(|record| record.to_string().contains("worked\\n")),
            stage.job(&client, &session).await.state,
            stage.turns(workspace),
        ),
        (Ok(PermissionMode::Bypass), true, JobState::Completed, 0),
        "log:\n{}",
        stage.sandbox.isolated.daemon_log()
    );
}

// Covers: a switch no wait can help, to a program that isn't there or of a
// session with a system prompt of its client's, is refused while a turn is at
// work, which goes on. A switch that is to follow a `/compact` nobody sent is
// dropped as any other, not refused.
// Kills: a person who hears only after a long turn that nothing will change.
// Owner: daemon runtime switch (runtime_switch.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_switch_that_can_never_be_is_refused_behind_a_turn_at_work() {
    for (installed, system_prompt, expected) in [
        (false, None, "claude-agent-acp not found"),
        (true, Some("Speak of birds."), "system prompt"),
    ] {
        let mut stage = Stage::new();
        if !installed {
            let bin = stage.root.join("bin");
            std::fs::create_dir(&bin).unwrap();
            for program in ["bash", "sleep"] {
                std::os::unix::fs::symlink(Path::new("/bin").join(program), bin.join(program))
                    .unwrap();
            }
            stage.environment = std::mem::take(&mut stage.environment)
                .into_iter()
                .filter(|(name, _)| name != "PATH")
                .chain([("PATH".to_owned(), bin.display().to_string())])
                .collect();
        }
        let (_daemon, client) = daemon_in(&stage, "tool-call").await;
        let opening = SessionNewQuery::new(
            SessionNewParams {
                cwd: stage.sandbox.workspace.clone(),
                environment: stage.environment.clone(),
                agent: None,
                setup: SessionSetup {
                    system_prompt: system_prompt
                        .map(|text| SystemPrompt::new(SystemPromptMode::Append, text)),
                    ..taking_turns()
                },
                parent: None,
                grant: None,
                worktree: false,
            },
            /*runtime*/ None,
        );
        let session = client
            .request::<SessionNewQueried>(&opening)
            .await
            .unwrap()
            .session;
        let blocked = json!([{"id": "blocked", "name": "bash",
            "arguments": {"command": ": > began; while [ ! -e go ]; do sleep 0.02; done"}}]);
        let workspace = &stage.sandbox.workspace;
        prompt(&client, &session, &blocked.to_string(), &stage.environment).await;
        stage
            .sandbox
            .poll_until("the tool to run", async || {
                workspace.join("began").exists().then_some(())
            })
            .await;

        let refused = switch(&client, &session).await;
        std::fs::write(workspace.join("go"), "").unwrap();
        let state = settled_job(&stage.sandbox, &client, &session).await.state;
        let dropped = configure(
            &client,
            &session,
            SessionChange::ModelAfterCompaction {
                model: ModelRef {
                    provider: "claude-code".to_owned(),
                    model: "haiku".to_owned(),
                },
                auth: None,
            },
        )
        .await
        .map(drop);

        let (code, why) = refused.expect_err("the session can't move");
        assert_eq!(
            (code, why.contains(expected), state, dropped),
            (
                Some(ErrorCode::InvalidParams),
                true,
                JobState::Completed,
                Ok(())
            ),
            "{why}; log:\n{}",
            stage.sandbox.isolated.daemon_log()
        );
    }
}

// Covers: while a turn only waits to ask its model again, a switch refused
// for a running subagent says so at once, and the turn waits on.
// Kills: a silent menu until every retry is over, and a turn cut for nothing.
// Owner: daemon runtime switch (make_way.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_switch_does_not_wait_out_the_retries() {
    let stage = Stage::new();
    let (_daemon, client) = daemon_in(&stage, "tool-call").await;
    let session = on_rho(&stage, &client, "default").await;
    starts_a_subagent(&stage, &client, &session).await;
    waits_to_retry(&stage, &client, &session, "Fix the giraffe.").await;

    let refused = switch(&client, &session).await;
    let state = stage.job(&client, &session).await.state;
    std::fs::write(stage.sandbox.workspace.join("go"), "").unwrap();

    let (code, why) = refused.expect_err("a running subagent refuses the switch");
    assert_eq!(
        (code, why.contains("1 subagent;"), state),
        (Some(ErrorCode::InvalidParams), true, JobState::Running),
        "{why}; log:\n{}",
        stage.sandbox.isolated.daemon_log()
    );
}

// Covers: a person whose turns failed out of usage switches: the messages
// nobody answered reach Claude word for word with the next one, once, and
// start nothing by themselves.
// Kills: a prompt that is in neither the summary nor Claude's first run.
// Owner: daemon sessions handed off to an external runtime (handed_off.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prompts_that_failed_reach_claude_with_the_next_message() {
    let stage = Stage::new();
    stage
        .sandbox
        .set_config("bypass", "provider_max_retries = 0\n");
    script_summary(&stage, 1, /*answers*/ true);
    stage.script(2, vec![end()]);
    stage.script(3, vec![end()]);
    let (_daemon, client) = daemon(&stage).await;
    let session = on_rho(&stage, &client, "lead").await;
    std::fs::write(outage(&stage), "usage").unwrap();
    let mut failed = Vec::new();
    for text in ["Fix the giraffe.", "Please try the giraffe again."] {
        prompt(&client, &session, text, &stage.environment).await;
        let job = settled_job(&stage.sandbox, &client, &session).await;
        failed.push(job.state);
    }

    let mode = switch(&client, &session).await;
    let turns_after_switch = stage.turns(&stage.sandbox.workspace);
    for text in ["continue", "more"] {
        prompt(&client, &session, text, &stage.environment).await;
        settled_job(&stage.sandbox, &client, &session).await;
    }
    let workspace = &stage.sandbox.workspace;
    let first = stage.prompt_of(workspace, 2).await;
    let second = stage.prompt_of(workspace, 3).await;
    let count = |text: &str| first.matches(text).count();

    assert_eq!(
        (
            failed,
            mode,
            turns_after_switch,
            [
                count("Fix the giraffe."),
                count("Please try the giraffe again."),
                count("continue"),
            ],
            second.contains("giraffe"),
        ),
        (
            vec![JobState::Failed, JobState::Failed],
            Ok(PermissionMode::Bypass),
            1,
            [1, 1, 1],
            false,
        ),
        "{first}\nlog:\n{}",
        stage.sandbox.isolated.daemon_log()
    );
}

// Covers: a person who stops the session while the switch that ended a
// turn's wait is under way stops both: the session stays on rho's loop, the
// turn does not go on there, and the next prompt runs.
// Kills: a stopped turn that comes back, and a session left switching.
// Owner: daemon runtime switch (make_way.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_during_the_switch_ends_the_turn_for_good() {
    let stage = Stage::new();
    let (_daemon, client) = daemon(&stage).await;
    let session = on_rho(&stage, &client, "lead").await;
    let before = turns_shown(&stage, &session);
    waits_to_retry(&stage, &client, &session, "Fix the giraffe.").await;

    let (refused, ()) = tokio::join!(switch(&client, &session), async {
        stage
            .sandbox
            .poll_until("Claude to be asked for the summary", async || {
                (stage.turns(&stage.sandbox.workspace) == 1).then_some(())
            })
            .await;
        std::fs::remove_file(outage(&stage)).unwrap();
        client
            .request::<SessionCancel>(&SessionCancelParams {
                session: session.clone(),
            })
            .await
            .expect("the session stops");
    });
    script_summary(&stage, 1, /*answers*/ false);
    let state = stage.job(&client, &session).await.state;
    let next = stage.turn(&client, &session).await;
    let after = turns_shown(&stage, &session);

    assert_eq!(
        (
            refused.map_err(|(code, _)| code),
            state,
            next,
            after - before,
            stage.listed(&client, &session).await,
        ),
        (
            Err(Some(ErrorCode::HandoffFailed)),
            JobState::Interrupted,
            JobState::Completed,
            1,
            json!(["lead", "rho"]),
        ),
        "log:\n{}",
        stage.sandbox.isolated.daemon_log()
    );
}

/// How many of the fixture's replies `session` saved, one for each turn that
/// ran to its end.
fn turns_shown(stage: &Stage, session: &SessionId) -> usize {
    let records = stage.sandbox.session_records(session);
    let texts = records.iter().map(|record| {
        let added = &record["transition"]["delta"]["appended_history"];
        added.to_string().matches(REPLY).count()
    });
    texts.sum()
}

// Covers: a session whose message joined the turn a switch ended hears of one
// end: the turn's that goes on on Claude Code, not of the cut.
// Kills: an "interrupted" notice for a turn that goes on, or no notice.
// Owner: daemon wake for started sessions, across a switch (make_way.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_waits_for_the_turn_hears_one_end() {
    let stage = Stage::new();
    let sandbox = &stage.sandbox;
    let (_daemon, client) = daemon_in(&stage, "tool-call").await;
    let worker = on_rho(&stage, &client, "lead").await;
    let asker = opened_on_rho(&stage, &client, "lead", &stage.folder("asker")).await;
    let blocked = json!([{
        "id": "blocked", "name": "bash",
        "arguments": {"command": "touch began; while [ ! -e go ]; do sleep 0.02; done; echo worked"},
    }]);
    prompt(&client, &worker, &blocked.to_string(), &stage.environment).await;
    sandbox
        .poll_until("the tool to run", async || {
            sandbox.workspace.join("began").exists().then_some(())
        })
        .await;
    let joins = json!({"id": "ask", "name": "sessions", "arguments": {
        "action": "prompt", "session": worker, "prompt": "Tell me when it is done."}});
    sandbox
        .prompt_tool_call_with_environment(&client, &asker, &joins, stage.environment.clone())
        .await;
    settled_job(sandbox, &client, &asker).await;
    std::fs::write(outage(&stage), "usage").unwrap();
    until_retry(&stage, &worker, async {
        std::fs::write(sandbox.workspace.join("go"), "").unwrap();
    })
    .await;

    let (mode, ()) = tokio::join!(switch(&client, &worker), async {
        sandbox
            .poll_until("Claude to be asked for the summary", async || {
                (stage.turns(&sandbox.workspace) == 1).then_some(())
            })
            .await;
        // The asker's model answers what it is told, whenever that is.
        std::fs::remove_file(outage(&stage)).unwrap();
        script_summary(&stage, 1, /*answers*/ true);
    });
    stage.script(2, vec![say("Done."), end()]);
    let notices = sandbox
        .poll_until("the asker to be told", async || {
            let notices = saved_notices(sandbox, &asker);
            (!notices.is_empty()).then_some(notices)
        })
        .await;

    assert_eq!(
        (mode, told_kind(&notices.join("\n"))),
        (
            Ok(PermissionMode::Bypass),
            vec![(worker.as_str().to_owned(), "completed".to_owned())],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
