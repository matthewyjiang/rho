//! One run of a session's agent, for one of its turns: what it shows, asks
//! and is steered with while it runs, and how it ends.

use std::sync::Arc;

use rho_protocol as wire;
use rho_sdk::{
    model::{ContentBlock, ImageContent, Message},
    CancellationToken,
};
use rho_tools::cancellation::RunCancellation;
use tokio::sync::mpsc;

use super::{
    super::{
        acp_asks::TurnAsks,
        acp_background, acp_instructions,
        acp_tools::{ServedTools, TurnBackground, TurnTools},
        turn::DaemonView,
    },
    children, failed, AcpTurns, UnsentPrompt,
};
use crate::{
    acp_runtime::person::{Attendance, Heard, Person},
    app::{
        agent_binding::CliRunInputs, session_events::ExternalEvents, starter_report::StarterReport,
    },
    cli_runtime::{status_sink::RunObserver, CliPrompt},
    permission::PermissionMode,
    run_artifacts::{AttachmentEvent, JournalStart, PromptRecord},
    session_environment::Ambient,
    subagent::{RunState, RunStatus, ATTACHMENT_FILE_NAME, RESULT_FILE_NAME},
};

impl AcpTurns {
    /// Runs the agent once on `prompt`, which its journal records as
    /// `record` says, delivering `background` into the run, showing what it
    /// records and putting what it asks to the person who attends the
    /// session. Its starting status is written already (see
    /// [`Self::prepare`]).
    pub(super) async fn run(
        &mut self,
        view: &mut DaemonView,
        prompt: CliPrompt,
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
        let cancellation = RunCancellation::new();
        let search_path = environment.path();
        let (news, mut heard) = mpsc::unbounded_channel();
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
        // Only the run that starts the agent's conversation gets it.
        let handoff_summary = self.handoff_summary.clone().filter(|_| resume.is_none());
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
        let (delivery, mailbox) = background.unzip();
        // A person's steer reaches the run through the same inbox.
        let mailbox = mailbox.unwrap_or_else(acp_background::TurnMailbox::steers_only);
        view.session.acp_steers.open(mailbox.messages());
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
        let agent = &self.agent;
        let artifacts = &self.artifacts;
        let added_dirs = self.added_dirs.as_slice().to_vec();
        let allowed = &mut self.allowed;
        let run = async move {
            let mut launch = agent.launch(inputs);
            let overrides = launch.overrides_mut();
            overrides.observer = Some(observer);
            overrides.resume = resume;
            overrides.added_dirs = added_dirs;
            overrides.journal = journal;
            overrides.prompt_record = record;
            overrides.person = person;
            overrides.agent_tools = agent_tools;
            overrides.runtime_children = runtime_children;
            overrides.background_work = crate::cli_runtime::BackgroundWork::Leave;
            // Only an agent of rho's has instructions that may name files.
            overrides.reread_after_compaction =
                agent.runtime().session_agent() != Some(agent.agent().id().as_str());
            let unkept = acp_instructions::instruct(&mut launch, artifacts, guide.as_ref());
            if let Some(summary) = handoff_summary {
                launch.overrides_mut().append_preamble(summary);
            }
            mailbox.install(&mut launch);
            launch.run().await.map(|()| unkept)
        };
        let run = acp_background::alongside(delivery, run);
        tokio::pin!(run);
        let mut of_run = Told::default();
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
                    Heard::LeftPlan(mode) => left_plan_for = Some(mode),
                },
                Some(asked) = async { served.as_mut()?.next().await } => {
                    asks.put_served(&view.session, asked);
                }
                Some(answer) = asks.answer(&view.session) => {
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
        let Told { said, prompted } = of_run;
        let ended = ran
            .map_err(|error| failed(format!("{error:#}")))
            .map(|unkept| {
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

/// The user message a steer the agent took saves as, if `event` shows one:
/// its text and images, the only blocks a steer's content holds.
fn steered(event: &wire::SessionEvent) -> Option<Message> {
    let wire::SessionEvent::UserMessage {
        content,
        steer: Some(_),
        ..
    } = event
    else {
        return None;
    };
    let blocks: Vec<ContentBlock> = content
        .iter()
        .filter_map(|block| match block {
            wire::ContentBlock::Text { text } => Some(ContentBlock::Text(text.clone())),
            wire::ContentBlock::Image { mime_type, data } => {
                Some(ContentBlock::Image(ImageContent {
                    mime_type: mime_type.clone(),
                    data: data.clone(),
                }))
            }
            _ => None,
        })
        .collect();
    Some(Message::User(blocks.into()))
}

/// What a turn's run tells the turn as it records it.
enum TurnNews {
    Shown(Vec<wire::SessionEvent>),
    /// The run is about to send its prompt.
    Prompted,
    Replied(String),
}

/// What the turn heard of its run: what was said after its prompt, the
/// run's replies and the steers the agent took, in order, and whether it
/// sent its prompt.
#[derive(Default)]
struct Told {
    said: Vec<Message>,
    prompted: bool,
}

impl Told {
    /// Shows `news` to the turn's clients through `view`, noting each reply,
    /// each steer, and the prompt's going out.
    fn show(&mut self, view: &mut DaemonView, news: TurnNews) {
        match news {
            TurnNews::Shown(events) => {
                self.said.extend(events.iter().filter_map(steered));
                let prompt = events
                    .iter()
                    .any(|event| matches!(event, wire::SessionEvent::UserMessage { .. }));
                view.inserted(&events);
                view.session.feed.publish(events);
                // The run recorded its prompt: the turn began.
                if prompt {
                    view.began();
                }
            }
            TurnNews::Prompted => {
                self.prompted = true;
                // The run has met its adapter: its clients learn what it
                // takes, images and steers, for this turn already.
                view.session.engine();
                // A prompt the journal hides begins its turn as it goes out.
                view.began();
            }
            TurnNews::Replied(text) => self.said.push(Message::assistant_text(text)),
        }
    }
}

/// Hears one turn's run, on the run's own task, and tells the turn.
struct TurnObserver {
    news: mpsc::UnboundedSender<TurnNews>,
    mapped: ExternalEvents,
    /// Cleared as the run sends its prompt, on the run's task, so a daemon
    /// stopped right after still finds it cleared.
    unsent: UnsentPrompt,
    /// Where the turn makes its reports (see `app::starter_report`).
    report: Option<StarterReport>,
}

impl RunObserver for TurnObserver {
    fn recorded(&mut self, event: &AttachmentEvent) {
        let events = self.mapped.map(event);
        if !events.is_empty() {
            // The turn went away: nobody shows the run any more.
            let _ = self.news.send(TurnNews::Shown(events));
        }
    }

    fn prompting(&mut self) {
        self.unsent.sent();
        let _ = self.news.send(TurnNews::Prompted);
    }

    fn replied(&mut self, reply: &str) {
        if let Some(report) = &self.report {
            report.replied(reply);
        }
        let _ = self.news.send(TurnNews::Replied(reply.to_owned()));
    }

    fn ended(&mut self, reply: Option<&str>) {
        if let Some(reply) = reply {
            let _ = self.news.send(TurnNews::Replied(reply.to_owned()));
        }
    }
}
