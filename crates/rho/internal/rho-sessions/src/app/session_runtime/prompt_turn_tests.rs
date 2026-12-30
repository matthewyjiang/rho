use std::{future::Future, path::Path, sync::Arc};

use pretty_assertions::assert_eq;
use rho_sdk::{
    model::{ContentBlock, ModelIdentity, ModelResponse, ToolCall},
    provider::{ScriptedProvider, ScriptedTurn},
    UserInput,
};
use tokio::sync::mpsc;

use crate::{
    app::session_runtime::{
        test_support::built_on, CancelCause, PlanReport, PromptScope, SessionEvent, SessionHandle,
        SessionRuntime, SessionStorage, Turn, TurnControl, TurnIo, TurnOutcome, TurnStart,
        TurnView,
    },
    config::Config,
    session::{settled_turn::TurnEnd, Session as StoredSession},
    tools::{plan_exit::PlanExitDecision, sdk_registry::AppToolSet},
};
use rho_other_agents::permission::PermissionMode;

fn text(text: &str) -> ScriptedTurn {
    ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
        text.into(),
    )]))
}

fn propose_plan() -> ScriptedTurn {
    ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
        ToolCall::new(
            "plan".into(),
            "exit_plan_mode".into(),
            serde_json::json!({"plan": "1. do it"}),
        ),
    )]))
}

/// A saved, tool-less session with no system prompt, whose model answers
/// with `turns`; `tools` may give it tools.
async fn saved_runtime(
    root: &Path,
    config: &Config,
    turns: Vec<ScriptedTurn>,
    tools: impl FnOnce(&mut AppToolSet),
) -> SessionRuntime {
    let stored = StoredSession::create_in_root(root, root).unwrap();
    let id = rho_sdk::SessionId::from_string(stored.id()).unwrap();
    let provider = Arc::new(ScriptedProvider::new(
        ModelIdentity::new("test", "test", "model"),
        turns,
    ));
    let mut built = built_on(config, id, provider).await;
    tools(&mut built.tools);
    SessionRuntime::for_tests(built, SessionStorage::saved(stored), config)
}

/// A plan-mode runtime with `exit_plan_mode` on `turns`, whose plan prompts
/// go to the host as permission requests.
async fn plan_mode_runtime(
    root: &Path,
    config: &Config,
    turns: Vec<ScriptedTurn>,
) -> SessionRuntime {
    let mut runtime = saved_runtime(root, config, turns, |tools| {
        *tools = AppToolSet::disabled().with_plan_exit_host(config);
    })
    .await;
    // Entering plan mode rebuilds the SDK runtime with the tools, as a
    // host's mode change does, and the session keeps the mode with its
    // file from then on.
    runtime
        .set_permission_mode(PermissionMode::Plan, config)
        .await
        .unwrap();
    runtime.keep_settings().unwrap();
    runtime
}

/// What a host was asked to show, in order.
#[derive(Debug, PartialEq)]
enum Hosted {
    Turn,
    Kept,
    Switched(PermissionMode),
}

/// A view that answers every plan approval with `answer` and logs what it
/// shows. With `cancel_before_handoff`, it cancels the prompt as it
/// finishes showing the first turn, before the handoff.
struct PlanView {
    answer: PlanExitDecision,
    cancel_before_handoff: bool,
    hosted: Vec<Hosted>,
}

impl TurnView for PlanView {
    fn open_turn<'v>(
        &'v mut self,
        runtime: &SessionRuntime,
    ) -> (TurnIo, impl Future<Output = ()> + Send + use<'v>) {
        let (events, mut shown) = mpsc::unbounded_channel();
        let (controls, control) = mpsc::unbounded_channel();
        let answer = self.answer.clone();
        let cancel =
            (self.cancel_before_handoff && self.hosted.is_empty()).then(|| runtime.handle());
        let hosted = &mut self.hosted;
        let showing = async move {
            while let Some(event) = shown.recv().await {
                if let SessionEvent::PlanApprovalRequested { id, .. } = event {
                    let _ = controls.send(TurnControl::AnswerPlan {
                        id,
                        answer: answer.clone(),
                    });
                }
            }
            hosted.push(Hosted::Turn);
            if let Some(handle) = cancel {
                handle.cancel();
            }
        };
        (TurnIo { events, control }, showing)
    }

    fn report_plan(
        &mut self,
        runtime: &SessionRuntime,
        _process_config: &Config,
        report: PlanReport,
    ) -> impl Future<Output = ()> + Send {
        self.hosted.push(match report {
            PlanReport::Kept { .. } => Hosted::Kept,
            PlanReport::Switched => Hosted::Switched(runtime.permission_mode()),
        });
        std::future::ready(())
    }
}

fn ended_as(ended: &anyhow::Result<TurnOutcome>) -> &'static str {
    match ended {
        Ok(TurnOutcome::Completed(_)) => "completed",
        Ok(TurnOutcome::Cancelled) => "cancelled",
        Err(_) => "failed",
    }
}

