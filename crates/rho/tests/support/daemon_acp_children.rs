//! The runs the `agent` tool delegates to Claude Code, and the subagents
//! Claude starts on its own in one, as child jobs of the run's, through the
//! real binary and a scripted `claude-agent-acp` (ACP v2), and a run it
//! delegates to Antigravity (ACP v1).

use pretty_assertions::assert_eq;
use rho_protocol::{methods::JobList, ChildRole, JobListParams, JobState, JobSummary, SessionId};
use serde_json::json;

use super::{
    acp_sessions::{fake_claude_journal, fake_claude_playing, journaled, Part},
    sessions::{fake_antigravity_journal, fake_antigravity_playing, settled, settled_job, Sandbox},
};

/// Whether `job` is of a child an agent runtime started on its own.
fn started_by_runtime(job: &JobSummary) -> bool {
    job.child.as_ref().map(|child| child.role) == Some(ChildRole::Runtime)
}

/// Whether `job` is of the child the fake's root starts, not of that
/// child's own.
fn the_child(job: &JobSummary) -> bool {
    started_by_runtime(job) && titled(job, "Reply pong")
}

fn the_grandchild(job: &JobSummary) -> bool {
    started_by_runtime(job) && titled(job, "Reply ping")
}

fn titled(job: &JobSummary, title: &str) -> bool {
    job.child.as_ref().and_then(|child| child.title.as_deref()) == Some(title)
}

/// The reply the run of `child`, a job of `session`'s, recorded beside the
/// session's subagents, if it is there.
fn reply_beside(
    sandbox: &Sandbox,
    session: &SessionId,
    child: &JobSummary,
) -> Option<serde_json::Value> {
    let status = sandbox
        .session_dir(session)?
        .join("subagents")
        .join(child.run.as_ref()?)
        .join("result.json");
    let status = std::fs::read_to_string(status).ok()?;
    Some(serde_json::from_str::<serde_json::Value>(&status).unwrap()["result"].clone())
}

