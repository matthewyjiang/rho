use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use pretty_assertions::assert_eq;
use rho_protocol::{SessionId, Trigger, TriggerTarget};
use rho_sdk::{
    model::{
        AssistantMessage, ContentBlock, Message, MessageTime, ModelEvent, ModelIdentity,
        ModelRequest, ModelResponse, ProviderContextBlock, ReplayScope, ToolCall, ToolSpec,
    },
    provider::{
        ModelProvider, ProviderFuture, ProviderTurnContext, ScriptedProvider, ScriptedTurn,
    },
    tool::{ScriptedTool, ScriptedToolOutcome, Tool, ToolOutput},
    CancellationToken, Rho, SessionOptions, SessionRequestPrefix, SystemPrompt, UserInput,
    Workspace,
};
use serde_json::json;
use tokio::{
    sync::{mpsc, Notify},
    time::timeout,
};

use crate::{
    app::{
        policy::AppPolicy,
        pull_requests::{PullRequests, ScriptedForge},
        runtime_builder::{build_runtime_with_max_steps, RuntimeBuildOptions},
        session_runtime::{
            test_support::unattended_runtime_on, QuestionSupport, SessionEvent, SessionRuntime,
            Turn, TurnIo, TurnOutcome,
        },
        triggers::{test_support::triggers_in, By},
    },
    compaction::CompactionConfig,
    config::{CompactionLevels, CompactionPercents, Config},
    permission::PermissionMode,
    session::{settled_turn::TurnEnd, tree::RestoredNode},
    tools::sdk_registry::{AppToolSet, StaticToolBundle},
};

/// Bounds each wait on an explicit signal; never the way a test syncs.
const TEST_BUDGET: Duration = Duration::from_secs(5);

