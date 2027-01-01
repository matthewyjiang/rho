use rho_protocol::{AboutAct, PromptAbout, SearchLocation, SessionQueue, ToolCallId};

use super::{App, DaemonView, Entry, Said, Speaker};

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
}

impl App {
    pub(in crate::tui) fn show_about(&mut self, text: String, about: PromptAbout) {
        self.chat.finish_streams();
        if let Some(post) = target(&about).and_then(|id| self.chat.post_mut(id)) {
            post.queued(self.pending.queue());
            post.reaction = match about.act {
                AboutAct::Reaction { emoji } => Some(emoji),
                _ => None,
            };
            return;
        }
        if is_reaction(&about) {
            self.insert_entry(&Entry::Notice(text));
            return;
        }
        if matches!(about.act, AboutAct::Reply) {
            self.insert_entry(&Entry::Said(Said {
                name: String::new(),
                text: about.text,
                by: Speaker::Quote,
                post: None,
            }));
        }
        self.insert_entry(&Entry::User(text));
    }
}
