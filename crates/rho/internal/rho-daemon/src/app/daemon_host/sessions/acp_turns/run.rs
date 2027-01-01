//! One run of a session's agent, for one of its turns: what it shows, asks
//! and is steered with while it runs, and how it ends.

use std::sync::Arc;

use rho_protocol as wire;
use rho_sdk::{model::Message, CancellationToken};
use rho_tools::cancellation::RunCancellation;
use tokio::sync::mpsc;

use super::{
    super::{
        acp_asks::TurnAsks,
        acp_instructions::{self, Instructed},
        turn::DaemonView,
    },
    children, failed,
    heard::{Told, TurnObserver},
    AcpTurns, UnsentPrompt,
};
use rho_other_agents::{
    acp_runtime::person::{Attendance, Heard, Person},
    ambient::Ambient,
    claude_runtime::models::MODEL_ENV,
    cli_runtime::{status_sink::RunObserver, CliPrompt, PromptKind},
    permission::PermissionMode,
    run_artifacts::{JournalStart, PromptRecord},
    subagent::{RunState, RunStatus, ATTACHMENT_FILE_NAME, RESULT_FILE_NAME},
};
use rho_sessions::app::served_tools::{delivery, ServedTools, TurnBackground, TurnTools};
use rho_sessions::app::{agent_binding::CliRunInputs, session_events::ExternalEvents};

impl AcpTurns {
    /// The sink keeps a sender until its last write, even when it detached.
    pub(in crate::app::daemon_host::sessions) fn writer(
        &self,
    ) -> Option<&tokio::sync::watch::Receiver<RunStatus>> {
        self.writer
            .as_ref()
            .filter(|status| status.has_changed().is_ok())
    }