// Covers: a run that crosses its compaction threshold mid-turn compacts
// automatically and still finishes with the model's reply.
// Owner: session runtime turn (automatic compaction within a run)
#[tokio::test]
async fn persistent_turn_keeps_its_deadline_across_a_tool_and_automatic_compaction() {
    use rho_sdk::provider::PersistentReasoningTurn;
    use std::time::SystemTime;

    struct Probe {
        provider: ScriptedProvider,
        server_limit: SystemTime,
        requests: Mutex<Vec<Option<SystemTime>>>,
    }
    impl ModelProvider for Probe {
        fn identity(&self) -> ModelIdentity {
            self.provider.identity()
        }
        fn send_turn<'a>(&'a self, request: ModelRequest<'a>) -> ProviderFuture<'a> {
            self.provider.send_turn(request)
        }
        fn send_turn_stream<'a>(
            &'a self,
            request: ModelRequest<'a>,
            context: ProviderTurnContext,
        ) -> ProviderFuture<'a> {
            self.requests.lock().unwrap().push(
                context
                    .options
                    .persistent_reasoning()
                    .map(|deadline| deadline.cutoff()),
            );
            if let Some(turn) = &context.persistent_reasoning {
                turn.shorten_to(self.server_limit);
            }
            self.provider.send_turn_stream(request, context)
        }
    }
    let provider = ScriptedProvider::new(
        ModelIdentity::new("openai", "openai-responses", "gpt-6.3-astra"),
        [
            ScriptedTurn::failed(
                rho_sdk::ProviderError::new(
                    rho_sdk::ProviderErrorKind::Interrupted,
                    "retry",
                    rho_sdk::Retryability::Retryable,
                )
                .with_retry_after(Duration::ZERO),
            ),
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
                ToolCall::new("call-1".into(), "expand_context".into(), json!({})),
            )])),
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
                "compact summary".into(),
            )])),
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
                "done".into(),
            )])),
        ],
    );
    let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(ScriptedTool::new(
        ToolSpec {
            name: "expand_context".into(),
            description: "return a large result".into(),
            input_schema: json!({"type": "object"}),
        },
        ScriptedToolOutcome::Success(ToolOutput::text("tool context ".repeat(500))),
    ))];
    let mut inventory = AppToolSet::disabled();
    inventory.add_bundle(StaticToolBundle::new(tools));
    let root = tempfile::tempdir().unwrap();
    let config = Config::with_test_model();
    let server_limit = SystemTime::now() + Duration::from_secs(3600);
    let probe = Arc::new(Probe {
        provider: provider.clone(),
        server_limit,
        requests: Mutex::default(),
    });
    let shared: Arc<dyn ModelProvider> = probe.clone();
    let sdk = agent_runtime(
        Arc::clone(&shared),
        &inventory,
        root.path(),
        CompactionConfig {
            auto_compact: true,
            levels: CompactionLevels::Own(CompactionPercents {
                threshold: 5,
                target: 1,
            }),
            summarizer: None,
        },
    );
    assert_eq!(sdk.diagnostics().compaction_trigger_tokens(), Some(50));
    let mut runtime = unattended_runtime_on(
        root.path(),
        &config,
        QuestionSupport::Unavailable,
        sdk,
        shared,
    )
    .await;
    let mut prompt = runtime.begin_prompt(&config).await.unwrap();
    let budget = PersistentReasoningTurn::start();
    let initial = budget.deadline().cutoff();
    prompt.set_reasoning_turn(Some(budget));
    runtime.begin_reasoning_turn(&prompt).unwrap();
    let input = UserInput::text("go");
    let turn = Turn {
        origin: None,
        display: input.clone(),
        model: input,
        calls: Vec::new(),
    };
    // Nothing reads the events, and the control sender stays open so the
    // turn has a host.
    let (events, _shown) = mpsc::unbounded_channel();
    let (_controls, control) = mpsc::unbounded_channel();

    let ended = timeout(
        TEST_BUDGET,
        runtime.run_turn(&prompt, turn, TurnIo { events, control }, &config),
    )
    .await
    .expect("the turn ends")
    .unwrap();

    let reply = match ended {
        TurnOutcome::Completed(outcome) => outcome.text().to_owned(),
        TurnOutcome::Cancelled => panic!("the turn was cancelled"),
    };
    let requests = provider.recorded_requests();
    assert_eq!(
        *probe.requests.lock().unwrap(),
        vec![Some(initial), Some(server_limit), None, Some(server_limit)]
    );
    let snapshot = runtime
        .storage
        .file()
        .unwrap()
        .snapshot_for_resume(probe.identity(), "resume".into())
        .unwrap();
    let mut built =
        super::super::test_support::built_on(&config, snapshot.session_id().clone(), probe.clone())
            .await;
    built.session = built
        .runtime
        .session(SessionOptions::from_snapshot(snapshot))
        .await
        .unwrap();
    let reopened = SessionRuntime::for_tests(
        built,
        super::super::SessionStorage::ephemeral(root.path().to_owned()),
        &config,
    );
    let resumed = reopened.reasoning_turn(/*fresh*/ None).unwrap().unwrap();
    assert_eq!(resumed.deadline().cutoff(), server_limit);
    assert_eq!(reopened.persistent_reasoning(), Some(false));
    assert!(reopened
        .reasoning_turn(Some(PersistentReasoningTurn::start()))
        .unwrap()
        .is_none());
    reopened.shutdown().await;

    // Plan approval starts another run on the same scope. A crash after
    // a subsequent shortening must not leave the previous cutoff usable.
    let active = runtime.activate_reasoning(&prompt).unwrap().unwrap();
    prompt
        .reasoning
        .as_ref()
        .unwrap()
        .shorten_to(SystemTime::UNIX_EPOCH);
    let interrupted = runtime
        .storage
        .file()
        .unwrap()
        .snapshot_for_resume(probe.identity(), "resume".into())
        .unwrap();
    use super::super::persistent::Continuation;
    assert!(matches!(
        Continuation::load(&interrupted),
        Continuation::Unavailable
    ));
    drop(active);
    let summary = requests[3]
        .messages
        .iter()
        .find_map(|message| match message {
            Message::CompactionSummary(summary) => Some(summary.trigger),
            _ => None,
        })
        .expect("compacted history carries a typed summary");
    assert_eq!(
        (reply, requests.len(), summary),
        (
            "done".to_owned(),
            4,
            Some(rho_sdk::CompactionTrigger::Automatic)
        )
    );
    drop(prompt);
    runtime.shutdown().await;
}

