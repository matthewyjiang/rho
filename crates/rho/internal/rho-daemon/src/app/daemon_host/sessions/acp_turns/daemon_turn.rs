//! The turns the daemon starts on its own in a session an agent of another
//! runtime runs, where the session's client takes them (`idle_wake: turn`):
//! the delivery of background results that landed while the session sat
//! idle (see `idle_wake`), and the turn that continues one a daemon restart
//! interrupted (see `restart_resume`).
//!
//! Each is one run of the agent, as a person's turn is, and shows clients
//! what a Rho session's daemon turn shows them: no user message for its
//! prompt, which is the daemon's, but the notice the turn names, and, for a
//! delivery, a card for each result as the run delivers it. The run's
//! journal records the notice in the prompt's place (see
//! [`PromptRecord::Hidden`]), so a reopen replays what clients saw live.
//! The session's file saves the turn's prompt as its user message once the
//! run sent it, as a Rho session saves a daemon turn's input: for a
//! delivery, the results as the agent reads them. A run that never sent it
//! saves nothing, and puts the results back for the next turn.
//!
//! A delivery's prompt carries the results as a content block of their own,
//! as a person's prompt carries what waits (see `acp_background`), followed
//! by [`DELIVERY_PROMPT`]: an agent's turn starts from text of its own.
//!
//! The turn that continues an interrupted one sends the restart's note,
//! unless the interrupted turn was a person's whose run never sent its
//! prompt (see `unsent`): the agent never heard of that turn, so it gets the
//! person's prompt instead, which the file and clients have already.

use rho_protocol as wire;
use rho_sdk::{model::Message, CancellationToken};

use super::{
    super::{
        held_context::UnsentContext,
        turn::{DaemonTurn, DaemonView, Ran},
    },
    prompt_of, AcpTurns, PromptSave, TurnPrompt, UnsentPrompt,
};
use rho_other_agents::{
    ambient::Ambient,
    cli_runtime::{CliPrompt, PromptKind},
    run_artifacts::PromptRecord,
};
use rho_sessions::app::{
    prompt_content::PromptContext,
    session_runtime::{Turn, TurnStart},
};

/// What the agent reads after the results a delivery turn's prompt carries:
/// what to do with them, which no person asked.
const DELIVERY_PROMPT: &str = "(rho: the background results above landed while you were idle. Continue the work they belong to, or end your turn if they need nothing from you.)";

/// The same, when a trigger's run is among them.
const TRIGGER_PROMPT: &str = "(rho: a trigger ran while you were idle. Do what its prompt above asks. Continue the work any background results above belong to.)";

impl AcpTurns {
    /// Runs `turn`, which the daemon started on its own and `view` shows,
    /// as one run of the agent, in `environment`, until it ends or `cancel`
    /// stops it. A delivery that finds no result waiting runs nothing and
    /// ends cancelled: a guard, since the watcher starts one only for a
    /// result that waits, under the turn lock no other turn takes it
    /// through, unless its rendering yields nothing for the prompt.
    pub(in crate::app::daemon_host::sessions) async fn run_daemon_turn(
        &mut self,
        view: &mut DaemonView,
        DaemonTurn { start, notice }: DaemonTurn,
        environment: Ambient,
        cancel: &CancellationToken,
    ) -> Result<Ran, wire::TurnError> {
        // Read before anything is reserved. A daemon turn calls no tools
        // ahead of its prompt.
        let prompt = match &start {
            TurnStart::Prompt(Turn { display, model, .. }) => Some((
                Message::User(display.blocks().to_vec().into()),
                prompt_of(model)?,
            )),
            TurnStart::Continue => None,
        };
        if cancel.is_cancelled() {
            return Ok(Ran::Cancelled);
        }
        view.session.jobs.wait_saved(&view.session.job);
        let record = PromptRecord::Hidden { notice };
        // Only the turn that continues an interrupted one has a prompt.
        let prompt =
            prompt.map(
                |(shown, sent)| match UnsentPrompt::in_folder(&self.artifacts).read() {
                    Some(unsent) => (PromptSave::Saved, self.kind_of(&unsent), unsent),
                    None => (PromptSave::OnceSent(shown), PromptKind::Message, sent),
                },
            );
        let kind = prompt
            .as_ref()
            .map_or(PromptKind::Message, |(_, kind, _)| *kind);
        let background = self
            .tools
            .as_mut()
            .map(|tools| tools.deliver_into_turn(kind));
        let asked = match prompt {
            // What waits rides ahead of it, as ahead of a person's prompt.
            Some((save, kind, sent)) => TurnPrompt {
                // A message it resends holds the context the session kept.
                context: match (&save, kind) {
                    (PromptSave::Saved, PromptKind::Message) => Some(UnsentContext::take_kept(
                        &view.session,
                        &self.artifacts,
                        PromptContext::default(),
                    )),
                    _ => None,
                },
                save,
                sent,
                kind,
                record,
            },
            None => {
                let results = background
                    .as_ref()
                    .and_then(|(_, mailbox)| mailbox.prompt_results())
                    .map(|results| results.framed());
                let Some(results) = results else {
                    if let (Some(tools), Some(background)) = (&mut self.tools, background) {
                        tools.put_back(background);
                    }
                    return Ok(Ran::Cancelled);
                };
                let brings_runs = background
                    .as_ref()
                    .is_some_and(|(delivery, _)| delivery.brings_runs());
                let asked = if brings_runs {
                    TRIGGER_PROMPT
                } else {
                    DELIVERY_PROMPT
                };
                TurnPrompt {
                    save: PromptSave::OnceSent(Message::user_text(&results)),
                    sent: CliPrompt::text(asked),
                    kind: PromptKind::Message,
                    context: None,
                    record,
                }
            }
        };
        self.run_asked(view, asked, background, environment, cancel)
            .await
    }
}
