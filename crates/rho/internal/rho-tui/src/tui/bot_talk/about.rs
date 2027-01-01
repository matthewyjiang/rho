use rho_protocol::{AboutAct, PromptAbout, SearchLocation, SessionQueue, ToolCallId};

use super::{DaemonView, Entry, RuntimeModelView, Said, Spacing, Speaker, Transcript};

/// The target may precede the loaded window. Try these against each older
/// page, in order, so the last change to a post wins.
pub(in crate::tui) enum Reaction {
    OnPost(String, Box<PromptAbout>),
    FromBot(Said),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) struct Post {
    id: ToolCallId,
    reaction: Option<String>,
    waiting: Option<AboutAct>,
}

impl Post {
    pub(super) fn new(id: ToolCallId) -> Self {
        Self {
            id,
            reaction: None,
            waiting: None,
        }
    }

    pub(in crate::tui) fn emoji(&self) -> Option<&str> {
        match &self.waiting {
            Some(AboutAct::Reaction { emoji }) => Some(emoji),
            Some(AboutAct::ReactionRemoved { .. }) => None,
            _ => self.reaction.as_deref(),
        }
    }

    pub(in crate::tui) fn queued(&mut self, queue: &SessionQueue) {
        self.waiting = queue
            .messages
            .iter()
            .rev()
            .filter_map(|m| m.about.as_deref())
            .find(|about| target(about) == Some(&self.id))
            .map(|about| about.act.clone());
    }
}

pub(super) fn is_reaction(about: &PromptAbout) -> bool {
    matches!(
        about.act,
        AboutAct::Reaction { .. } | AboutAct::ReactionRemoved { .. }
    )
}

fn target(about: &PromptAbout) -> Option<&ToolCallId> {
    match &about.message {
        SearchLocation::ToolCall { id } if is_reaction(about) => Some(id),
        _ => None,
    }
}

pub(in crate::tui) fn relate(views: &mut [DaemonView], about: Box<PromptAbout>) {
    for view in views {
        if let DaemonView::User(text) = view {
            *view = DaemonView::About(std::mem::take(text), about);
            break;
        }
    }
}

fn position(entries: &[Entry], id: &ToolCallId) -> Option<usize> {
    entries.iter().rposition(|entry| matches!(entry, Entry::Said(said) if said.post.as_ref().is_some_and(|post| post.id == *id)))
}

impl crate::tui::conversation::Conversation {
    pub(in crate::tui) fn shows_mark(&self, about: &PromptAbout) -> bool {
        target(about)
            .and_then(|id| position(self.entries(), id))
            .is_some()
    }

    /// Restore the saved mark when a waiting change is taken back.
    pub(in crate::tui) fn queue_marks(&mut self, previous: &SessionQueue, queue: &SessionQueue) {
        let old = &previous.messages;
        for id in old
            .iter()
            .chain(&queue.messages)
            .filter_map(|m| target(m.about.as_deref()?))
        {
            if let Some(post) = self.post_mut(id) {
                post.queued(queue);
            }
        }
    }

    fn post_mut(&mut self, id: &ToolCallId) -> Option<&mut Post> {
        let at = position(self.entries(), id)?;
        self.invalidate_from(at);
        let Entry::Said(said) = &mut self.entries_mut()[at] else {
            return None;
        };
        said.post.as_deref_mut()
    }

    /// The last message a person wrote, not necessarily the one that began the turn.
    pub(in crate::tui) fn insert_reaction(
        &mut self,
        said: Said,
        runtime: &RuntimeModelView,
        earlier: bool,
    ) {
        self.finish_streams();
        let entries = self.entries();
        let len = entries.len();
        let channel = runtime
            .bot
            .as_ref()
            .is_some_and(|talk| talk.channel.is_some());
        let asked = entries.iter().rposition(|entry| match entry {
            Entry::User(_) => !channel,
            Entry::Said(said) => channel && said.by == Speaker::Other,
            _ => false,
        });
        if asked.is_none() && earlier {
            self.earlier_reactions.push(Reaction::FromBot(said));
            return;
        }
        let at = asked.map_or(len, |index| index + 1);
        self.row_inserted(at);
        self.change_entries(|entries| {
            entries.insert(at, Entry::Said(said));
            Some(at)
        });
        // Compact chat drops the spacer above the reaction. Only its cached
        // layout changed: the message itself may already be in scrollback.
        if let (Some(index), Transcript::Chat(Spacing::Compact)) = (asked, runtime.transcript()) {
            self.lines_mut().invalidate_from(index);
        }
        // It no longer stands between the text before the call and after it.
        self.close_rows();
    }

    pub(in crate::tui) fn show_about(
        &mut self,
        text: String,
        about: PromptAbout,
        queue: &SessionQueue,
        earlier: bool,
    ) {
        self.finish_streams();
        if let Some(post) = target(&about).and_then(|id| self.post_mut(id)) {
            post.queued(queue);
            post.reaction = match about.act {
                AboutAct::Reaction { emoji } => Some(emoji),
                _ => None,
            };
            return;
        }
        if is_reaction(&about) {
            if earlier && target(&about).is_some() {
                self.earlier_reactions
                    .push(Reaction::OnPost(text, Box::new(about)));
            } else {
                self.record(Entry::Notice(text));
            }
            return;
        }
        if matches!(about.act, AboutAct::Reply) {
            self.record(Entry::Said(Said {
                name: String::new(),
                text: about.text,
                by: Speaker::Quote,
                post: None,
            }));
        }
        self.record(Entry::User(text));
    }
}