/// The SDK runtime the host builds for a root agent on `provider` with
/// `tools`, working in `root`.
fn agent_runtime(
    provider: Arc<dyn ModelProvider>,
    tools: &AppToolSet,
    root: &std::path::Path,
    compaction: CompactionConfig,
) -> Rho {
    build_runtime_with_max_steps(
        RuntimeBuildOptions {
            provider,
            tools,
            workspace: Workspace::new(root).unwrap(),
            workspace_policy: AppPolicy::for_mode(
                PermissionMode::Auto,
                Default::default(),
                /*search_path*/ None,
                /*channel*/ None,
            ),
            approval_session: None,
            system_prompt: SystemPrompt::None,
            reasoning: rho_sdk::ReasoningLevel::Off,
            service_tier: None,
            provider_max_retries: rho_sdk::DEFAULT_PROVIDER_MAX_RETRIES,
            compaction,
            context_window: Some(1_000),
            usage_purpose: "agent",
            usage_parent_session_id: None,
            usage_recording: Default::default(),
            hook_host_labels: rho_sdk::hooks::HookHostLabels::new(),
            hooks: None,
            diagnostics: crate::diagnostics::test_diagnostics("test", "test"),
            recall: None,
            next_prompt: Default::default(),
            model_requests: None,
        },
        /*max_steps*/ None,
    )
    .unwrap()
}

/// Compaction that never runs, so requests carry history as it was saved.
fn no_compaction() -> CompactionConfig {
    CompactionConfig {
        auto_compact: false,
        levels: CompactionLevels::Own(CompactionPercents {
            threshold: 80,
            target: 40,
        }),
        summarizer: None,
    }
}

/// Runs one prompt of `text` to completion on `runtime`.
async fn run_prompt(runtime: &mut SessionRuntime, config: &Config, text: &str) {
    let prompt = runtime.begin_prompt(config).await.unwrap();
    let input = UserInput::text(text);
    let turn = Turn {
        origin: None,
        display: input.clone(),
        model: input,
        calls: Vec::new(),
    };
    let (events, _shown) = mpsc::unbounded_channel();
    let (_controls, control) = mpsc::unbounded_channel();
    let ended = timeout(
        TEST_BUDGET,
        runtime.run_turn(&prompt, turn, TurnIo { events, control }, config),
    )
    .await
    .expect("the turn ends")
    .unwrap();
    assert!(matches!(ended, TurnOutcome::Completed(_)), "{ended:?}");
}

