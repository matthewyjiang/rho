//! The built-in commands a turn runs without a model turn: `/compact`, and
//! starting a workflow.

use rho_protocol as wire;
use rho_sdk::UserInput;

use super::{super::cost, client_error, DaemonView, Ran};
use rho_sessions::{
    app::{
        session_events::CompactionEnd,
        session_runtime::{
            CommandRejected, InsertedMessage, PromptScope, SavedCompaction, SessionRuntime,
            StartedBy, WorkflowStart,
        },
        session_workflows::WorkflowLaunch,
    },
    config::Config,
};

/// Runs `/compact` within `scope`, with optional `instructions` on what to
/// keep. Clients see the command, `display`, then the compaction as a model
/// turn's automatic compaction shows (the runtime's compaction reports no
/// run events), then what it did as an agent message, which the turn
/// answers with too. Neither message is saved: the runtime saves the
/// compacted context alone, which a reload replays as its own row.
pub(super) async fn compact(
    runtime: &mut SessionRuntime,
    view: &mut DaemonView,
    scope: &PromptScope,
    display: &UserInput,
    instructions: Option<String>,
) -> anyhow::Result<Ran> {
    let started = {
        let mut live = view.session.live();
        let mut shown = vec![live.shown_prompt(display, &InsertedMessage::Unreplayed)];
        shown.extend(live.compaction_started(wire::CompactionTrigger::Command));
        shown
    };
    view.inserted(&started);
    view.session.feed.publish(started);
    // Nothing rejects the command from here on; the prompt's request need
    // not wait for the compaction.
    view.began();
    let compacted = runtime.compact(scope, instructions).await;
    // A compaction that was cancelled or failed left the prefix as it was.
    if let (Ok(Some(_)), Some(keep)) = (&compacted, &view.session.cache_warm) {
        keep.prefix_rewritten();
    }
    if compacted.as_ref().is_ok_and(|saved| {
        saved
            .as_ref()
            .is_some_and(|saved| rho_sessions::compaction::outcome_reduced_context(&saved.outcome))
    }) {
        let mut turn = view.session.turn();
        turn.compacted_prompt = Some(turn.prompts);
    }
    let end = match &compacted {
        Ok(Some(saved)) => CompactionEnd::Completed(&saved.outcome),
        Ok(None) => CompactionEnd::Cancelled,
        Err(error) => CompactionEnd::Failed(client_error(&view.session, runtime, error).message),
    };
    let saved = compacted.as_ref().ok().and_then(Option::as_ref);
    let summary = saved.map(|saved| rho_sessions::compaction::outcome_summary(&saved.outcome));
    let ended = {
        let mut live = view.session.live();
        let mut ended = live.compaction_ended(end);
        ended.extend(saved.and_then(SavedCompaction::notice));
        ended.extend(
            summary
                .clone()
                .map(|text| live.shown_reply(&InsertedMessage::Unreplayed, text)),
        );
        ended
    };
    let ended = cost::priced(ended, &view.session.id).await;
    view.session.feed.publish(ended);
    // A failure's error reaches clients again, redacted, in the turn's end.
    compacted?;
    Ok(match summary {
        Some(text) => Ran::Completed(wire::TurnOutcome::Answered {
            text,
            stop: wire::AnswerStop::Command,
        }),
        None => Ran::Cancelled,
    })
}

/// The refusal of a prompt from the client that does not start a workflow:
/// only a workflow start runs without the person's message, and any other
/// would reach the model, or show as the person's, without them sending it.
pub(super) fn client_rejected() -> CommandRejected {
    CommandRejected("only a workflow start may come from the client".into())
}

/// Starts `launch`'s workflow run within `scope`, without a model turn. The
/// runtime saves the start's notice, after the prompt, `display`, when the
/// person sent it; clients see what was saved as a reload replays it, and
/// the turn answers with the notice. A start the client sent on the
/// person's behalf, as a workflow hub's, has no user message, as in
/// process.
pub(super) async fn start_workflow(
    runtime: &mut SessionRuntime,
    view: &mut DaemonView,
    scope: &PromptScope,
    display: UserInput,
    author: wire::PromptAuthor,
    launch: WorkflowLaunch,
    config: &Config,
) -> anyhow::Result<Ran> {
    let by = match author {
        wire::PromptAuthor::Person => StartedBy::Person { display: &display },
        // `prompt` refuses an author it does not know.
        _ => StartedBy::Host,
    };
    let (notice, inserted, reply) = match runtime
        .start_workflow(scope, by, launch, config, || view.runs_from_now())
        .await
        // The command was refused, or failed as it started: either way no
        // model ran, and sending it again is the person's call.
        .map_err(|error| CommandRejected(format!("{error:#}")))?
    {
        WorkflowStart::Started {
            notice,
            inserted,
            reply,
        } => (notice, inserted, reply),
        WorkflowStart::Cancelled => return Ok(Ran::Cancelled),
    };
    let shown = {
        let mut live = view.session.live();
        let prompt = inserted.map(|inserted| live.shown_prompt(&display, &inserted));
        prompt
            .into_iter()
            .chain([live.shown_reply(&reply, notice.clone())])
            .collect::<Vec<_>>()
    };
    view.inserted(&shown);
    view.session.feed.publish(shown);
    view.began();
    Ok(Ran::Completed(wire::TurnOutcome::Answered {
        text: notice,
        stop: wire::AnswerStop::Command,
    }))
}