/// Claude's subagent tools among those each `session/new` the fake heard
/// asked for, and the tools it kept off.
fn nested_tools(sandbox: &Sandbox) -> Vec<(Vec<serde_json::Value>, Option<serde_json::Value>)> {
    journaled(
        &fake_claude_journal(sandbox),
        "session/new",
        Part::Param("_meta"),
    )
    .iter()
    .map(|meta| {
        let options = &meta["claudeCode"]["options"];
        let tools = options["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|tool| *tool == "Task" || *tool == "Agent")
            .cloned()
            .collect();
        (tools, options.get("disallowedTools").cloned())
    })
    .collect()
}

// Covers: a run the `agent` tool delegates to a Claude Code agent whose
// definition declares `Task` turns Claude's subagent tools on, and a
// subagent Claude starts in it is a child job of the run's job, of role
// `runtime`, with a run of its own beside the session's subagents holding
// its reply, and the subagent that one starts is its child in turn; an agent
// that does not declare it keeps them off, and the
// subagent its agent starts anyway (the script starts one) is not recorded.
// Owner: delegated runtime children (subagent_manager.rs, agent_executor.rs,
// runtime_child_host.rs, daemon subagents.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delegated_claude_runs_own_subagent_is_its_child_job() {
    let cases = [
        (
            "declares Task",
            "[Read, Task]",
            (vec![json!("Task"), json!("Agent")], None),
            &["pong", "ping"][..],
        ),
        (
            "declares no Task",
            "[Read]",
            (Vec::new(), Some(json!(["Task", "Agent"]))),
            &[],
        ),
    ];
    for (name, tools, nested, expected) in cases {
        let sandbox = Sandbox::new();
        let environment = fake_claude_playing(&sandbox, "session_v2_subagent.json");
        std::fs::create_dir_all(sandbox.isolated.rho_home().join("agents")).unwrap();
        std::fs::write(
            sandbox.isolated.rho_home().join("agents/claude-tasker.md"),
            format!(
                "---\nid: claude-tasker\ndescription: Claude Code agent that starts subagents\nruntime: claude-cli\ntools: {tools}\nprompt: replace\n---\nWork.\n"
            ),
        )
        .unwrap();
        sandbox.set_permission_mode("bypass");
        let client = sandbox.start_daemon("tool-call").await;
        let session = sandbox.new_session(&client).await;
        let call = json!({
            "id": "delegate",
            "name": "agent",
            "arguments": {"agent_id": "claude-tasker", "prompt": "Ask a subagent for pong."},
        });
        sandbox
            .prompt_tool_call_with_environment(&client, &session, &call, environment)
            .await;
        let delegated = settled(&sandbox, &client, |job| {
            job.child.as_ref().map(|child| child.role) == Some(ChildRole::Delegated)
        })
        .await;
        // The run's job lists its agent's children before it ends (the
        // daemon reads all the run told before recording how it ended), so
        // one listing after it ended has every child it will have.
        let listed = client
            .request::<JobList>(&JobListParams::default())
            .await
            .unwrap()
            .jobs;
        let children = match listed.iter().any(started_by_runtime) {
            true => vec![
                settled(&sandbox, &client, the_child).await,
                settled(&sandbox, &client, the_grandchild).await,
            ],
            false => Vec::new(),
        };
        let parents = std::iter::once(&delegated).chain(&children);
        let nesting = children
            .iter()
            .zip(parents)
            .all(|(child, parent)| child.parent.as_ref() == Some(&parent.id));
        let replies: Vec<_> = children
            .iter()
            .map(|child| (child.state, reply_beside(&sandbox, &session, child)))
            .collect();

        assert_eq!(
            (delegated.state, nested_tools(&sandbox), nesting, replies,),
            (
                JobState::Completed,
                vec![nested],
                true,
                expected
                    .iter()
                    .map(|reply| (JobState::Completed, Some(json!(reply))))
                    .collect(),
            ),
            "{name}; log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}

// Covers: a Supervised Claude child asks in its parent's session, with no
// implicit grant from settings, declared tools or a previous child. Only
// one-shot answers reach Claude, and the child cannot ask for a form.
// Owner: daemon delegation to Claude Code.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn supervised_claude_children_ask_in_the_parent_session() {
    use super::{
        acp_sessions::{answer, next_input},
        sessions::Follower,
    };
    use rho_protocol::{ApprovalSource, Ask, InputAnswer, Operation};

    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_asks.json");
    let agents = sandbox.isolated.rho_home().join("agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join("helper.md"),
        "---\nid: helper\ndescription: Run a command\nruntime: claude-cli\ntools: [Bash]\ninherit_claude_config: true\n---\nWork.\n",
    )
    .unwrap();
    sandbox.set_config("supervised", "agent_concurrency = 1\n");
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let call = |id| {
        json!({
            "id": id, "name": "agent",
            "arguments": {"agent_id": "helper", "prompt": "Run the command."},
        })
    };
    // Both requests must arrive before either is answered, despite the
    // single global and Claude slot. Each adapter uses the same call id.
    let pair = json!([call("first"), call("second")]);
    sandbox
        .prompt_tool_call_with_environment(&client, &session, &pair, environment.clone())
        .await;
    let first = next_input(&mut live).await;
    let second = next_input(&mut live).await;
    assert_ne!(first.subagent, second.subagent);
    for (request, decision) in [
        (second, InputAnswer::AllowForSession),
        (first, InputAnswer::Deny { reason: None }),
    ] {
        let Ask::Approval(approval) = &request.ask else {
            panic!("expected approval: {request:?}")
        };
        assert_eq!(
            (&approval.source, &approval.operation),
            (
                &ApprovalSource::ExternalAgent {
                    runtime: "claude-cli".into()
                },
                &Operation::AgentTool {
                    title: "`touch go`".into()
                }
            )
        );
        let child = request.subagent.as_ref().unwrap();
        answer(&client, &session, &request, decision).await;
        let job = settled_job(&sandbox, &client, child.session.as_ref().unwrap()).await;
        assert_eq!(job.run.as_ref(), Some(&child.run));
    }
    settled_job(&sandbox, &client, &session).await;
    // A later run must still ask about that same command.
    sandbox
        .prompt_tool_call_with_environment(&client, &session, &call("third"), environment)
        .await;
    let third = next_input(&mut live).await;
    answer(&client, &session, &third, InputAnswer::AllowOnce).await;
    settled_job(&sandbox, &client, &session).await;
    let journal = fake_claude_journal(&sandbox);
    let replies = journaled(&journal, "session/request_permission", Part::Reply);
    assert_eq!(
        replies
            .iter()
            .map(|value| &value["outcome"]["optionId"])
            .collect::<Vec<_>>(),
        [&json!("allow-once"), &json!("reject"), &json!("allow-once")]
    );
    for meta in journaled(&journal, "session/new", Part::Param("_meta")) {
        let options = &meta["claudeCode"]["options"];
        assert_eq!(
            (
                &options["tools"],
                &options["settingSources"],
                options.get("allowedTools")
            ),
            (&json!(["Bash"]), &json!([]), None)
        );
    }
    for capabilities in journaled(&journal, "initialize", Part::Param("clientCapabilities")) {
        assert_eq!(capabilities.get("elicitation"), None);
    }
}

// Covers: with one slot, a Claude child that asks about two calls at once
// leaves the slot to other work until both are answered: Claude makes no
// model request before its last call ends. Each answer still reaches Claude
// at once, so the allowed call runs meanwhile.
// Owner: daemon delegation to Claude Code.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_child_keeps_lending_its_slot_until_its_last_answer() {
    use super::{
        acp_sessions::{answer, next_input},
        sessions::Follower,
    };
    use rho_protocol::{IdleWake, InputAnswer, SessionSetup};

    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_v2_asks.json");
    let agents = sandbox.isolated.rho_home().join("agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join("helper.md"),
        "---\nid: helper\ndescription: Run a command\nruntime: claude-cli\ntools: [Bash]\n---\nWork.\n",
    )
    .unwrap();
    sandbox.set_config("supervised", "agent_concurrency = 1\n");
    let client = sandbox.start_daemon("tool-call").await;
    // The parent's turn ends while its children run on.
    let setup = SessionSetup {
        idle_wake: IdleWake::Turn,
        ..SessionSetup::default()
    };
    let session = sandbox.new_session_with_setup(&client, setup).await;
    let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let delegate = |agent: &str| {
        json!({
            "id": agent, "name": "agent",
            "arguments": {"agent_id": agent, "prompt": "Work."},
        })
    };
    sandbox
        .prompt_tool_call_with_environment(
            &client,
            &session,
            &delegate("helper"),
            environment.clone(),
        )
        .await;
    let first = next_input(&mut live).await;
    let second = next_input(&mut live).await;
    let claude = first.subagent.as_ref().unwrap().session.clone().unwrap();
    settled_job(&sandbox, &client, &session).await;

    answer(&client, &session, &first, InputAnswer::AllowOnce).await;
    let journal = fake_claude_journal(&sandbox);
    let replies = || journaled(&journal, "session/request_permission", Part::Reply).len();
    sandbox
        .poll_until("Claude to hear the first answer", async || {
            (replies() == 1).then_some(())
        })
        .await;
    sandbox
        .prompt_tool_call_with_environment(&client, &session, &delegate("default"), environment)
        .await;
    let other = settled(&sandbox, &client, |job| {
        job.child.as_ref().map(|child| child.role) == Some(ChildRole::Delegated)
            && job.session.as_ref() != Some(&claude)
    })
    .await;
    assert_eq!((other.state, replies()), (JobState::Completed, 1));

    answer(&client, &session, &second, InputAnswer::AllowOnce).await;
    let claude = settled_job(&sandbox, &client, &claude).await;
    assert_eq!((claude.state, replies()), (JobState::Completed, 2));
}

// Covers: a run the `agent` tool starts on Claude Code is served rho's tools,
// none that start agents among them. What a served call asks, a question or
// an approval, waits in the session that started the run, on one slot. The
// run outlives its turn until the process it started ended, whose result
// starts its next turn. Kills: a child without the tools, asks nobody
// hears, and a run that ends, and kills its process, with its turn.
// Owner: daemon delegation to Claude Code (served tools).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_child_uses_rhos_tools() {
    use super::{
        acp_sessions::{answer, next_input},
        sessions::Follower,
    };
    use rho_protocol::{Ask, InputAnswer};

    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_v2_tools.json");
    let agents = sandbox.isolated.rho_home().join("agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join("helper.md"),
        "---\nid: helper\ndescription: Run a command\nruntime: claude-cli\ntools: [Bash]\n---\nWork.\n",
    )
    .unwrap();
    let gate = sandbox.workspace.join("gate");
    let made = std::process::Command::new("mkfifo")
        .arg(&gate)
        .status()
        .unwrap();
    assert!(made.success(), "mkfifo: {made}");
    sandbox.set_config("supervised", "agent_concurrency = 1\n");
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let call = json!({
        "id": "delegate", "name": "agent",
        "arguments": {"agent_id": "helper", "prompt": "Work."},
    });
    sandbox
        .prompt_tool_call_with_environment(&client, &session, &call, environment)
        .await;

    let question = next_input(&mut live).await;
    let child = question.subagent.clone().unwrap();
    answer(
        &client,
        &session,
        &question,
        InputAnswer::Answers {
            answers: [("color".to_owned(), vec!["Red".to_owned()])].into(),
        },
    )
    .await;
    let approval = next_input(&mut live).await;
    let asked = (
        matches!(approval.ask, Ask::Approval(_)),
        approval.subagent.clone(),
    );
    answer(&client, &session, &approval, InputAnswer::AllowOnce).await;
    let journal = fake_claude_journal(&sandbox);
    let calls = || journaled(&journal, "mcp/message", Part::Reply);
    sandbox
        .poll_until("the child to start its process", async || {
            (calls().len() == 4).then_some(())
        })
        .await;
    // Ends the process, once it reads.
    std::fs::write(&gate, "from the gate").unwrap();
    let job = settled_job(&sandbox, &client, child.session.as_ref().unwrap()).await;

    let listed = calls()[1]["result"]["tools"].clone();
    let mut listed: Vec<_> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .filter(|name| ["agent", "agents", "codemode", "process"].contains(&name.as_str()))
        .collect();
    listed.sort();
    let prompts = journaled(&journal, "session/prompt", Part::Param("prompt"));
    assert_eq!(
        (
            asked,
            job.state,
            listed,
            prompts.len(),
            prompts[1].to_string().contains("from the gate"),
        ),
        (
            (true, Some(child)),
            JobState::Completed,
            vec!["codemode".to_owned(), "process".to_owned()],
            2,
            true,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a run the `agent` tool starts on Antigravity is served rho's tools
// too, over the stdio bridge and with the bridge's `await`: its question
// waits in the session that started it, it may start a process and no
// subagent, and on ACP v1 as well it stays open until that process's result
// came, which starts its next turn, with one slot in all. Kills: agy children
// served nothing, and a v1 run that ends with its turn and stops the process.
// Owner: daemon delegation to Antigravity (served tools, ACP v1).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_antigravity_child_uses_rhos_tools() {
    use super::{
        acp_sessions::{answer, next_input},
        sessions::Follower,
    };
    use rho_protocol::InputAnswer;

    let sandbox = Sandbox::new();
    let environment = fake_antigravity_playing(&sandbox, "session_child_tools.json");
    let gate = sandbox.workspace.join("gate");
    let made = std::process::Command::new("mkfifo")
        .arg(&gate)
        .status()
        .unwrap();
    assert!(made.success(), "mkfifo: {made}");
    sandbox.set_config("bypass", "agent_concurrency = 1\n");
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let call = json!({
        "id": "delegate", "name": "agent",
        "arguments": {"agent_id": "antigravity-worker", "prompt": "Work."},
    });
    sandbox
        .prompt_tool_call_with_environment(&client, &session, &call, environment)
        .await;

    let question = next_input(&mut live).await;
    let child = question.subagent.clone().unwrap();
    answer(
        &client,
        &session,
        &question,
        InputAnswer::Answers {
            answers: [("color".to_owned(), vec!["Red".to_owned()])].into(),
        },
    )
    .await;
    let journal = fake_antigravity_journal(&sandbox);
    let calls = || journaled(&journal, "stdio/mcp", Part::Reply);
    sandbox
        .poll_until("the child to start its process", async || {
            (calls().len() == 4).then_some(())
        })
        .await;
    // Ends the process, once it reads.
    std::fs::write(&gate, "from the gate").unwrap();
    let job = settled_job(&sandbox, &client, child.session.as_ref().unwrap()).await;

    let listed = calls()[1]["result"]["tools"].clone();
    let mut listed: Vec<_> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .filter(|name| ["agent", "agents", "await", "process"].contains(&name.as_str()))
        .collect();
    listed.sort();
    let prompts = journaled(&journal, "session/prompt", Part::Param("prompt"));
    assert_eq!(
        (
            job.state,
            listed,
            prompts.len(),
            prompts[1].to_string().contains("from the gate"),
        ),
        (
            JobState::Completed,
            vec!["await".to_owned(), "process".to_owned()],
            2,
            true,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: an agent of rho's that a session on Antigravity starts runs there
// too, on the model agy says the session runs on, as nobody chose one; in
// Plan its scripts read and search files and read pages, as its definition
// lists, and neither change files nor run commands; and the call's answer
// names what it goes without. Kills: a subagent on Rho, or on agy's default
// model, and an `explorer` on agy that can't search.
// Owner: daemon delegation from Antigravity.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_antigravity_sessions_agent_runs_on_antigravity() {
    use super::acp_sessions::{on_antigravity, prompt};
    use rho_protocol::{
        methods::{SessionNewQueried, SessionObserve},
        SessionObserveParams,
    };

    let sandbox = Sandbox::new();
    let environment = fake_antigravity_playing(&sandbox, "session_subagents.json");
    sandbox.set_permission_mode("plan");
    let client = sandbox.start_daemon("tool-call").await;
    let opening = on_antigravity(&sandbox, environment.clone(), /*parent*/ None);
    let session = client
        .request::<SessionNewQueried>(&opening)
        .await
        .expect("the session opens on Antigravity")
        .session;
    prompt(&client, &session, "Go.", &environment).await;
    let explorer = settled(&sandbox, &client, |job| {
        job.child.as_ref().and_then(|child| child.agent.as_deref()) == Some("explorer")
    })
    .await;
    let observed = client
        .request::<SessionObserve>(&SessionObserveParams {
            session: explorer.session.unwrap(),
            after: None,
        })
        .await
        .unwrap();
    let model = observed.options.model.current;

    // By process: the session's, then the explorer's.
    let answers: Vec<_> = journaled(
        &fake_antigravity_journal(&sandbox),
        "stdio/mcp",
        Part::Reply,
    )
    .into_iter()
    .filter_map(|reply| {
        let result = &reply["result"];
        let text = result["content"][0]["text"].as_str()?.to_owned();
        Some((result["isError"] == json!(true), text))
    })
    .collect();
    let started = answers
        .iter()
        .find(|(failed, text)| !failed && text.contains("(explorer) started"))
        .unwrap_or_else(|| panic!("no run started: {answers:#?}"));
    let scripts: Vec<Vec<String>> = answers
        .iter()
        .filter_map(|(_, text)| serde_json::from_str(text).ok())
        .collect();
    let explorers = scripts
        .iter()
        .find(|names| names.iter().any(|name| name == "grep"))
        .unwrap_or_else(|| panic!("no script may search: {answers:#?}"));
    assert_eq!(
        (
            explorer.state,
            (model.provider.as_str(), model.model.as_str()),
            started.1.contains("reasoning level `low`"),
            [
                "read_file",
                "grep",
                "glob",
                "list_dir",
                "fetch_content",
                "bash",
                "edit",
                "write"
            ]
            .map(|name| explorers.iter().any(|offered| offered == name)),
        ),
        (
            JobState::Completed,
            ("antigravity", "gemini-4-argon"),
            true,
            [true, true, true, true, true, false, false, false],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: in Auto too, a run the `agent` tool starts on Claude Code asks in
// the session that started it, in Claude's own `auto` mode, whatever tools
// its definition lists. Kills: the unattended fence, which refuses to start
// a definition with `Bash`.
// Owner: daemon delegation to Claude Code (Auto).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_auto_claude_child_asks_in_the_parent_session() {
    use super::{
        acp_sessions::{answer, next_input},
        sessions::Follower,
    };
    use rho_protocol::InputAnswer;

    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_asks.json");
    let agents = sandbox.isolated.rho_home().join("agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join("helper.md"),
        "---\nid: helper\ndescription: Run a command\nruntime: claude-cli\ntools: [Bash]\n---\nWork.\n",
    )
    .unwrap();
    sandbox.set_config("auto", super::sessions::CLASSIFIER);
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let call = json!({
        "id": "delegate", "name": "agent",
        "arguments": {"agent_id": "helper", "prompt": "Work."},
    });
    sandbox
        .prompt_tool_call_with_environment(&client, &session, &call, environment)
        .await;
    let asked = next_input(&mut live).await;
    let child = asked.subagent.clone().unwrap();
    answer(&client, &session, &asked, InputAnswer::AllowOnce).await;
    let job = settled_job(&sandbox, &client, child.session.as_ref().unwrap()).await;

    let journal = fake_claude_journal(&sandbox);
    assert_eq!(
        (
            job.state,
            journaled(&journal, "session/set_mode", Part::Param("modeId")),
            journaled(&journal, "session/request_permission", Part::Reply)[0]["outcome"]
                ["optionId"]
                .clone(),
        ),
        (
            JobState::Completed,
            vec![json!("auto")],
            json!("allow-once")
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