// Covers: a trigger's run or news of a pull request staying in its file though
// the session was saved with it, so that a Rho killed later in the turn tells
// it again
// Owner: session runtime turn (saves that settle what the turn read)
#[tokio::test]
async fn a_saved_step_takes_what_the_turn_read_from_its_files() {
    let provider: Arc<dyn ModelProvider> = Arc::new(ScriptedProvider::new(
        ModelIdentity::new("test", "test", "triggers"),
        [ScriptedTurn::completed(ModelResponse::Assistant(vec![
            ContentBlock::Text("looked".into()),
        ]))],
    ));
    let root = tempfile::tempdir().unwrap();
    let config = Config::with_test_model();
    let tools = AppToolSet::disabled();
    let sdk = agent_runtime(Arc::clone(&provider), &tools, root.path(), no_compaction());
    let mut runtime = unattended_runtime_on(
        root.path(),
        &config,
        QuestionSupport::Unavailable,
        sdk,
        provider,
    )
    .await;
    let session = SessionId::new(runtime.session_id().to_string());
    let triggers = triggers_in(root.path());
    runtime
        .built
        .tools
        .set_triggers_for_tests(triggers.inbox(session.clone()));
    let target = TriggerTarget::Session {
        session: session.clone(),
    };
    let trigger = Trigger::new("ci", "Look at the build.", target);
    triggers.save(trigger, By::Person).await.unwrap();
    triggers.run("ci", /*text*/ None).await.unwrap();
    let forge = ScriptedForge::new();
    let pull_requests = PullRequests::open(root.path(), forge.clone());
    let inbox = pull_requests.inbox(runtime.session_id(), root.path());
    forge.set_open("acme/widgets#12", &["ci"], &[]);
    inbox.watch("acme/widgets#12", /*now*/ 1).await.unwrap();
    forge.set_open("acme/widgets#12", &[], &["ci"]);
    pull_requests.tick(/*now*/ 60_001).await;
    runtime.built.tools.set_awaited_for_tests(inbox);
    let id = runtime.session_id().clone();
    let wait = || {
        pull_requests.all_saved();
        let runs = triggers_in(root.path()).inbox(session.clone()).has_runs();
        let restarted = PullRequests::open(root.path(), ScriptedForge::new());
        (runs, restarted.has_news(&id))
    };
    assert_eq!(wait(), (true, true));

    // Its host, which tells the triggers as a turn ends, is not here.
    run_prompt(&mut runtime, &config, "hello").await;

    assert_eq!(wait(), (false, false));
    runtime.shutdown().await;
}

/// The exact bytes `prefix` would send as messages.
fn request_bytes(prefix: &SessionRequestPrefix) -> String {
    serde_json::to_string(prefix.as_request(CancellationToken::new()).messages).unwrap()
}

// Covers: a provider request stamps each user message with only when it was
// sent, and sends the reply before it, thinking included, exactly as the model
// wrote it; a session resumed from its file
// sends the same bytes as before, so the prompt cache survives a reload.
// Owner: session runtime turn (message timestamps)
#[tokio::test]
async fn requests_carry_saved_message_times_across_resume() {
    let identity = ModelIdentity::new("test", "test", "timestamps");
    let thinking = json!({"type": "thinking", "thinking": "weighing it", "signature": "sig"});
    let provider = ScriptedProvider::new(
        identity.clone(),
        [
            ScriptedTurn::streaming(
                vec![ModelEvent::ProviderContext {
                    kind: "anthropic_content_block".into(),
                    position: Some(0),
                    data: thinking.clone(),
                    replay: ReplayScope::ExactModel,
                }],
                ModelResponse::Assistant(vec![ContentBlock::Text("first answer".into())]),
            ),
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
                "second answer".into(),
            )])),
        ],
    );
    let root = tempfile::tempdir().unwrap();
    let config = Config::with_test_model();
    let shared: Arc<dyn ModelProvider> = Arc::new(provider.clone());
    let tools = AppToolSet::disabled();
    let sdk = agent_runtime(Arc::clone(&shared), &tools, root.path(), no_compaction());
    let mut runtime = unattended_runtime_on(
        root.path(),
        &config,
        QuestionSupport::Unavailable,
        sdk,
        Arc::clone(&shared),
    )
    .await;

    // Every stamp is one of these, a minute apart at most.
    let before = MessageTime::now();
    run_prompt(&mut runtime, &config, "hello").await;
    run_prompt(&mut runtime, &config, "again").await;
    let window = [before, MessageTime::now()];

    let requests = provider.recorded_requests();
    let sent = &requests[1].messages;
    assert_eq!(
        sent,
        &vec![
            stamped_user(sent, &window, "hello"),
            answer_as_written(&identity, &thinking),
            stamped_user(sent, &window, "again"),
        ]
    );

    let live = runtime.built.session.request_prefix().unwrap();
    let stored = runtime.storage.file().expect("the session is saved");
    let snapshot = stored
        .snapshot_for_resume(identity, "resume".into())
        .unwrap();
    let resumed = agent_runtime(shared, &tools, root.path(), no_compaction())
        .session(SessionOptions::from_snapshot(snapshot))
        .await
        .unwrap();
    assert_eq!(
        request_bytes(&resumed.request_prefix().unwrap()),
        request_bytes(&live)
    );
    runtime.shutdown().await;
}

