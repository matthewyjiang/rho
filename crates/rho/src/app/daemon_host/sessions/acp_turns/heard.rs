//! What a turn hears of its agent's run as the run records it: the events
//! it shows its clients, what was said, and the commands the agent named.

use rho_protocol as wire;
use rho_sdk::model::{ContentBlock, ImageContent, Message};
use tokio::sync::mpsc;

use super::{super::turn::DaemonView, commands::AgentCommands, unsent::UnsentPrompt};
use rho_other_agents::{cli_runtime::status_sink::RunObserver, run_artifacts::AttachmentEvent};
use rho_sessions::app::{
    agent_binding::RunningModel, session_events::ExternalEvents, starter_report::StarterReport,
};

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
pub(super) enum TurnNews {
    Shown(Vec<wire::SessionEvent>),
    /// The run is about to send its prompt.
    Prompted,
    Replied(String),
    /// The agent named its slash commands.
    Commands(Vec<wire::SessionCommand>),
}

/// What the turn heard of its run: what was said after its prompt, the
/// run's replies and the steers the agent took, in order, and whether it
/// sent its prompt.
pub(super) struct Told<'a> {
    pub(super) said: Vec<Message>,
    pub(super) prompted: bool,
    /// The commands the session keeps, which those the agent names replace.
    commands: &'a mut AgentCommands,
}

impl<'a> Told<'a> {
    pub(super) fn new(commands: &'a mut AgentCommands) -> Self {
        Self {
            said: Vec::new(),
            prompted: false,
            commands,
        }
    }

    /// Shows `news` to the turn's clients through `view`, noting each reply,
    /// each steer, and the prompt's going out.
    pub(super) fn show(&mut self, view: &mut DaemonView, news: TurnNews) {
        match news {
            TurnNews::Shown(events) => {
                self.said.extend(events.iter().filter_map(steered));
                let prompt = events
                    .iter()
                    .any(|event| matches!(event, wire::SessionEvent::UserMessage { .. }));
                view.inserted(&events);
                view.publish(events);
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
                view.session.join_turn();
                // A prompt the journal hides begins its turn as it goes out.
                view.began();
            }
            TurnNews::Replied(text) => self.said.push(Message::assistant_text(text)),
            TurnNews::Commands(commands) => {
                self.commands.replace(commands);
                view.session.feed.update_commands(self.commands.listed());
            }
        }
    }
}

/// Hears one turn's run, on the run's own task, and tells the turn.
pub(super) struct TurnObserver {
    pub(super) news: mpsc::UnboundedSender<TurnNews>,
    pub(super) mapped: ExternalEvents,
    /// Cleared as the run sends its prompt, on the run's task, so a daemon
    /// stopped right after still finds it cleared.
    pub(super) unsent: UnsentPrompt,
    /// Where the turn makes its reports (see `app::starter_report`).
    pub(super) report: Option<StarterReport>,
    /// Told what a session on Claude Code or Antigravity runs on, on the run's task, so a
    /// subagent the prompt starts finds it.
    pub(super) model: Option<RunningModel>,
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

    fn commands(&mut self, commands: Vec<wire::SessionCommand>) {
        let _ = self.news.send(TurnNews::Commands(commands));
    }

    fn runs_on(&mut self, model: &str) {
        if let Some(running) = &self.model {
            running.reported(model);
        }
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
