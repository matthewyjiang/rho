//! Intent belongs to the reader. The page itself may finish after they
//! leave search or cancel a jump, but must not take the keyboard back.
use super::{
    bot_talk::{Reaction, Speaker},
    conversation::Conversation,
    daemon_events::DaemonView,
    daemon_session::Load,
    turn_end::TurnReceipt,
    App, CardFold, Entry, HistoryScroll, ToolEntry,
};
use crossterm::event::{Event, KeyCode, KeyEventKind, MouseEventKind};
use rho_protocol::display::Presentation;
use rho_sessions::presentation::view_model_event::{compact_finished_event, ViewModelEvent};

impl App {
    pub(super) fn has_earlier_history(&self) -> bool {
        self.info.session.daemon.has_earlier()
    }

    pub(super) fn history_status(&self) -> Option<&'static str> {
        match self.info.session.daemon.loading()? {
            Load::Start => Some("jumping to start… Esc cancels"),
            Load::Copy => Some("loading output for /copy… Esc cancels"),
            Load::Scroll => Some("loading earlier messages…"),
            Load::Search => None,
        }
    }

    pub(super) fn cancel_history_action(&mut self, event: &Event) -> bool {
        if !matches!(
            self.info.session.daemon.loading(),
            Some(Load::Start | Load::Copy)
        ) {
            return false;
        }
        let escape = match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => key.code == KeyCode::Esc,
            Event::Mouse(mouse) if mouse.kind != MouseEventKind::Moved => false,
            Event::Paste(_) => false,
            _ => return false,
        };
        self.info.session.daemon.cancel_history();
        escape && self.message_focused()
    }

    pub(super) fn receive_history(
        &mut self,
        page: Result<Vec<DaemonView>, String>,
        intent: Option<Load>,
    ) -> anyhow::Result<()> {
        let views = match page {
            Ok(page) => page,
            Err(error) => {
                self.chat.set_wanted(None);
                self.set_status(error);
                return Ok(());
            }
        };
        self.prepend_page(views, self.has_earlier_history());
        match intent {
            Some(action @ (Load::Start | Load::Copy)) if self.has_earlier_history() => {
                self.info.session.daemon.load_history(action)
            }
            Some(Load::Start) => self.chat.viewport.restore(HistoryScroll::Top),
            Some(Load::Copy) if self.message_focused() => self.execute_copy_command()?,
            Some(Load::Copy | Load::Scroll | Load::Search) | None => {}
        }
        Ok(())
    }

    pub(super) fn prepend_page(&mut self, views: Vec<DaemonView>, more: bool) {
        let earlier = self.history_entries(views, more);
        let surfaces = earlier
            .iter()
            .any(|entry| matches!(entry, Entry::Surface(_)));
        self.turn
            .provider_attempt_mut()
            .entries_prepended(earlier.len());
        self.chat.prepend_history_entries(earlier);
        if surfaces {
            self.sync_surfaces();
        }
    }

    /// Only saved transcript rows. Never send older views through the live
    /// reducer: even finishing a tool there changes the running batch and phase.
    fn history_entries(&mut self, mut views: Vec<DaemonView>, earlier: bool) -> Vec<Entry> {
        self.prepend_surfaces(&mut views);
        let mut rows = Conversation::default();
        let reactions = std::mem::take(&mut self.chat.earlier_reactions)
            .into_iter()
            .map(|reaction| match reaction {
                Reaction::OnPost(text, about) => DaemonView::About(text, about),
                Reaction::FromBot(said) => DaemonView::Said(said),
            });
        for view in views.into_iter().chain(reactions) {
            let entry = match view {
                DaemonView::User(text) => Entry::User(text),
                DaemonView::Said(said) if said.by == Speaker::Reaction => {
                    rows.insert_reaction(said, &self.info.runtime, earlier);
                    continue;
                }
                DaemonView::Said(mut said) => {
                    if let Some(post) = &mut said.post {
                        post.queued(self.pending.queue());
                    }
                    Entry::Said(said)
                }
                DaemonView::Notice(text) => Entry::Notice(text),
                DaemonView::Error(text) => Entry::Error(text),
                DaemonView::Text {
                    kind,
                    text,
                    opens: true,
                    ..
                } => {
                    rows.open_transcript_row(kind.entry(text));
                    continue;
                }
                DaemonView::Text {
                    kind,
                    text,
                    opens: false,
                    ..
                } => kind.entry(text),
                DaemonView::About(text, about) => {
                    rows.show_about(text, *about, self.pending.queue(), earlier);
                    continue;
                }
                DaemonView::PastTurnEnd(past) => {
                    rows.attach_turn_receipt(TurnReceipt {
                        end: past.end,
                        took: past.took,
                        up_recalls_prompt: false,
                    });
                    continue;
                }
                DaemonView::Surface { call, surface, .. } => {
                    Entry::Surface(super::surface::SurfaceEntry {
                        call,
                        surface,
                        view: None,
                    })
                }
                DaemonView::LineCard(card) => Entry::Tool(
                    history_tool(Presentation::Notification(card)).folded(CardFold::Line),
                ),
                DaemonView::Card(card) => {
                    Entry::Tool(history_tool(Presentation::Notification(card)))
                }
                DaemonView::ToolFinished { presentation, .. } => {
                    Entry::Tool(history_tool(presentation))
                }
                DaemonView::HandoffEnded { end, .. } => {
                    Entry::Tool(history_tool(end.presentation(/*still_on*/ None)))
                }
                DaemonView::CompactionEnded { outcome, .. } => {
                    let ViewModelEvent::ToolFinished { presentation, .. } =
                        compact_finished_event(outcome)
                    else {
                        continue;
                    };
                    Entry::Tool(history_tool(presentation))
                }
                _ => continue,
            };
            rows.record(entry);
        }
        self.chat.earlier_reactions = std::mem::take(&mut rows.earlier_reactions);
        rows.into_entries()
    }
}

fn history_tool(presentation: Presentation) -> ToolEntry {
    ToolEntry::new(
        presentation,
        /*expanded*/ false,
        /*image*/ None,
        /*started_at*/ None,
    )
}
