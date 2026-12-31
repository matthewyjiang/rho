use std::{path::Path, sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use rho_protocol::{AgentRuntime as WireRuntime, HandoffSide};
use rho_sdk::{
    model::{ContentBlock, Message, ModelIdentity, ModelResponse},
    provider::{ModelProvider, ScriptedProvider, ScriptedTurn},
    RunEvent, SessionOptions, SystemPrompt, UserInput, Workspace,
};
use tokio::{sync::mpsc, time::timeout};

use crate::{
    agent::{AgentCapabilities, AgentCatalog, ToolCapability},
    app::{
        active_prompt::ActivePrompt,
        agent_binding::{AgentBinder, AgentInvocation, AgentRole, BoundAgent},
    },
};
use crate::{
    app::{
        policy::AppPolicy,
        runtime_builder::{build_runtime_with_max_steps, RuntimeBuildOptions},
        session_assembly::{BuiltSession, ProviderCredentials},
        session_runtime::{
            test_support::test_build, SessionEvent, SessionRole, SessionRuntime, SessionStorage,
            Turn, TurnIo, TurnOutcome,
        },
    },
    compaction::CompactionConfig,
    config::{CompactionLevels, CompactionPercents, Config},
    diagnostics::RuntimeDiagnostics,
    model_identity::PromptModel,
    prompt::{self, ModelPromptTemplate},
    session::{
        tree::{HandoffAgent, NodeId},
        SavedAgent, SavedRoot, Session as StoredSession, SessionOrigin,
    },
    session_environment::SessionEnvironment,
    tools::{
        advisor::AdvisorSessionStore,
        sdk_registry::{AppToolSet, ToolSetOptions},
    },
    workspace::{ProjectTrust, ProjectTrusts},
};
use rho_bot::test_support::{Fake, CHANNEL};
use rho_other_agents::prompt_policy::PromptPolicy;

/// Bounds each wait on an explicit signal; never the way a test syncs.
const TEST_BUDGET: Duration = Duration::from_secs(5);

const AGENT: &str = "tester";

/// Writes the project's definition of [`AGENT`], `extra` in its front matter.
fn define(root: &Path, extra: &str, text: &str) {
    let agents = root.join(".agents/agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join(format!("{AGENT}.md")),
        format!("---\ndescription: test agent\n{extra}---\n{text}\n"),
    )
    .unwrap();
}

fn defined(root: &Path) -> crate::agent::AgentDefinition {
    AgentCatalog::discover_with_home(root, /*home*/ None)
        .unwrap()
        .find(AGENT)
        .unwrap()
        .definition
        .clone()
}

fn bound(root: &Path, role: AgentRole, config: &Config) -> BoundAgent {
    AgentBinder::bind(
        Arc::new(defined(root)),
        AgentInvocation {
            role,
            available_tools: AgentCapabilities::all_host_tools(),
        },
        config,
    )
    .unwrap()
}

fn says(text: &str) -> ScriptedTurn {
    ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
        text.into(),
    )]))
}

fn scripted(model: &str, turns: impl IntoIterator<Item = ScriptedTurn>) -> ScriptedProvider {
    ScriptedProvider::new(ModelIdentity::new("test", "test", model), turns)
}

fn config() -> Config {
    Config::with_model("test", "model", "none")
}

fn template(root: &Path) -> ModelPromptTemplate {
    let running = PromptModel::from_sdk_identity(&scripted("model", []).identity());
    prompt::system_prompt_template_with_home_and_models(
        &[],
        root,
        /*home*/ None,
        prompt::PromptModels {
            running: &running,
            advisor: None,
        },
    )
}

/// How a test's session differs from a lead's: the daemon's, run at its
/// root by [`AGENT`], saved with the instructions it was created with.
struct Shape {
    role: AgentRole,
    origin: SessionOrigin,
    header_keeps_instructions: bool,
    /// Whether its file holds the exchange, as a new fork's does not.
    saved: bool,
    compaction: CompactionConfig,
}

