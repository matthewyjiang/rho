//! Daemon sessions on Kiro, through the real binary and a scripted
//! `kiro-cli` (`tests/fixtures/kiro_acp`): one agent process per turn, each
//! turn after the first loading the agent's own session. No real Kiro ran.

use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{RuntimeList, SessionCancel, SessionConfigure, SessionNewQueried, SessionSteer},
    AgentRuntime, ApprovalAsk, Ask, Client, ClientEnvironment, ClientError, ErrorCode, InputAnswer,
    JobState, Operation, PermissionMode, RuntimeListParams, RuntimeModels, SessionCancelParams,
    SessionChange, SessionConfigureParams, SessionEvent, SessionId, SessionNewParams,
    SessionNewQuery, SessionSetup, SessionSteerParams, TurnErrorKind, TurnOutcome,
};
use serde_json::{json, Value};

use super::{
    acp_sessions::{answer, journaled, next_input, prompt, Part},
    sessions::{settled_job, Follower, Sandbox},
};

/// The id the scripted Kiro gives its session.
const KIRO_SESSION: &str = "kiro-session";

/// The agent rho sends, and the mode that selects it.
const AGENT: &str = "rho-fenced-agent";

/// A scripted `kiro-cli` first on a client's PATH.
struct FakeKiro {
    bin: PathBuf,
    environment: ClientEnvironment,
}

impl FakeKiro {
    /// Plays `script`, and notes each `acp` process's arguments and the
    /// variables rho sets for it, a line each. It answers no other command.
    fn new(sandbox: &Sandbox, script: &Value) -> Self {
        use std::os::unix::fs::PermissionsExt;

        let bin = sandbox.workspace.parent().unwrap().join("fake-kiro-bin");
        std::fs::create_dir_all(&bin).unwrap();
        let program = bin.join("kiro-cli");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\n\
                 cd_bin='{bin}'\n\
                 case \"$*\" in 'acp --agent-engine v3 --auth-method cli'*) ;; *) exit 99 ;; esac\n\
                 printf '%s\\n' \"$*\" >> \"$cd_bin/args\"\n\
                 printf '%s\\n' \"$KIRO_TRUST_CLASSIFIER_MODE $KIRO_DISABLE_SESSION_TITLE_LLM\" >> \"$cd_bin/env\"\n\
                 if [ -e \"$cd_bin/old\" ]; then case \"$*\" in *--workspace-trust*)\n\
                 echo \"error: unexpected argument '--workspace-trust' found\" >&2; exit 2 ;; esac; fi\n\
                 RHO_TUI_TEST_MODE=matrix exec '{rho}' __acp-fixture-agent --script \"$cd_bin/script.json\" --journal \"$cd_bin/journal.jsonl\"\n",
                bin = bin.display(),
                rho = env!("CARGO_BIN_EXE_rho"),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let environment = sandbox
            .client_environment()
            .into_iter()
            .filter(|(name, _)| name != "PATH")
            .chain([("PATH".to_owned(), path)])
            .collect();
        let kiro = Self { bin, environment };
        kiro.play(script);
        kiro
    }

    /// Later processes play `script`, on a journal of their own.
    fn play(&self, script: &Value) {
        std::fs::write(self.bin.join("script.json"), script.to_string()).unwrap();
        for file in ["journal.jsonl", "args", "env"] {
            let _none_yet = std::fs::remove_file(self.bin.join(file));
        }
    }

    fn journal(&self) -> PathBuf {
        self.bin.join("journal.jsonl")
    }

    /// The lines of what the shim noted in `file`.
    fn noted(&self, file: &str) -> Vec<String> {
        let noted = std::fs::read_to_string(self.bin.join(file)).unwrap_or_default();
        noted.lines().map(str::to_owned).collect()
    }

    /// What `method`'s requests carried in `param`.
    fn sent(&self, method: &str, param: &str) -> Vec<Value> {
        journaled(&self.journal(), method, Part::Param(param))
    }