// Covers: a prompt's turn and its plan handoff: no answered plan ends the
// prompt with the turn; a rejected plan or an unfinished turn keeps plan
// mode with a notice; a cancel before the switch keeps plan mode and ends
// the prompt cancelled; an approved plan on an answered turn switches modes,
// reports it, and then runs the implementation turn, whose end is the
// prompt's.
// Owner: session runtime prompt turns and plan handoff
#[tokio::test]
async fn the_plan_handoff_follows_the_decision_and_the_turn() {
    let config = Config {
        permission_mode: PermissionMode::Bypass,
        ..Config::with_model("test", "model", "none")
    };
    let approve = || PlanExitDecision::approve(PermissionMode::AllowEdits);
    let cases = [
        (
            "no plan answered",
            vec![text("done")],
            approve(),
            /*cancel_before_handoff*/ false,
            (vec![Hosted::Turn], "completed", PermissionMode::Plan),
        ),
        (
            "plan rejected",
            vec![propose_plan(), text("proposed")],
            PlanExitDecision::keep_planning(),
            false,
            (
                vec![Hosted::Turn, Hosted::Kept],
                "completed",
                PermissionMode::Plan,
            ),
        ),
        (
            // The scripted provider has no turn after the plan's answer.
            "turn failed after approval",
            vec![propose_plan()],
            approve(),
            false,
            (
                vec![Hosted::Turn, Hosted::Kept],
                "failed",
                PermissionMode::Plan,
            ),
        ),
        (
            "cancelled before the switch",
            vec![propose_plan(), text("proposed")],
            approve(),
            true,
            (
                vec![Hosted::Turn, Hosted::Kept],
                "cancelled",
                PermissionMode::Plan,
            ),
        ),
        (
            // The implementation turn takes the last scripted reply.
            "approved and answered",
            vec![propose_plan(), text("proposed"), text("implemented")],
            approve(),
            false,
            (
                vec![
                    Hosted::Turn,
                    Hosted::Switched(PermissionMode::AllowEdits),
                    Hosted::Turn,
                ],
                "completed",
                PermissionMode::AllowEdits,
            ),
        ),
    ];
    for (label, turns, answer, cancel_before_handoff, expected) in cases {
        let root = tempfile::tempdir().unwrap();
        let mut runtime = plan_mode_runtime(root.path(), &config, turns).await;
        let mut view = PlanView {
            answer,
            cancel_before_handoff,
            hosted: Vec::new(),
        };
        let prompt = runtime.begin_prompt(&config).await.unwrap();
        let input = UserInput::text("plan it");
        let turn = Turn {
            origin: None,
            about: None,
            display: input.clone(),
            model: input,
            calls: Vec::new(),
        };

        let ended = runtime
            .run_prompt_turn(&mut view, &prompt, turn, &config)
            .await;

        assert_eq!(
            (view.hosted, ended_as(&ended), runtime.permission_mode()),
            expected,
            "{label}"
        );
        drop(prompt);
        runtime.shutdown().await;
    }
}

// Covers: a cancelled turn is saved with what first cancelled it, and only
// a prompt's later turns say they go on from the first.
// Owner: session runtime prompt turns
#[test]
fn a_prompts_turns_settle_with_why_they_were_cancelled() {
    use CancelCause::{ReasoningDeadline, Stopped, TimeLimit};
    let handle = SessionHandle::detached_for_tests();
    let cases = [
        (vec![TimeLimit], TurnEnd::TimedOut),
        (vec![ReasoningDeadline], TurnEnd::ReasoningDeadline),
        (vec![Stopped, TimeLimit], TurnEnd::Cancelled),
    ];
    for (causes, end) in cases {
        let prompt = PromptScope::begin(&handle);
        let first = prompt.settle(TurnEnd::TokenLimit);
        for cause in causes {
            handle.cancel_for(cause);
        }
        let second = prompt.settle(TurnEnd::Cancelled);
        assert_eq!(
            [(first.end, first.continues), (second.end, second.continues)],
            [(TurnEnd::TokenLimit, false), (end, true)]
        );
    }
}

// Covers: a turn that continues an empty conversation, as the daemon's
// delivery turn does once a session that has no system prompt was rewound
// to before its first turn, runs and saves what the model answered. A miss
// fails it with "could not continue session: it has no history", and the
// background result it was started to deliver never reaches the model.
// Owner: session runtime prompt turns
#[tokio::test]
async fn a_continuation_of_an_empty_conversation_runs_and_saves_its_rows() {
    let config = Config::with_model("test", "model", "none");
    let root = tempfile::tempdir().unwrap();
    let mut runtime = saved_runtime(root.path(), &config, vec![text("delivered")], |_| {}).await;
    let mut view = PlanView {
        answer: PlanExitDecision::keep_planning(),
        cancel_before_handoff: false,
        hosted: Vec::new(),
    };
    let prompt = runtime.begin_prompt(&config).await.unwrap();

    let ended = runtime
        .run_prompt_turn(&mut view, &prompt, TurnStart::Continue, &config)
        .await;

    let saved: Vec<_> = runtime
        .saved_history()
        .unwrap()
        .display_rows()
        .unwrap()
        .into_iter()
        .map(|row| row.message)
        .collect();
    let history = runtime.history_for_tests();
    assert_eq!(
        (ended_as(&ended), history.len(), saved),
        ("completed", 1, history)
    );
    drop(prompt);
    runtime.shutdown().await;
}