impl Default for Shape {
    fn default() -> Self {
        Self {
            role: AgentRole::DaemonRoot,
            origin: SessionOrigin::Daemon,
            header_keeps_instructions: true,
            saved: true,
            compaction: CompactionConfig {
                auto_compact: false,
                ..CompactionConfig::default()
            },
        }
    }
}

/// A session in `root` as [`AGENT`] is defined there, on `provider`, saved
/// after one exchange, its AGENTS.md and project agents loaded.
async fn session(root: &Path, provider: &ScriptedProvider, shape: Shape) -> SessionRuntime {
    let config = config();
    let agent = bound(root, shape.role, &config);
    let provider: Arc<dyn ModelProvider> = Arc::new(provider.clone());
    let diagnostics = RuntimeDiagnostics::new(&config, crate::usage::Ledger::Disabled);
    let tools = AppToolSet::new(
        crate::tools::sdk_registry::test_host(),
        &config,
        diagnostics.clone(),
        ToolSetOptions::new(AgentCapabilities::new([ToolCapability::Advisor].into()))
            .advisor(AdvisorSessionStore::new()),
    );
    let (prompt, prompt_template) = match agent.prompt() {
        PromptPolicy::Extend(text) => {
            let mut template = template(root);
            template.append_agent_instructions(text);
            // A header without them has a reopen read them to the prompt's end.
            if shape.header_keeps_instructions {
                template.append_retained("\n\nafter the agent's");
            }
            let running = PromptModel::from_sdk_identity(&provider.identity());
            let prompt = ActivePrompt::from_prepared(template.build(&running).unwrap());
            (prompt, Some(template))
        }
        PromptPolicy::Replace(text) => (
            super::untemplated_prompt(Some(text), /*host*/ None, /*suffix*/ None),
            None,
        ),
    };
    let next_prompt = crate::app::next_system_prompt::NextSystemPrompt::default();
    let sdk = build_runtime_with_max_steps(
        RuntimeBuildOptions {
            provider: Arc::clone(&provider),
            tools: &tools,
            workspace: Workspace::new(root).unwrap(),
            workspace_policy: AppPolicy::for_mode(
                config.permission_mode,
                Default::default(),
                /*search_path*/ None,
                /*channel*/ None,
            ),
            approval_session: None,
            system_prompt: prompt.system.clone(),
            reasoning: rho_sdk::ReasoningLevel::Off,
            service_tier: None,
            provider_max_retries: 0,
            compaction: shape.compaction,
            context_window: Some(100_000),
            usage_purpose: "agent",
            usage_parent_session_id: None,
            usage_recording: Default::default(),
            hook_host_labels: rho_sdk::hooks::HookHostLabels::new(),
            hooks: None,
            diagnostics: diagnostics.clone(),
            recall: None,
            next_prompt: next_prompt.clone(),
            model_requests: None,
        },
        /*max_steps*/ None,
    )
    .unwrap();
    let saved = if shape.header_keeps_instructions {
        agent.saved()
    } else {
        SavedAgent {
            prompt: None,
            ..agent.saved()
        }
    };
    let stored = StoredSession::create_in_root_as(root, root, &saved, shape.origin).unwrap();
    let id = rho_sdk::SessionId::from_string(stored.id()).unwrap();
    let live = sdk.session(SessionOptions::new().id(id)).await.unwrap();
    for message in [
        Message::user_text("do the task"),
        Message::assistant_text("done the first part"),
    ] {
        live.append_message(message).unwrap();
    }
    tools.advisor().unwrap().bind_session(live.clone());
    prompt.install(&diagnostics, tools.advisor());
    let mut build = test_build(&config, root);
    build.launch.agent = agent;
    build.run.role = SessionRole::Daemon;
    build.host.environment = SessionEnvironment::for_reading(ProjectTrusts {
        agents: ProjectTrust::Trusted,
        ..ProjectTrusts::UNTRUSTED
    });
    let built = BuiltSession {
        runtime: sdk,
        session: live,
        provider,
        tools,
        hooks: None,
        approval_receiver: None,
        prompt_template,
        prompt,
        next_prompt,
        diagnostics,
        tool_sources: None,
        provider_credentials: ProviderCredentials::Found,
    };
    let mut runtime =
        SessionRuntime::for_tests_with(build, built, SessionStorage::saved(stored), &config);
    if shape.saved {
        runtime.save_state().unwrap();
    }
    runtime
}