    /// The option each permission ask was answered with, in order.
    fn permissions(&self) -> Vec<Value> {
        journaled(&self.journal(), "session/request_permission", Part::Reply)
            .into_iter()
            .map(|reply| reply["outcome"]["optionId"].clone())
            .collect()
    }

    /// The first text block of each prompt.
    fn prompts(&self) -> Vec<String> {
        self.sent("session/prompt", "prompt")
            .iter()
            .map(|prompt| prompt[0]["text"].as_str().unwrap_or_default().to_owned())
            .collect()
    }

    /// A new session on Kiro in the sandbox's workspace, in `mode`.
    fn query(&self, sandbox: &Sandbox, mode: PermissionMode) -> SessionNewQuery {
        SessionNewQuery::new(
            SessionNewParams {
                cwd: sandbox.workspace.clone(),
                environment: self.environment.clone(),
                agent: None,
                setup: SessionSetup::default(),
                parent: None,
                grant: None,
                worktree: false,
            },
            Some(AgentRuntime::Kiro),
        )
        .permission_mode(mode)
    }
}

/// The conversation of `session.json`.
fn conversation() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/kiro_acp/session.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn text(text: &str) -> Value {
    json!({"step": "update", "update": {
        "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text},
    }})
}

fn stop() -> Value {
    json!({"step": "stop", "reason": "end_turn"})
}

/// A Kiro that answers setup as `kiro` says and plays `turns`.
fn script(kiro: Value, turns: Value) -> Value {
    json!({"kiro": kiro, "turns": turns})
}

async fn open(client: &Client, query: &SessionNewQuery) -> SessionId {
    client
        .request::<SessionNewQueried>(query)
        .await
        .expect("the session opens")
        .session
}

/// Runs `session`'s later turns on Kiro's `model`.
async fn switch(client: &Client, session: &SessionId, model: &str) {
    let model = rho_protocol::ModelRef {
        provider: "kiro".to_owned(),
        model: model.to_owned(),
    };
    client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: session.clone(),
            change: SessionChange::Model {
                model,
                auth: None,
                setup: false,
            },
        })
        .await
        .expect("the session takes the model");
}

/// Prompts `session` with `text` and follows its turn to the end: what a
/// client saw of it, and why it failed, if it did.
async fn turn(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    kiro: &FakeKiro,
    text: &str,
) -> (Vec<SessionEvent>, Option<(TurnErrorKind, String)>) {
    let (mut follower, attached) = Follower::attach(sandbox, session, Vec::new(), None).await;
    for _ in 0..attached.replay_events {
        follower.read_until(|_| true).await;
    }
    let replayed = follower.events.len();
    prompt(client, session, text, &kiro.environment).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    let events: Vec<_> = follower.leave().await.into_iter().map(|(_, e)| e).collect();
    let events = events[replayed..].to_vec();
    let failed = events.iter().find_map(|event| match event {
        SessionEvent::TurnEnded {
            outcome: TurnOutcome::Failed { error },
            ..
        } => Some((error.kind, error.message.clone())),
        _ => None,
    });
    (events, failed)
}