    /// Runs the agent once on `prompt`, after what goes `ahead` of it, which
    /// its journal records as
    /// `record` says, delivering `background` into the run, showing what it
    /// records and putting what it asks to the person who attends the
    /// session. Its starting status is written already (see
    /// [`Self::prepare`]).
    pub(super) async fn run(
        &mut self,
        view: &mut DaemonView,
        (prompt, kind, ahead): (CliPrompt, PromptKind, Option<String>),
        record: PromptRecord,
        background: Option<TurnBackground>,
        environment: Ambient,
        cancel: &CancellationToken,
    ) -> RunEnd {
        let output_file = self.artifacts.join(RESULT_FILE_NAME);
        // Each turn after the first continues the journal.
        let journal = match self.artifacts.join(ATTACHMENT_FILE_NAME).exists() {
            true => JournalStart::Continue,
            false => JournalStart::New,
        };
        let started = self.started();
        let (status_tx, status) = tokio::sync::watch::channel(started.clone());
        self.writer = Some(status.clone());
        let cancellation = RunCancellation::new();
        let search_path = environment.path();
        let (news, mut heard) = mpsc::unbounded_channel();
        // For the subagents the turn starts. What the agent says it runs on
        // reaches them through its tools (`AgentTools::runs_on`).
        let running = self.tools.as_ref().and_then(ServedTools::claude_model);
        if let (Some(mut set), Some(running)) = (self.claude_model(), running) {
            // The person's environment sets one as well.
            set.model = set.model.or_else(|| environment.read(MODEL_ENV));
            running.starts_on(set);
        }
        let observer: Box<dyn RunObserver> = Box::new(TurnObserver {
            news,
            mapped: ExternalEvents::default(),
            unsent: UnsentPrompt::in_folder(&self.artifacts),
            report: self.tools.as_ref().and_then(ServedTools::report).cloned(),
        });
        let inputs = CliRunInputs {
            prompt,
            output_file,
            cwd: self.workspace.clone(),
            cancellation: cancellation.clone(),
            status_tx: Some(status_tx),
            started_status: Some(started),
            environment,
        };
        let resume = self.agent_session.clone();
        let (person, mut heard_by_person) = match self.agent.attendance() {
            Attendance::Attended => {
                let (person, heard) = Person::channel();
                (Some(person), Some(heard))
            }
            Attendance::Unattended => (None, None),
        };
        let mut asks = TurnAsks::new(
            self.agent.agent().artifact_identity().runtime.as_str(),
            Arc::clone(&view.session.model_slot),
        );
        // What the served tools' background work left, and leaves while the
        // turn runs, reaches the agent.
        let (turn_delivery, mailbox) = background.unzip();
        // A person's steer reaches the run through the same inbox.
        let mailbox = mailbox.unwrap_or_else(delivery::TurnMailbox::steers_only);
        view.session.acp_steers.open(mailbox.messages());
        if let Some(tools) = &mut self.tools {
            // As a Rho session's prompts wait. A turn cancelled meanwhile
            // starts no agent.
            if let Some(loaded) = tools.sources_loaded() {
                tokio::select! {
                    () = cancel.cancelled() => {}
                    () = loaded => {}
                }
            }
            if tools.attach_loaded_sources().await {
                view.session.served_sources_attached(tools);
            }
        }
        let guide = match &self.tools {
            Some(tools) => Some(tools.guide().await),
            None => None,
        };
        let mode = self.agent.permission_mode();
        let runtime_children = children::for_turn(self, mode);
        let mut served = match &mut self.tools {
            Some(tools) => Some(tools.turn(mode, search_path).await),
            None => None,
        };
        let agent_tools = served.as_ref().map(TurnTools::agent_tools);
        let mut left_plan_for = None;
        let allowed = &mut self.allowed;
        let mut launch = self.agent.launch(inputs);
        let overrides = launch.overrides_mut();
        let host_failed = overrides.on_host_failure(cancellation.clone());
        overrides.observer = Some(observer);
        overrides.resume = resume;
        overrides.added_dirs = self.added_dirs.as_slice().to_vec();
        overrides.journal = journal;
        overrides.prompt_record = record;
        overrides.prompt_kind = kind;
        overrides.person = person;
        overrides.agent_tools = agent_tools;
        overrides.runtime_children = runtime_children;
        overrides.background_work = rho_other_agents::cli_runtime::BackgroundWork::Leave;
        // Only an agent of rho's has instructions that may name files.
        overrides.reread_after_compaction =
            self.agent.runtime().session_agent() != Some(self.agent.agent().id().as_str());
        let Instructed { unkept, unread } =
            acp_instructions::instruct(&mut launch, &self.artifacts, guide.as_ref());
        let unread = unread.iter().map(ToString::to_string);
        view.session
            .feed
            .publish(unread.map(|text| wire::SessionEvent::Notice { text }));
        if let Some(ahead) = ahead {
            launch.overrides_mut().append_preamble(ahead);
        }
        mailbox.install(&mut launch);
        let run = delivery::alongside(turn_delivery, launch.run());
        tokio::pin!(run);
        let mut of_run = Told::new(&mut self.commands);
        let mut cancelled = false;
        let ran = loop {
            tokio::select! {
                biased;
                () = cancel.cancelled(), if !cancelled => {
                    cancelled = true;
                    cancellation.cancel();
                }
                // Before asks: an ask names a tool call the run showed.
                Some(news) = heard.recv() => of_run.show(view, news),
                Some(told) = async { heard_by_person.as_mut()?.recv().await } => match told {
                    Heard::Asked(asked) => asks.put(&view.session, asked, allowed),
                    Heard::LeftPlan(mode) => left_plan_for = Some(view.session.left_plan(mode)),
                },
                Some(asked) = async { served.as_mut()?.next().await } => {
                    asks.put_served(&view.session, asked);
                }
                Some(answer) = asks.answer(&view.session) => {
                    if let rho_sessions::app::session_runtime::TurnControl::HostFailed { message } = answer {
                        host_failed(message);
                        break run.await;
                    }
                    // The calls of rho's tools the agent makes once it
                    // leaves plan mode run in the mode it leaves for.
                    if let Some(plan) = asks.answered(answer, allowed) {
                        // Exclude steers above their cap before either the
                        // served tools or the agent learns of the approval.
                        {
                            let _turn = view.session.turn();
                            view.session.feed.update_permission_mode(plan.mode().into());
                        }
                        if let Some(served) = served.as_mut() {
                            served.leave_plan(plan.mode()).await;
                        }
                        asks.tell(plan);
                    }
                }
                ran = &mut run => break ran,
            }
        };
        let (ran, held) = ran;
        // Answers that still wait for the turn's slot reach nobody.
        drop(asks);
        view.session.acp_steers.close();
        drop(served);
        if let Some(tools) = &mut self.tools {
            tools.keep_notices(held);
        }
        // What the run recorded as it ended, and a plan exit it told the
        // person of as it did; an ask still unread asks nobody now.
        while let Ok(news) = heard.try_recv() {
            of_run.show(view, news);
        }
        while let Some(Ok(told)) = heard_by_person.as_mut().map(|heard| heard.try_recv()) {
            match told {
                Heard::LeftPlan(mode) => left_plan_for = Some(mode),
                Heard::Asked(_) => {}
            }
        }
        // An approval the agent never took changes no later turn.
        if left_plan_for.is_none() && mode == PermissionMode::Plan {
            view.session.feed.update_permission_mode(mode.into());
        }
        let Told { said, prompted, .. } = of_run;
        let ended = ran.map_err(|error| failed(format!("{error:#}"))).map(|()| {
            let status = status.borrow().clone();
            if let (RunState::Ok, Some(unkept)) = (&status.state, unkept) {
                unkept.keep();
            }
            (status, said)
        });
        RunEnd {
            prompted,
            left_plan_for,
            ended,
        }
    }
}

/// How a turn's run went.
pub(super) struct RunEnd {
    /// Whether the run sent the agent its prompt.
    pub(super) prompted: bool,
    /// The mode a plan the person approved moved it to.
    pub(super) left_plan_for: Option<PermissionMode>,
    /// Its final status, and what was said in it after its prompt (its
    /// replies, one for each of its turns that gave one, and the steers the
    /// agent took); or why it failed to run.
    pub(super) ended: Result<(RunStatus, Vec<Message>), wire::TurnError>,
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