fn system_prompt(messages: &[Message]) -> String {
    match messages.first() {
        Some(Message::System(text)) => text.clone(),
        other => panic!("no system prompt: {other:?}"),
    }
}

/// The agent's instructions a prompt holds, as [`session`] lays it out.
fn instructions_in(system: &str) -> String {
    let text = prompt::agent_instructions::of(system, &["after the agent's"]);
    text.unwrap_or("none").trim().to_owned()
}

/// Which instructions a session runs on, wherever it keeps or shows them.
#[derive(Debug, PartialEq)]
struct RunsOn {
    conversation: String,
    advisor: String,
    agent: PromptPolicy,
    /// What its file reopens it, or a fork of it, with.
    reopened: PromptPolicy,
    /// Whether its sources still account for every byte of its prompt.
    accounted: bool,
}

fn runs_on(runtime: &SessionRuntime) -> RunsOn {
    let prompt = system_prompt(&runtime.built.session.history());
    let stored = runtime.storage.file().unwrap();
    let Some(SavedRoot::Own(saved)) = stored.root_agent().unwrap() else {
        panic!("the session's own agent");
    };
    let read = || stored.stored_system_prompt();
    let reopened = crate::app::agent_reopen::reopened(
        &saved,
        &defined(runtime.cwd()),
        crate::app::agent_reopen::Instructions::Rendered(&read),
    )
    .unwrap();
    let sources = runtime.built.diagnostics.prompt_sources();
    RunsOn {
        conversation: instructions_in(&prompt),
        advisor: instructions_in(
            &runtime
                .built
                .tools
                .advisor()
                .unwrap()
                .system_prompt()
                .unwrap(),
        ),
        agent: runtime.agent.prompt().clone(),
        reopened: reopened.prompt,
        accounted: sources.iter().map(|source| source.bytes).sum::<usize>() == prompt.len(),
    }
}

/// A session wholly on `text`.
fn all_on(text: &str) -> RunsOn {
    let policy = PromptPolicy::Extend(text.into());
    RunsOn {
        conversation: text.into(),
        advisor: text.into(),
        agent: policy.clone(),
        reopened: policy,
        accounted: true,
    }
}

async fn compact(runtime: &mut SessionRuntime) -> anyhow::Result<bool> {
    let prompt = runtime.begin_change();
    let saved = runtime.compact(&prompt, /*instructions*/ None).await?;
    Ok(saved.expect("nothing cancels it").instructions_updated)
}

fn leaf(runtime: &SessionRuntime) -> NodeId {
    let stored = runtime.storage.file().unwrap();
    stored.active_checkpoint_target().unwrap().unwrap().0
}

/// What a test does to a session whose agent changed.
#[derive(Clone, Copy, Debug)]
enum Compacts {
    Command,
    CommandOnNewFork,
    CommandFails,
    Handoff,
    HandoffToClaudeCode,
    Turn,
}