/// The agent's words in `events`.
fn reply(events: &[SessionEvent]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::AgentMessageChunk { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// The `_meta.kiro` a session in `mode` is opened with, without the agent's
/// prompt.
fn fence(mode: PermissionMode) -> Value {
    let beyond = |effect: &str| {
        let workspace = json!([".", "./**"]);
        json!([
            {"capability": "fs_read", "match": workspace, "effect": "allow"},
            {"capability": "web_fetch", "effect": "allow"},
            {"capability": "web_search", "effect": "allow"},
            {"capability": "fs_read", "match": ["**"], "exclude": workspace, "effect": effect},
            {"capability": "fs_write", "effect": effect},
            {"capability": "shell", "effect": effect},
            {"capability": "subagent", "effect": effect},
            {"capability": "mcp", "match": ["*"], "exclude": ["rho/*"], "effect": effect},
        ])
    };
    let (tools, rules, persons_mcp) = match mode {
        PermissionMode::Plan => (json!(["read", "web", "@rho"]), beyond("deny"), false),
        PermissionMode::Supervised => (json!(["*"]), beyond("ask"), true),
        _ => (
            json!(["*"]),
            json!([{"capability": "all", "effect": "allow"}]),
            true,
        ),
    };
    json!({
        "customAgents": [{
            "id": AGENT,
            "name": AGENT,
            "description": "The agent rho runs this session as.",
            "tools": tools,
            "permissions": {"rules": rules},
            "includeMcpJson": persons_mcp,
        }],
        "modeId": AGENT,
        "settings": {"universalBackgroundTool": {"enabled": false}},
    })
}

/// The `_meta.kiro` of `method`'s one request, and the agent's prompt taken
/// out of it.
fn sent_fence(kiro: &FakeKiro, method: &str) -> (Value, String) {
    let mut sent = kiro.sent(method, "_meta");
    assert_eq!(sent.len(), 1, "{method}: {sent:#?}");
    let mut fence = sent.remove(0)["kiro"].take();
    let agent = fence["customAgents"][0].as_object_mut().unwrap();
    let prompt = agent.remove("prompt").unwrap_or_default();
    (fence, prompt.as_str().unwrap_or_default().to_owned())
}

// Covers: each mode starts Kiro and opens its session exactly as fenced, and
// loads it fenced and with rho's whole instructions again after a daemon
// restart, in a process that has no memory of the agent, never opening an empty session in place of a lost
// one; a file change and a command then run, are asked for, or are refused
// as the mode says, once each and never for good, the review of a change the
// person allowed not asked again; a sub-agent's or replayed words are no
// part of the reply; and Kiro's credits show.
// Owner: daemon sessions on Kiro (kiro_runtime fence, policy and executable).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kiro_session_is_fenced_as_its_mode_says_and_again_after_a_restart() {
    use PermissionMode::{Bypass, Plan, Supervised};
    let sandbox = Sandbox::new();
    let kiro = FakeKiro::new(&sandbox, &conversation());
    let (mut daemon, mut client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let untrusted = " --workspace-trust=untrusted";
    for (mode, trust, autopilot, answers) in [
        (Plan, untrusted, "off", ["reject", "reject", "reject"]),
        (Supervised, untrusted, "off", ["accept", "reject", "accept"]),
        (Bypass, "", "on", ["accept", "accept", "accept"]),
    ] {
        kiro.play(&conversation());
        let session = open(&client, &kiro.query(&sandbox, mode)).await;
        let answering = async {
            if mode != Supervised {
                return Vec::new();
            }
            let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
            let mut asked = Vec::new();
            for given in [InputAnswer::AllowOnce, InputAnswer::Deny { reason: None }] {
                let input = next_input(&mut follower).await;
                answer(&client, &session, &input, given).await;
                asked.push(match input.ask {
                    Ask::Approval(ApprovalAsk {
                        operation: Operation::AgentTool { title },
                        ..
                    }) => title,
                    other => panic!("Kiro asked no approval: {other:?}"),
                });
            }
            asked
        };
        let ((events, failed), asked) =
            tokio::join!(turn(&sandbox, &client, &session, &kiro, "Go."), answering);
        let credits = events.iter().any(|event| {
            matches!(event, SessionEvent::Notice { text, .. }
                if text == "kiro reports 0.27 credits used, 3% of its context full")
        });
        let (opened, instructions) = sent_fence(&kiro, "session/new");
        let expected_asks: &[&str] = match mode {
            Supervised => &["Write new.txt", "In /elsewhere: echo hello"],
            _ => &[],
        };
        assert_eq!(
            (
                failed,
                reply(&events),
                credits,
                opened,
                instructions.contains("harness"),
                kiro.sent("session/set_mode", "modeId"),
                asked,
                kiro.permissions(),
            ),
            (
                None,
                "rho-kiro-first".to_owned(),
                true,
                fence(mode),
                true,
                vec![json!(AGENT)],
                expected_asks.iter().map(|ask| (*ask).to_owned()).collect(),
                answers.map(Value::from).to_vec(),
            ),
            "{mode:?}\nlog:\n{}",
            sandbox.isolated.daemon_log()
        );

        // Killed, as a crash would: the next daemon reopens it from its file.
        drop(client);
        daemon.kill().unwrap();
        daemon.wait().unwrap();
        (daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
        let (events, failed) = turn(&sandbox, &client, &session, &kiro, "Still there?").await;
        let mut loaded = fence(mode);
        loaded["requireExisting"] = true.into();
        loaded["noReplay"] = true.into();
        let (reopened, reminded) = sent_fence(&kiro, "session/load");
        let args = format!("acp --agent-engine v3 --auth-method cli{trust}");
        let set: Vec<_> = kiro
            .sent("session/set_config_option", "configId")
            .into_iter()
            .zip(kiro.sent("session/set_config_option", "value"))
            .collect();
        // Kiro opens with autopilot on.
        let expected_set = match autopilot {
            "on" => vec![],
            off => vec![(json!("autopilot"), json!(off)); 2],
        };
        assert_eq!(
            (
                failed,
                reply(&events),
                kiro.sent("session/load", "sessionId"),
                reopened,
                reminded,
                set,
                kiro.noted("args"),
                kiro.noted("env"),
            ),
            (
                None,
                "rho-kiro-loaded".to_owned(),
                vec![json!(KIRO_SESSION)],
                loaded,
                instructions,
                expected_set,
                vec![args; 2],
                vec!["off true".to_owned(); 2],
            ),
            "{mode:?}\nlog:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
}

// Covers: a run stops before its first prompt, saying why, when Kiro does
// not run it as fenced: it falls back to its own agent while it answers
// success, has a shell in Plan, refuses an option the fence needs, is not the
// V3 agent, is too old to leave the person's hooks out, or has nobody signed
// in, which alone fails the turn as an authentication error; and it stops
// mid-turn when Kiro leaves the agent.
// Owner: daemon sessions on Kiro (kiro_runtime watch, policy, auth).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kiro_run_that_is_not_fenced_never_prompts() {
    let sandbox = Sandbox::new();
    let answers = json!([[text("unfenced"), stop()]]);
    let kiro = FakeKiro::new(&sandbox, &script(json!({}), answers.clone()));
    let client = sandbox.start_daemon("tool-call").await;
    let left = json!([[
        text("fenced"),
        {"step": "update", "update": {"sessionUpdate": "config_option_update", "configOptions": [{
            "id": "mode", "name": "Mode", "category": "mode", "type": "select",
            "currentValue": "vibe", "options": [{"value": "vibe", "name": "vibe"}],
        }]}},
        {"step": "hang"},
    ]]);
    let cases = [
        (json!({"ignores_agent": true}), &answers, AGENT, 0),
        (
            json!({"forgets_agent": true}),
            &answers,
            "agent Rho sent",
            0,
        ),
        (
            json!({"tool_tags": ["read", "shell"]}),
            &answers,
            "(shell)",
            0,
        ),
        (json!({"not_v3": true}), &answers, "update Kiro CLI", 0),
        (json!({"signed_out": true}), &answers, "`kiro-cli login`", 0),
        (
            json!({"refuses_options": true}),
            &answers,
            "Unknown option",
            0,
        ),
        (json!({}), &left, "`vibe`", 1),
    ];
    for (setup, turns, why, prompts) in cases {
        kiro.play(&script(setup.clone(), turns.clone()));
        let session = open(&client, &kiro.query(&sandbox, PermissionMode::Plan)).await;
        let (_, failed) = turn(&sandbox, &client, &session, &kiro, "Go.").await;
        let (kind, said) = failed.expect("the turn fails");
        let wants_sign_in = !setup["signed_out"].is_null();
        assert_eq!(
            (
                said.contains(why),
                kiro.prompts().len(),
                kind == TurnErrorKind::Authentication
            ),
            (true, prompts, wants_sign_in),
            "{setup}\nsaid: {said}\nlog:\n{}",
            sandbox.isolated.daemon_log()
        );
    }

    kiro.play(&script(json!({}), answers));
    std::fs::write(kiro.bin.join("old"), "").unwrap();
    let mut old = Vec::new();
    for mode in [PermissionMode::Supervised, PermissionMode::Bypass] {
        let session = open(&client, &kiro.query(&sandbox, mode)).await;
        let (events, failed) = turn(&sandbox, &client, &session, &kiro, "Go.").await;
        let update = failed.map(|(_, message)| message.contains("to 3.9.0 or later"));
        old.push((update, reply(&events)));
    }
    assert_eq!(
        old,
        [(Some(true), String::new()), (None, "unfenced".to_owned()),],
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a message sent while a Kiro turn runs reaches Kiro once: read into
// the turn, or, when Kiro drops it or still holds it as the turn ends, as the
// next turn, taken out of Kiro's queue first.
// Owner: daemon sessions on Kiro (acp_runtime steering, kiro_runtime
// session_news).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_to_a_running_kiro_turn_is_read_once() {
    let sandbox = Sandbox::new();
    let kiro = FakeKiro::new(&sandbox, &script(json!({}), json!([])));
    let client = sandbox.start_daemon("tool-call").await;
    for (steers, clears, prompts) in [("inject", 0, 1), ("drop", 0, 2), ("hold", 1, 2)] {
        kiro.play(&script(
            json!({"steers": steers}),
            json!([
                [text("working"), {"step": "await_steer"}, text(", done"), stop()],
                [text("next"), stop()],
            ]),
        ));
        let session = open(&client, &kiro.query(&sandbox, PermissionMode::Plan)).await;
        let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
        prompt(&client, &session, "Start.", &kiro.environment).await;
        follower
            .read_until(|event| matches!(event, SessionEvent::AgentMessageChunk { .. }))
            .await;
        client
            .request::<SessionSteer>(&SessionSteerParams {
                session: session.clone(),
                text: "Also this.".to_owned(),
            })
            .await
            .expect("a running Kiro turn takes a message");
        let state = settled_job(&sandbox, &client, &session).await.state;
        follower
            .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
            .await;
        let shown = follower
            .leave()
            .await
            .into_iter()
            .filter(|(_, event)| matches!(event, SessionEvent::UserMessage { steer: Some(_), .. }))
            .count();
        let steered = kiro.sent("_session/steer", "message");
        let mut expected_prompts = vec!["Start.".to_owned(), "Also this.".to_owned()];
        expected_prompts.truncate(prompts);
        assert_eq!(
            (
                state,
                shown,
                steered,
                kiro.sent("_session/steer/clear", "sessionId").len(),
                kiro.prompts(),
            ),
            (
                JobState::Completed,
                1,
                vec![json!("Also this.")],
                clears,
                expected_prompts,
            ),
            "{steers}\nlog:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}

// Covers: a cancel stops a Kiro turn; the next turn loads the session, and
// one whose session Kiro lost fails as not restored rather than starting
// over in an empty one.
// Owner: daemon sessions on Kiro (kiro_runtime auth: Kiro's code for a lost
// session is the one for a sign-in).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_kiro_session_goes_on_and_a_lost_one_says_so() {
    let sandbox = Sandbox::new();
    let hanging = json!([[text("working"), {"step": "hang"}]]);
    let after = json!({"loaded_turns": [[text("back"), stop()]]});
    let kiro = FakeKiro::new(&sandbox, &script(after, hanging));
    let client = sandbox.start_daemon("tool-call").await;
    let session = open(&client, &kiro.query(&sandbox, PermissionMode::Bypass)).await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    prompt(&client, &session, "Wait.", &kiro.environment).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::AgentMessageChunk { .. }))
        .await;
    client
        .request::<SessionCancel>(&SessionCancelParams {
            session: session.clone(),
        })
        .await
        .unwrap();
    let cancelled = settled_job(&sandbox, &client, &session).await.state;
    follower.leave().await;
    let (events, failed) = turn(&sandbox, &client, &session, &kiro, "Go on.").await;
    let goes_on = (reply(&events), failed);

    kiro.play(&script(json!({"lost_session": true}), json!([])));
    let (_, lost) = turn(&sandbox, &client, &session, &kiro, "And now?").await;

    assert_eq!(
        (
            cancelled,
            goes_on,
            lost.map(|(kind, _)| kind),
            kiro.prompts()
        ),
        (
            JobState::Cancelled,
            ("back".to_owned(), None),
            Some(TurnErrorKind::ConversationNotRestored),
            vec![],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: Kiro reaches rho's tools over the stdio server a session declares,
// and its ask for one is answered without the person, whom it would
// otherwise reach in Supervised, while the same tool of another server is
// the person's to allow.
// Owner: daemon sessions on Kiro (kiro_runtime policy: naming rho's tools).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_supervised_kiro_session_runs_rhos_tools_without_asking() {
    let sandbox = Sandbox::new();
    let ask = |server: &str| {
        let call = format!("call-{server}");
        let title = format!("@{server}/questionnaire");
        let options = [
            ("accept", "allow_once"),
            ("always-accept", "allow_always"),
            ("reject", "reject_once"),
        ]
        .map(|(id, kind)| json!({"optionId": id, "name": id, "kind": kind}));
        [
            json!({"step": "update", "update": {
                "sessionUpdate": "tool_call", "toolCallId": call, "title": title, "kind": "other",
                "status": "pending", "_meta": {"kiro": {"serverName": server}},
            }}),
            json!({"step": "extension", "method": "session/request_permission", "params": {
                "sessionId": KIRO_SESSION,
                "toolCall": {"toolCallId": call, "status": "pending", "title": title},
                "options": options,
                "_meta": {"kiro": {"mcpTool": {"version": 1, "identity": {
                    "serverName": server, "toolName": "questionnaire",
                }}}},
            }}),
        ]
    };
    let questions = json!([{
        "id": "color", "question": "Which color?", "type": "choice", "choices": ["Red", "Blue"],
    }]);
    let call = json!({"step": "stdio_mcp", "message": {
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "questionnaire", "arguments": {"questions": questions}},
    }});
    let setup = json!([
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "kiro", "version": "1"},
        }},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
    ]);
    let steps: Vec<_> = ask("rho")
        .into_iter()
        .chain([call])
        .chain(ask("other"))
        .chain([text("asked"), stop()])
        .collect();
    let stdio = json!({"stdio_mcp": {"how": "spawn", "setup": setup}});
    let kiro = FakeKiro::new(&sandbox, &script(stdio, json!([steps])));
    let client = sandbox.start_daemon("tool-call").await;
    let session = open(&client, &kiro.query(&sandbox, PermissionMode::Supervised)).await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;

    prompt(&client, &session, "Go.", &kiro.environment).await;
    // The served tool's own question, not an approval of its call.
    let question = next_input(&mut follower).await;
    let picked = [("color".to_owned(), vec!["Blue".to_owned()])].into();
    let picked = InputAnswer::Answers { answers: picked };
    answer(&client, &session, &question, picked).await;
    let other = next_input(&mut follower).await;
    answer(
        &client,
        &session,
        &other,
        InputAnswer::Deny { reason: None },
    )
    .await;
    let state = settled_job(&sandbox, &client, &session).await.state;

    let result = journaled(&kiro.journal(), "stdio/mcp", Part::Reply).pop();
    let result = result.unwrap_or_default().to_string();
    assert_eq!(
        (
            state,
            matches!(question.ask, Ask::Approval(_)),
            result.contains("Blue"),
            matches!(other.ask, Ask::Approval(_)),
            kiro.permissions(),
        ),
        (
            JobState::Completed,
            false,
            true,
            true,
            vec![json!("accept"), json!("reject")],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session another session starts runs on Kiro in a mode that asks
// nobody, and is refused in Supervised, where nobody could answer, as every
// Kiro session is in a mode rho can't hold Kiro to.
// Owner: daemon sessions on Kiro (kiro_runtime fence gate, sessions/new.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_starts_one_on_kiro_in_a_mode_that_asks_nobody() {
    use PermissionMode::{AllowEdits, Auto, Bypass, Plan, Supervised};
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let kiro = FakeKiro::new(&sandbox, &script(json!({}), json!([])));
    let client = sandbox.start_daemon("tool-call").await;
    let parent = sandbox.new_session(&client).await;
    let mut opened = Vec::new();
    for (parent, mode) in [
        (Some(&parent), Plan),
        (Some(&parent), Bypass),
        (Some(&parent), Supervised),
        (None, Auto),
        (None, AllowEdits),
    ] {
        kiro.play(&script(
            json!({}),
            json!([[text("rho-kiro-child"), stop()]]),
        ));
        let mut query = kiro.query(&sandbox, mode);
        query.params.parent = parent.cloned();
        opened.push(match client.request::<SessionNewQueried>(&query).await {
            Ok(session) => {
                let session = session.session;
                Ok(reply(
                    &turn(&sandbox, &client, &session, &kiro, "Go.").await.0,
                ))
            }
            Err(ClientError::Rpc { error, .. }) => Err(error.error_code()),
            Err(error) => panic!("the open failed outside the protocol: {error}"),
        });
    }
    let refused = Err(Some(ErrorCode::PermissionModeUnsupported));
    assert_eq!(
        opened,
        [
            Ok("rho-kiro-child".to_owned()),
            Ok("rho-kiro-child".to_owned()),
            refused.clone(),
            refused.clone(),
            refused,
        ],
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: an approval for the session covers only the file it was given for,
// and only writing it, though Kiro asks to delete it for the same resource;
// each ask names both, and one that names nothing is put each time. Rho keeps
// the approval itself: Kiro is told yes once per call, never for always.
// Owner: daemon sessions on Kiro (kiro_runtime asked; acp_asks keeps them).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_approval_for_the_session_covers_one_file_of_kiros_writes() {
    let sandbox = Sandbox::new();
    let ask = |(tool, title, file): (&str, &str, Option<&str>)| {
        let options = [
            ("always-accept", "allow_always"),
            ("accept", "allow_once"),
            ("reject", "reject_once"),
        ]
        .map(|(id, kind)| json!({"optionId": id, "name": id, "kind": kind}));
        let consent = file.map(|file| json!({"capability": "fs_write", "resource": file}));
        json!({"step": "extension", "method": "session/request_permission", "params": {
            "sessionId": KIRO_SESSION,
            "toolCall": {"toolCallId": "change", "status": "pending", "title": title},
            "options": options,
            "_meta": {"kiro": {"toolId": tool, "consent": consent}},
        }})
    };
    let write = |file| ("fs_write", "Write File", file);
    let delete = |file| ("delete_file", "Delete File", file);
    let asks = [
        write(Some("a.txt")),
        write(Some("a.txt")),
        write(Some("/etc/b")),
        delete(Some("a.txt")),
        write(None),
        write(None),
    ]
    .map(ask);
    let steps: Vec<_> = asks.into_iter().chain([text("written"), stop()]).collect();
    let kiro = FakeKiro::new(&sandbox, &script(json!({}), json!([steps])));
    let client = sandbox.start_daemon("tool-call").await;
    let session = open(&client, &kiro.query(&sandbox, PermissionMode::Supervised)).await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;

    prompt(&client, &session, "Go.", &kiro.environment).await;
    let mut asked = Vec::new();
    for _ in 0..5 {
        let input = next_input(&mut follower).await;
        answer(&client, &session, &input, InputAnswer::AllowForSession).await;
        asked.push(match input.ask {
            Ask::Approval(ApprovalAsk {
                operation: Operation::AgentTool { title },
                ..
            }) => title,
            other => panic!("Kiro asked no approval: {other:?}"),
        });
    }
    let state = settled_job(&sandbox, &client, &session).await.state;
    assert_eq!(
        (state, asked, kiro.permissions()),
        (
            JobState::Completed,
            [
                "Write a.txt",
                "Write /etc/b",
                "Delete a.txt",
                "Write File",
                "Write File",
            ]
            .map(str::to_owned)
            .to_vec(),
            vec![json!("accept"); 6],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a model Kiro names only after it answered `session/new` is still
// set, then the effort only that model offers, though an earlier session on
// the default model showed none; the runtime list then offers both, with what Kiro would run on unasked as the default, and none of the
// options rho sets or leaves to the person; switched to a model without an
// effort, the session goes on without it; and a model Kiro does not offer,
// which Kiro itself would take, fails the turn before its prompt.
// Owner: daemon sessions on Kiro (kiro_runtime models, acp_runtime
// handshake and latest_options).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kiro_session_sets_the_model_kiro_offers_late_and_then_its_effort() {
    let sandbox = Sandbox::new();
    let late = script(
        json!({"models_late": true, "loaded_turns": [[text("went on"), stop()]]}),
        json!([[text("thought"), stop()]]),
    );
    let kiro = FakeKiro::new(&sandbox, &late);
    let client = sandbox.start_daemon("tool-call").await;
    let plan = || kiro.query(&sandbox, PermissionMode::Plan);
    let default = open(&client, &plan()).await;
    let (_, first_failed) = turn(&sandbox, &client, &default, &kiro, "Go.").await;

    kiro.play(&late);
    let effort = [("effortLevel".to_owned(), "high".to_owned())];
    let session = open(&client, &plan().runtime_options(effort.into())).await;
    switch(&client, &session, "claude-sonnet-5").await;
    let (events, failed) = turn(&sandbox, &client, &session, &kiro, "Go.").await;
    let set: Vec<_> = kiro
        .sent("session/set_config_option", "configId")
        .into_iter()
        .zip(kiro.sent("session/set_config_option", "value"))
        .collect();
    let listed = client
        .request::<RuntimeList>(&RuntimeListParams::new(kiro.environment.clone()))
        .await
        .unwrap()
        .runtimes
        .into_iter()
        .find(|runtime| runtime.runtime == AgentRuntime::Kiro)
        .unwrap();
    let default = match listed.models {
        RuntimeModels::LastSeen { default, .. } => Some(default),
        _ => None,
    };
    let options: Vec<_> = listed
        .options
        .into_iter()
        .flat_map(|seen| seen.options)
        .map(|option| (option.id, option.default))
        .collect();

    switch(&client, &session, "auto").await;
    let (switched, switched_failed) = turn(&sandbox, &client, &session, &kiro, "Go.").await;
    let left_out = switched.iter().any(|event| {
        matches!(event, SessionEvent::Notice { text, .. } if text.contains("`effortLevel`"))
    });

    kiro.play(&late);
    let gone = open(&client, &plan()).await;
    switch(&client, &gone, "gone").await;
    let (_, refused) = turn(&sandbox, &client, &gone, &kiro, "Go.").await;

    assert_eq!(
        (first_failed, (reply(&switched), switched_failed), left_out),
        (None, ("went on".to_owned(), None), true),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
    assert_eq!(
        (
            (reply(&events), failed),
            set,
            default.map(|default| default.model),
            options,
            refused.map(|(_, message)| message.contains("`gone`")),
            kiro.prompts(),
        ),
        (
            ("thought".to_owned(), None),
            [
                ("model", "claude-sonnet-5"),
                ("autopilot", "off"),
                ("effortLevel", "high"),
            ]
            .map(|(id, value)| (json!(id), json!(value)))
            .to_vec(),
            Some("auto".to_owned()),
            vec![("effortLevel".to_owned(), "medium".to_owned())],
            Some(true),
            vec![],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
