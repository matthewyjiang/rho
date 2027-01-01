use rho_protocol::{AboutAct, PromptAbout, SearchLocation, SessionQueue, ToolCallId};

use super::{DaemonView, Entry, RuntimeModelView, Said, Spacing, Speaker, Transcript};

/// The target may precede the loaded window. Try these against each older
/// page, in order, so the last change to a post wins.
#[derive(Clone, Debug)]
pub(in crate::tui) enum Reaction {
    OnPost(String, Box<PromptAbout>),
    FromBot(Said),
    /// Keep the entry index stable after its mark moves to the target.
    Attached,
}

impl Reaction {
    pub(in crate::tui) fn fallback(&self) -> Option<Entry> {
        match self {
            Self::OnPost(text, _) => Some(Entry::Notice(text.clone())),
            Self::FromBot(said) => Some(Entry::Said(said.clone())),
            Self::Attached => None,
        }
    }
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

    fn defer_reaction(&mut self, reaction: Reaction) {
        self.earlier_reactions.push(self.len());
        self.record(Entry::Reaction(reaction));
    }

    /// Each page starts before the previous one. Apply the later marks last,
    /// leaving a standalone row where each unmatched reaction originally fell.
    pub(in crate::tui) fn place_reactions(
        &mut self,
        page: &mut Self,
        runtime: &RuntimeModelView,
        queue: &SessionQueue,
        more: bool,
    ) {
        let mut pending = std::mem::take(&mut self.earlier_reactions);
        let mut placed = Vec::new();
        pending.retain(|&at| {
            let Some(Entry::Reaction(reaction)) = self.get(at) else {
                return false;
            };
            match reaction {
                Reaction::OnPost(_, about) => {
                    if !page.mark(about, queue) {
                        return true;
                    }
                }
                Reaction::FromBot(said) => {
                    let Some(asked) = page.asked(runtime) else {
                        return true;
                    };
                    page.insert_after(said.clone(), Some(asked), runtime);
                }
                Reaction::Attached => return false,
            }
            self.entries_mut()[at] = Entry::Reaction(Reaction::Attached);
            placed.push(at);
            false
        });
        self.collapse_reactions(placed);
        if more {
            self.earlier_reactions = std::mem::take(&mut page.earlier_reactions);
            self.earlier_reactions
                .extend(pending.into_iter().map(|at| at + page.len()));
        }
    }

    /// The last message a person wrote, not necessarily the one that began the turn.
    pub(in crate::tui) fn insert_reaction(
        &mut self,
        said: Said,
        runtime: &RuntimeModelView,
        earlier: bool,
    ) {
        self.finish_streams();
        let asked = self.asked(runtime);
        if asked.is_none() && earlier {
            self.defer_reaction(Reaction::FromBot(said));
            return;
        }
        self.insert_after(said, asked, runtime);
    }

    fn insert_after(&mut self, said: Said, asked: Option<usize>, runtime: &RuntimeModelView) {
        let at = asked.map_or(self.len(), |index| index + 1);
        self.row_inserted(at);
        self.change_entries(|entries| {
            entries.insert(at, Entry::Said(said));
            Some(at)
        });
        if let (Some(index), Transcript::Chat(Spacing::Compact)) = (asked, runtime.transcript()) {
            self.lines_mut().invalidate_from(index);
        }
        self.close_rows();
    }

    fn asked(&self, runtime: &RuntimeModelView) -> Option<usize> {
        let channel = runtime
            .bot
            .as_ref()
            .is_some_and(|talk| talk.channel.is_some());
        self.entries().iter().rposition(|entry| match entry {
            Entry::User(_) => !channel,
            Entry::Said(said) => channel && said.by == Speaker::Other,
            _ => false,
        })
    }

    fn mark(&mut self, about: &PromptAbout, queue: &SessionQueue) -> bool {
        let Some(post) = target(about).and_then(|id| self.post_mut(id)) else {
            return false;
        };
        post.queued(queue);
        post.reaction = match &about.act {
            AboutAct::Reaction { emoji } => Some(emoji.clone()),
            _ => None,
        };
        true
    }

    pub(in crate::tui) fn show_about(
        &mut self,
        text: String,
        about: PromptAbout,
        queue: &SessionQueue,
        earlier: bool,
    ) {
        self.finish_streams();
        if is_reaction(&about) {
            if self.mark(&about, queue) {
                return;
            }
            if earlier && target(&about).is_some() {
                self.defer_reaction(Reaction::OnPost(text, Box::new(about)));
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