// Covers: every way a session compacts moves all it runs on, saves and shows
// to its agent's text as it is now, while the request that writes the
// summary still sends the prompt it ran on; a compaction that fails, or that
// hands the conversation to another runtime's agent, moves nothing. Mid-turn,
// the line follows the compaction, before the reply on the new text.
// Owner: session runtime (instructions).
#[tokio::test]
async fn a_compaction_moves_a_session_to_its_agents_current_instructions() {
    for (compacts, expected) in [
        (Compacts::Command, "new"),
        (Compacts::CommandOnNewFork, "new"),
        (Compacts::CommandFails, "old"),
        (Compacts::Handoff, "new"),
        (Compacts::HandoffToClaudeCode, "old"),
        (Compacts::Turn, "new"),
    ] {
        let root = tempfile::tempdir().unwrap();
        define(root.path(), "", "old");
        let provider = match compacts {
            Compacts::CommandFails => scripted("model", []),
            _ => scripted("model", [says("summary"), says("reply")]),
        };
        let shape = Shape {
            compaction: CompactionConfig {
                auto_compact: matches!(compacts, Compacts::Turn),
                levels: CompactionLevels::Own(CompactionPercents {
                    threshold: 1,
                    target: 0,
                }),
                summarizer: None,
            },
            saved: !matches!(compacts, Compacts::CommandOnNewFork),
            ..Shape::default()
        };
        let mut runtime = session(root.path(), &provider, shape).await;
        let before = runs_on(&runtime);
        define(root.path(), "", "new");

        let config = config();
        let shown = match compacts {
            Compacts::Command | Compacts::CommandOnNewFork => compact(&mut runtime).await.unwrap(),
            Compacts::CommandFails => {
                assert!(compact(&mut runtime).await.is_err());
                false
            }
            Compacts::Handoff | Compacts::HandoffToClaudeCode => {
                let planned = match compacts {
                    Compacts::Handoff => runtime.restart_handoff(None, &config).await,
                    _ => {
                        let claude = HandoffSide::new(WireRuntime::ClaudeCli, /*model*/ None);
                        let agent = HandoffAgent::Sessions;
                        runtime.runtime_handoff(claude, agent, &config).await
                    }
                };
                let planned = planned.unwrap().expect("a reply to hand off");
                let prompt = runtime.begin_change();
                let saved = runtime.hand_off(&prompt, planned, &config).await.unwrap();
                saved.unwrap().instructions_updated
            }
            Compacts::Turn => shown_right_after_compaction(turn(&mut runtime).await),
        };

        assert_eq!(
            (before, runs_on(&runtime), shown),
            (all_on("old"), all_on(expected), expected == "new"),
            "{compacts:?}"
        );
        let sent: Vec<_> = provider
            .recorded_requests()
            .iter()
            .map(|request| instructions_in(&system_prompt(&request.messages)))
            .collect();
        let requests: &[&str] = match compacts {
            Compacts::Turn => &["old", "new"],
            // The second try sends the conversation as a transcript.
            Compacts::CommandFails => &["old", "none"],
            _ => &["old"],
        };
        assert_eq!(sent, requests, "{compacts:?}");
        runtime.shutdown().await;
    }
}

/// Runs a turn to its end and returns what it reported.
async fn turn(runtime: &mut SessionRuntime) -> Vec<SessionEvent> {
    let config = config();
    let prompt = runtime.begin_prompt(&config).await.unwrap();
    let input = UserInput::text("go on");
    let turn = Turn {
        origin: None,
        about: None,
        display: input.clone(),
        model: input,
        calls: Vec::new(),
    };
    let (events, mut shown) = mpsc::unbounded_channel();
    let (_controls, control) = mpsc::unbounded_channel();
    let ended = timeout(
        TEST_BUDGET,
        runtime.run_turn(&prompt, turn, TurnIo { events, control }, &config),
    )
    .await
    .expect("the turn ends")
    .unwrap();
    assert!(matches!(ended, TurnOutcome::Completed(_)), "{ended:?}");
    std::iter::from_fn(|| shown.try_recv().ok()).collect()
}