/// The first answer as the model wrote it, thinking included.
fn answer_as_written(identity: &ModelIdentity, thinking: &serde_json::Value) -> Message {
    Message::assistant(AssistantMessage {
        content: vec![ContentBlock::Text("first answer".into())],
        provenance: Some(identity.clone()),
        reasoning_summary: None,
        provider_context: vec![ProviderContextBlock {
            identity: identity.clone(),
            kind: "anthropic_content_block".into(),
            position: Some(0),
            data: thinking.clone(),
            replay: ReplayScope::ExactModel,
        }],
    })
}

/// The user message `text` in `sent`, stamped with only the time it was
/// sent, at either end of `window`.
fn stamped_user(sent: &[Message], window: &[MessageTime; 2], text: &str) -> Message {
    window
        .iter()
        .map(|time| Message::user_text(format!("{time}\n{text}")))
        .find(|message| sent.contains(message))
        .unwrap_or_else(|| panic!("no stamped {text:?} in {sent:#?}"))
}

/// A provider whose first turn streams `partial`, then holds until its run is
/// cancelled; later turns answer `done`. Records every request's messages.
#[derive(Default)]
struct CutOffFirstReply {
    streamed: Notify,
    calls: AtomicUsize,
    requests: Mutex<Vec<Vec<Message>>>,
}

impl ModelProvider for CutOffFirstReply {
    fn identity(&self) -> ModelIdentity {
        ModelIdentity::new("test", "test", "cut-off")
    }

    fn send_turn<'a>(&'a self, _request: ModelRequest<'a>) -> ProviderFuture<'a> {
        Box::pin(async {
            Ok(ModelResponse::Assistant(vec![ContentBlock::Text(
                "done".into(),
            )]))
        })
    }

    fn send_turn_stream<'a>(
        &'a self,
        request: ModelRequest<'a>,
        context: ProviderTurnContext,
    ) -> ProviderFuture<'a> {
        Box::pin(async move {
            self.requests
                .lock()
                .unwrap()
                .push(request.messages.to_vec());
            if self.calls.fetch_add(1, Ordering::AcqRel) > 0 {
                return self.send_turn(request).await;
            }
            context
                .events
                .send(ModelEvent::OutputDelta("partial".into()))
                .await?;
            self.streamed.notify_one();
            request.cancellation.cancelled().await;
            Err(rho_sdk::ProviderError::interrupted("cancelled"))
        })
    }
}