/// Whether the line follows the turn's compaction at once.
fn shown_right_after_compaction(events: Vec<SessionEvent>) -> bool {
    let compacted = events
        .iter()
        .position(|event| {
            matches!(
                event,
                SessionEvent::Run(RunEvent::CompactionCompleted { .. })
            )
        })
        .expect("the turn compacts");
    matches!(events.get(compacted + 1), Some(SessionEvent::Notice { .. }))
}

/// Why a session keeps its text though its agent's changed.
#[derive(Clone, Copy, Debug)]
enum Keeps {
    AgentGone,
    AgentInvalid,
    AgentUntrusted,
    AgentOnClaudeCode,
    WorkflowNode,
    /// A subagent's session, opened later by the daemon.
    SubagentsOwn,
    /// Rebound with `/agent:`, even to the agent it launched as.
    Rebound,
}

// Covers: a session whose agent has no text for it to take, or whose agent
// is not its own to follow, compacts all the same and keeps its text.
// Owner: session runtime (instructions).
#[tokio::test]
async fn a_session_without_current_instructions_of_its_own_compacts_on_the_old() {
    for keeps in [
        Keeps::AgentGone,
        Keeps::AgentInvalid,
        Keeps::AgentUntrusted,
        Keeps::AgentOnClaudeCode,
        Keeps::WorkflowNode,
        Keeps::SubagentsOwn,
        Keeps::Rebound,
    ] {
        let root = tempfile::tempdir().unwrap();
        define(root.path(), "", "old");
        let shape = match keeps {
            Keeps::WorkflowNode => Shape {
                role: AgentRole::Workflow,
                ..Shape::default()
            },
            Keeps::SubagentsOwn => Shape {
                origin: SessionOrigin::Subagent,
                ..Shape::default()
            },
            _ => Shape::default(),
        };
        let provider = scripted("model", [says("summary")]);
        let mut runtime = session(root.path(), &provider, shape).await;
        let before = system_prompt(&runtime.built.session.history());
        define(root.path(), "", "new");
        match keeps {
            Keeps::AgentGone => {
                let file = root.path().join(format!(".agents/agents/{AGENT}.md"));
                std::fs::remove_file(file).unwrap();
            }
            Keeps::AgentInvalid => define(root.path(), "no-such-field: true\n", "new"),
            Keeps::AgentUntrusted => {
                runtime.build.host.environment =
                    SessionEnvironment::for_reading(ProjectTrusts::UNTRUSTED);
            }
            Keeps::AgentOnClaudeCode => define(root.path(), "runtime: claude-cli\n", "new"),
            Keeps::Rebound => {
                let config = config();
                define(root.path(), "", "old");
                runtime.agent = bound(root.path(), AgentRole::Delegated, &config);
                define(root.path(), "", "new");
            }
            Keeps::WorkflowNode | Keeps::SubagentsOwn => {}
        }

        let updated = compact(&mut runtime).await.unwrap();

        let history = runtime.built.session.history();
        let summarized = history
            .iter()
            .any(|message| matches!(message, Message::CompactionSummary(_)));
        assert_eq!(
            (updated, summarized, system_prompt(&history)),
            (false, true, before),
            "{keeps:?}"
        );
        runtime.shutdown().await;
    }
}

// Covers: each point of the tree runs on the text it had, through two
// changes of the agent and back, whether or not the session's header keeps
// the first; a compaction there moves on again. A leaf the file could not
// record leaves the session on the text it had.
// Owner: session runtime tree selection (instructions).
#[tokio::test]
async fn each_point_of_the_tree_keeps_the_instructions_it_ran_on() {
    for header_keeps_instructions in [true, false] {
        let root = tempfile::tempdir().unwrap();
        define(root.path(), "", "first");
        let shape = Shape {
            header_keeps_instructions,
            ..Shape::default()
        };
        let provider = scripted("model", [says("one"), says("two"), says("three")]);
        let mut runtime = session(root.path(), &provider, shape).await;
        let mut points = vec![("first", leaf(&runtime))];
        for text in ["second", "third"] {
            define(root.path(), "", text);
            assert!(compact(&mut runtime).await.unwrap(), "{text}");
            assert_eq!(runs_on(&runtime), all_on(text));
            runtime
                .built
                .session
                .append_message(Message::assistant_text("went on"))
                .unwrap();
            runtime.save_state().unwrap();
            points.push((text, leaf(&runtime)));
        }

        let stored = runtime.storage.file().unwrap().clone();
        stored.fail_next_leaf_commit_for_tests();
        assert!(runtime.select_node(&points[0].1, &config()).await.is_err());
        assert_eq!(runs_on(&runtime), all_on("third"));

        for index in [1, 0, 2, 0] {
            let (text, node) = &points[index];
            runtime
                .select_node(node, &config())
                .await
                .map_err(|error| error.to_string())
                .unwrap();
            assert_eq!(
                runs_on(&runtime),
                all_on(text),
                "{header_keeps_instructions}"
            );
        }
        assert!(compact(&mut runtime).await.unwrap());
        assert_eq!(runs_on(&runtime), all_on("third"));
        runtime.shutdown().await;
    }
}

// Covers: a switch of instructions changes the agent's section of the prompt
// alone, though an instruction file changed on disk and was read again since
// the prompt was rendered.
// Owner: session runtime (instructions).
#[tokio::test]
async fn a_compaction_changes_nothing_else_of_the_prompt() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("AGENTS.md"), "as it was").unwrap();
    define(root.path(), "", "old");
    let provider = scripted("model", [says("summary")]);
    let mut runtime = session(root.path(), &provider, Shape::default()).await;
    let before = system_prompt(&runtime.built.session.history());
    std::fs::write(root.path().join("AGENTS.md"), "as it is").unwrap();
    let template = runtime.built.prompt_template.as_mut().unwrap();
    template.set_added_dirs(&Default::default());
    define(root.path(), "", "a longer text");

    compact(&mut runtime).await.unwrap();

    assert!(before.contains("as it was"));
    assert_eq!(
        system_prompt(&runtime.built.session.history()),
        before.replace(
            &prompt::agent_instructions::section("old"),
            &prompt::agent_instructions::section("a longer text"),
        )
    );
    runtime.shutdown().await;
}

// Covers: a model switch prepared before its handoff renders the new model's
// prompt with the text the handoff moved the session to, not the one it had
// when the switch was prepared.
// Owner: session runtime model switch (instructions).
#[tokio::test]
async fn a_model_switch_keeps_the_instructions_its_handoff_moved_to() {
    let root = tempfile::tempdir().unwrap();
    define(root.path(), "", "old");
    let provider = scripted("model", [says("summary")]);
    let mut runtime = session(root.path(), &provider, Shape::default()).await;
    define(root.path(), "", "new");
    let next: Arc<dyn ModelProvider> = Arc::new(scripted("next", []));
    let next_config = Config::with_model("test", "next", "none");
    let read = crate::credential_store::AppCredentialStore::generation();
    let switch =
        super::super::ModelSwitch::Model(runtime.next_provider(next, next_config, read).unwrap());

    let planned = runtime.planned_handoff(&switch, &config()).await;
    let planned = planned.unwrap().expect("a reply to hand off");
    let prompt = runtime.begin_change();
    runtime.hand_off(&prompt, planned, &config()).await.unwrap();
    runtime
        .apply_model_switch(switch)
        .map_err(|error| error.to_string())
        .unwrap();
    runtime.save_state().unwrap();

    let system = system_prompt(&runtime.built.session.history());
    assert_eq!(
        (runs_on(&runtime), system.contains("test/next")),
        (all_on("new"), true)
    );
    runtime.shutdown().await;
}