// Covers: a reply cut off by an interrupt goes back to the provider as the
// model wrote it, and the next user message's stamp carries only when that
// message was sent.
// Owner: session runtime turn (message timestamps)
#[tokio::test]
async fn the_stamp_after_an_interrupted_reply_is_only_its_own_time() {
    let provider = Arc::new(CutOffFirstReply::default());
    let root = tempfile::tempdir().unwrap();
    let config = Config::with_test_model();
    let shared: Arc<dyn ModelProvider> = provider.clone();
    let sdk = agent_runtime(
        Arc::clone(&shared),
        &AppToolSet::disabled(),
        root.path(),
        no_compaction(),
    );
    let mut runtime = unattended_runtime_on(
        root.path(),
        &config,
        QuestionSupport::Unavailable,
        sdk,
        shared,
    )
    .await;
    let handle = runtime.handle();

    let before = MessageTime::now();
    let prompt = runtime.begin_prompt(&config).await.unwrap();
    let input = UserInput::text("hello");
    let turn = Turn {
        origin: None,
        display: input.clone(),
        model: input,
        calls: Vec::new(),
    };
    let (events, _shown) = mpsc::unbounded_channel();
    let (_controls, control) = mpsc::unbounded_channel();
    let interrupt = async {
        provider.streamed.notified().await;
        handle.cancel();
    };
    let (ended, ()) = timeout(TEST_BUDGET, async {
        tokio::join!(
            runtime.run_turn(&prompt, turn, TurnIo { events, control }, &config),
            interrupt
        )
    })
    .await
    .expect("the turn ends");
    assert!(
        matches!(ended, Ok(TurnOutcome::Cancelled)),
        "{:?}",
        ended.map(|_| ())
    );
    drop(prompt);
    run_prompt(&mut runtime, &config, "next").await;
    let window = [before, MessageTime::now()];

    let sent = provider.requests.lock().unwrap()[1].clone();
    let Message::AbortedAssistant(cut_off) = &sent[1] else {
        panic!("no cut-off reply in {sent:#?}");
    };
    assert_eq!(
        (
            sent[0].clone(),
            cut_off.content.clone(),
            sent[2].clone(),
            sent.len()
        ),
        (
            stamped_user(&sent, &window, "hello"),
            vec![ContentBlock::Text("partial".into())],
            stamped_user(&sent, &window, "next"),
            3
        )
    );
    runtime.shutdown().await;
}

/// A runtime whose model calls a tool that waits for a cancel, then answers
/// the next prompt.
async fn waiting_runtime(root: &std::path::Path, config: &Config) -> SessionRuntime {
    let provider = ScriptedProvider::new(
        ModelIdentity::new("test", "test", "turn-ends"),
        [
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
                ToolCall::new("call-1".into(), "wait".into(), json!({})),
            )])),
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
                "done".into(),
            )])),
        ],
    );
    let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(ScriptedTool::new(
        ToolSpec {
            name: "wait".into(),
            description: "wait until cancelled".into(),
            input_schema: json!({"type": "object"}),
        },
        ScriptedToolOutcome::WaitForCancellation,
    ))];
    let mut inventory = AppToolSet::disabled();
    inventory.add_bundle(StaticToolBundle::new(tools));
    let shared: Arc<dyn ModelProvider> = Arc::new(provider);
    let sdk = agent_runtime(Arc::clone(&shared), &inventory, root, no_compaction());
    unattended_runtime_on(root, config, QuestionSupport::Unavailable, sdk, shared).await
}

// Covers: each turn's final save records how the turn ended, on the rows
// it holds, so a replay can tell a call a cancel interrupted from a failed
// one: the interrupted call's result, which the cancel's save holds,
// carries the cancel; rows saved before a turn ends, as prompts and a
// step's reply are, carry none, and an answered turn's end is on the save
// that settled it.
// Owner: session runtime turn (turn ends)
#[tokio::test]
async fn a_turns_final_save_records_how_the_turn_ended() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::with_test_model();
    let mut runtime = waiting_runtime(root.path(), &config).await;
    let handle = runtime.handle();

    let prompt = runtime.begin_prompt(&config).await.unwrap();
    let input = UserInput::text("go");
    let turn = Turn {
        origin: None,
        display: input.clone(),
        model: input,
        calls: Vec::new(),
    };
    let (events, mut shown) = mpsc::unbounded_channel();
    let (_controls, control) = mpsc::unbounded_channel();
    let interrupt = async {
        while let Some(event) = shown.recv().await {
            if matches!(
                event,
                SessionEvent::Run(rho_sdk::RunEvent::ToolStarted { .. })
            ) {
                handle.cancel();
                break;
            }
        }
    };
    let (ended, ()) = timeout(TEST_BUDGET, async {
        tokio::join!(
            runtime.run_turn(&prompt, turn, TurnIo { events, control }, &config),
            interrupt
        )
    })
    .await
    .expect("the turn ends");
    assert!(
        matches!(ended, Ok(TurnOutcome::Cancelled)),
        "{:?}",
        ended.map(|_| ())
    );
    drop(prompt);
    run_prompt(&mut runtime, &config, "next").await;

    let stored = runtime.storage.file().expect("the session is saved");
    let rows: Vec<_> = stored
        .active_display_history()
        .unwrap()
        .iter()
        .map(|row| (row_kind(&row.message), row.turn_end))
        .collect();
    let settled = stored
        .with_session_tree(|tree| {
            Ok(tree
                .active_leaf_id()
                .and_then(|leaf| tree.node(leaf))
                .and_then(RestoredNode::turn_end))
        })
        .unwrap();
    assert_eq!(
        (rows, settled),
        (
            vec![
                ("user", None),
                ("assistant", None),
                ("interrupted", Some(TurnEnd::Cancelled)),
                ("user", None),
                ("assistant", None),
            ],
            Some(TurnEnd::Completed)
        )
    );
    runtime.shutdown().await;
}