// Covers: an agent whose text replaces rho's prompt moves too, also one that
// extended it before, and a return to that point restores the prompt it had.
// Owner: session runtime (instructions).
#[tokio::test]
async fn instructions_that_replace_rhos_prompt_move_whole() {
    let root = tempfile::tempdir().unwrap();
    define(root.path(), "", "old");
    let provider = scripted("model", [says("one"), says("two")]);
    let mut runtime = session(root.path(), &provider, Shape::default()).await;
    let (extended, start) = (
        system_prompt(&runtime.built.session.history()),
        leaf(&runtime),
    );
    let mut prompts = Vec::new();
    for text in ["all of it", "all of it, again"] {
        define(root.path(), "prompt: replace\n", text);
        assert!(compact(&mut runtime).await.unwrap());
        prompts.push(system_prompt(&runtime.built.session.history()));
        runtime
            .built
            .session
            .append_message(Message::assistant_text("went on"))
            .unwrap();
        runtime.save_state().unwrap();
    }
    runtime
        .select_node(&start, &config())
        .await
        .map_err(|error| error.to_string())
        .unwrap();
    prompts.push(system_prompt(&runtime.built.session.history()));

    assert_eq!(prompts, ["all of it", "all of it, again", &extended]);
    assert!(matches!(
        runtime.built.prompt.system,
        SystemPrompt::Custom(_)
    ));
    runtime.shutdown().await;
}

// Covers: a channel's session, which leaves out rho's prompt, never taking up
// the edits of an agent written to extend it
// Owner: session runtime (instructions).
#[tokio::test]
async fn a_channels_session_moves_to_the_text_of_an_extending_agent() {
    let root = tempfile::tempdir().unwrap();
    define(root.path(), "prompt: replace\n", "old");
    let provider = scripted("model", [says("summary")]);
    let mut runtime = session(root.path(), &provider, Shape::default()).await;
    let bots = Fake::start().await.in_channel().await;
    runtime.build.host.bot = Some(bots.session_in(CHANNEL.into(), runtime.session_id()));
    define(root.path(), "prompt: extend\n", "new");

    assert!(compact(&mut runtime).await.unwrap());

    assert_eq!(system_prompt(&runtime.built.session.history()), "new");
    runtime.shutdown().await;
}

/// What `events` tell the person of the file at `path`, and how often.
fn notices_of(path: &Path, events: &[SessionEvent]) -> usize {
    let path = rho_other_agents::paths::display(path).to_string();
    events
        .iter()
        .filter(|event| matches!(event, SessionEvent::Notice { text } if text.contains(&path)))
        .count()
}

// Covers: a session whose AGENTS.md is there but cannot be read says so with
// its next turn, once, and so does one given a directory with such a file;
// one without the file says nothing.
// Owner: session runtime (instructions).
#[tokio::test]
async fn an_unreadable_instruction_file_is_reported_once() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let dir = outside.path().canonicalize().unwrap();
    let [own, added] = [root.path(), &dir].map(|dir| dir.join("AGENTS.md"));
    define(root.path(), "", "text");
    let replies = || (0..3).map(|_| says("done"));

    let provider = scripted("model", replies());
    let mut without = session(root.path(), &provider, Shape::default()).await;
    let silent = notices_of(&own, &turn(&mut without).await);
    without.shutdown().await;

    // Not text, which fails to read on every system.
    for path in [&own, &added] {
        std::fs::write(path, b"\xff").unwrap();
    }
    let provider = scripted("model", replies());
    let mut runtime = session(root.path(), &provider, Shape::default()).await;
    let mut told = Vec::new();
    for adds in [false, true, false] {
        if adds {
            runtime
                .add_dir(dir.clone(), &config())
                .await
                .map_err(|error| error.to_string())
                .unwrap();
        }
        let events = turn(&mut runtime).await;
        told.push([&own, &added].map(|path| notices_of(path, &events)));
    }
    runtime.shutdown().await;

    assert_eq!((silent, told), (0, vec![[1, 0], [0, 1], [0, 0]]));
}