// Covers: what a turn saved before the daemon died in it says that no end
// came, so a reopen shows the turn as stopped rather than finished.
// Owner: session runtime turn (turn ends)
#[tokio::test]
async fn a_turn_its_host_died_in_loads_as_stopped() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::with_test_model();
    let mut runtime = waiting_runtime(root.path(), &config).await;
    let prompt = runtime.begin_prompt(&config).await.unwrap();
    let input = UserInput::text("go");
    let turn = Turn {
        origin: None,
        display: input.clone(),
        model: input,
        calls: Vec::new(),
    };
    let (events, mut shown) = mpsc::unbounded_channel();
    let (_controls, control) = mpsc::unbounded_channel();
    let tool_started = async {
        while let Some(event) = shown.recv().await {
            if matches!(
                event,
                SessionEvent::Run(rho_sdk::RunEvent::ToolStarted { .. })
            ) {
                break;
            }
        }
    };
    timeout(TEST_BUDGET, async {
        tokio::select! {
            ended = runtime.run_turn(&prompt, turn, TurnIo { events, control }, &config) => {
                panic!("the turn ended: {:?}", ended.map(|_| ()))
            }
            // Drops the turn where it is.
            () = tool_started => {}
        }
    })
    .await
    .expect("the tool starts");

    let ends: Vec<_> = runtime
        .storage
        .file()
        .expect("the session is saved")
        .active_display_history()
        .unwrap()
        .into_iter()
        .filter_map(|row| row.settled)
        .collect();
    assert_eq!(ends, vec![TurnEnd::Cancelled.into()]);
}

// Covers: a failed turn's reason is saved as its clients were told it live,
// but with the session's secrets masked, as the file outlives them.
// Owner: session runtime turn (turn ends)
#[tokio::test]
async fn a_failed_turn_saves_its_reason_without_the_sessions_secrets() {
    use crate::{
        session_environment::{Ambient, SessionEnvironment},
        session_secrets::EnvName,
    };

    let provider = ScriptedProvider::new(
        ModelIdentity::new("test", "test", "turn-fails"),
        [ScriptedTurn::failed(rho_sdk::ProviderError::new(
            rho_sdk::ProviderErrorKind::Unavailable,
            "refused given-value",
            rho_sdk::Retryability::Permanent,
        ))],
    );
    let root = tempfile::tempdir().unwrap();
    let config = Config::with_test_model();
    let shared: Arc<dyn ModelProvider> = Arc::new(provider);
    let tools = AppToolSet::disabled();
    let sdk = agent_runtime(Arc::clone(&shared), &tools, root.path(), no_compaction());
    let mut runtime = unattended_runtime_on(
        root.path(),
        &config,
        QuestionSupport::Unavailable,
        sdk,
        shared,
    )
    .await;
    let environment = SessionEnvironment::new(Ambient::client(&[]));
    runtime.build.host.environment = environment.clone();
    environment
        .give_secret(
            EnvName::parse("K").unwrap(),
            zeroize::Zeroizing::new("given-value".to_owned()),
            environment.secrets_view().turn(),
        )
        .unwrap();

    let prompt = runtime.begin_prompt(&config).await.unwrap();
    let input = UserInput::text("go");
    let turn = Turn {
        origin: None,
        display: input.clone(),
        model: input,
        calls: Vec::new(),
    };
    let (events, _shown) = mpsc::unbounded_channel();
    let (_controls, control) = mpsc::unbounded_channel();
    let failed = timeout(
        TEST_BUDGET,
        runtime.run_turn(&prompt, turn, TurnIo { events, control }, &config),
    )
    .await
    .expect("the turn ends")
    .expect_err("the provider refuses");
    let model = crate::app::session_runtime::model_scoped_config(&runtime.current_model(), &config);
    let live = crate::app::session_runtime::turn_error(&failed, &model);
    assert!(live.message.contains("given-value"), "{}", live.message);

    let saved = runtime
        .storage
        .file()
        .expect("the session is saved")
        .active_display_history()
        .unwrap()
        .into_iter()
        .find_map(|row| row.settled)
        .and_then(|settled| settled.failure);
    assert_eq!(
        saved,
        Some(rho_protocol::TurnError {
            kind: live.kind,
            message: live.message.replace("given-value", "[secret K]"),
        })
    );
    drop(prompt);
    runtime.shutdown().await;
}

fn row_kind(message: &Message) -> &'static str {
    match message {
        Message::User(_) => "user",
        Message::Assistant(_) | Message::EnrichedAssistant(_) => "assistant",
        Message::ToolResult(result) if result.is_interrupted() => "interrupted",
        _ => "other",
    }
}

// Covers: the session whose host asks for secrets ends them with its turn,
// while a turn whose host asks for none, as a delegated agent's that shares
// the asker's environment, leaves them for the turn that asked.
// Owner: session runtime turn (session secrets' lifetime)
#[tokio::test]
async fn only_the_asking_sessions_turn_ends_its_secrets() {
    use crate::{
        session_environment::{Ambient, SessionEnvironment},
        session_secrets::EnvName,
        tools::request_secret::SessionSecretAsks,
    };
    let variables = |pairs: &[(&str, &str)]| rho_sdk::ProcessEnvironment::Explicit {
        variables: pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
    };
    for (asks, after) in [
        (SessionSecretAsks::Available, variables(&[])),
        (
            SessionSecretAsks::Unavailable,
            variables(&[("K", "given-value")]),
        ),
    ] {
        let provider = ScriptedProvider::new(
            ModelIdentity::new("test", "test", "secrets"),
            [ScriptedTurn::completed(ModelResponse::Assistant(vec![
                ContentBlock::Text("done".into()),
            ]))],
        );
        let root = tempfile::tempdir().unwrap();
        let config = Config::with_test_model();
        let shared: Arc<dyn ModelProvider> = Arc::new(provider);
        let tools = AppToolSet::disabled();
        let sdk = agent_runtime(Arc::clone(&shared), &tools, root.path(), no_compaction());
        let mut runtime = unattended_runtime_on(
            root.path(),
            &config,
            QuestionSupport::Unavailable,
            sdk,
            shared,
        )
        .await;
        let environment = SessionEnvironment::new(Ambient::client(&[]));
        runtime.build.host.environment = environment.clone();
        runtime.build.host.session_secret_asks = asks;
        environment
            .give_secret(
                EnvName::parse("K").unwrap(),
                zeroize::Zeroizing::new("given-value".to_owned()),
                environment.secrets_view().turn(),
            )
            .unwrap();

        run_prompt(&mut runtime, &config, "hello").await;

        assert_eq!(environment.process().current(), after, "{asks:?}");
        runtime.shutdown().await;
    }
}
