//! A prompt as its session takes it: what its turn runs, for whom, and
//! under which rights. The queue keeps it so its turn can start later as it
//! would have at once.

use rho_protocol::{
    ContentBlock, DaemonId, IdempotencyKey, MessageOrigin, PromptAuthor, PromptedBy, QueuedMessage,
    TurnId,
};
use rho_sdk::SessionId;
use serde::{Deserialize, Serialize};

use super::super::{
    grant::OpenWith, limit::SessionLimit, marks::Sender, prompt_keys::KeyDigest, LoadedSession,
};
use crate::app::daemon_host::wire::session_to_wire;
use rho_other_agents::ambient::Ambient;
use rho_sessions::{
    app::session_address::Addressed, caller_context::CallerContext, workspace::HooksSaid,
};

/// How much of a message's text a list of the queue shows. A tripwire, not
/// measured: a list shows one line, and every client gets the whole list on
/// each change.
const LISTED_CHARS: usize = 200;

/// Who sent a message, which says who else may read or remove it and whose
/// next message sets a held queue going.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::app::daemon_host) enum Owner {
    /// A person, through a client.
    Person,
    /// A session's agent, through session control.
    Session(Addressed),
    /// A linked machine that named no session.
    Machine(DaemonId),
    /// An agent that named no session, as one over `rho mcp serve`.
    Agent,
    /// The machine's bot, for whoever wrote in its channel, or for the work
    /// its person approved. It keeps what it owes itself, so its messages
    /// never wait here.
    Bot,
}

/// A prompt a session took. The daemon's queue file holds it as it is here,
/// never with the environment its client sent.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::app::daemon_host) struct Message {
    /// The turn it starts, which names it.
    pub(in crate::app::daemon_host::sessions) turn: TurnId,
    /// The turns that started for it and ended before they began it, which
    /// named it before, as a client that has not heard of `turn` still does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(in crate::app::daemon_host::sessions) earlier: Vec<TurnId>,
    /// The digest of its key, a random one when its client named none, so
    /// the row its turn saves always says which message it was.
    pub(in crate::app::daemon_host::sessions) key: KeyDigest,
    pub(in crate::app::daemon_host::sessions) content: Vec<ContentBlock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::app::daemon_host::sessions) about: Option<Box<rho_protocol::PromptAbout>>,
    pub(in crate::app::daemon_host::sessions) author: PromptAuthor,
    pub(in crate::app::daemon_host::sessions) owner: Owner,
    /// The session in whose shell the client that sent it ran, as with
    /// `rho run --detach`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::app::daemon_host::sessions) shell_of: Option<rho_protocol::SessionId>,
    /// Whether it goes back to a trigger's run, as it was sent
    /// ([`rho_sessions::app::triggers::Triggers::is_triggered`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(in crate::app::daemon_host::sessions) triggered: bool,
    /// Who wrote it, when the person did not.
    pub(in crate::app::daemon_host::sessions) written_by: Option<MessageOrigin>,
    /// What its turn may do through session control.
    pub(in crate::app::daemon_host::sessions) grant: CallerContext,
    pub(in crate::app::daemon_host::sessions) timeout_ms: Option<u64>,
    /// Whether its client may answer what the session asks.
    pub(in crate::app::daemon_host::sessions) answers: bool,
    /// Whether its client said that no person is there
    /// ([`rho_protocol::SessionPromptQuery::unattended`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(in crate::app::daemon_host::sessions) unattended: bool,
    /// Whether its client asked to keep it while the session is busy
    /// ([`rho_protocol::SessionPromptQuery::queue`]).
    pub(in crate::app::daemon_host::sessions) kept: bool,
    /// Whether the turn under way is to read it, if one is and it can
    /// ([`super::joins`]). The daemon's jobs keep it, not the queue's file: an
    /// earlier Rho sets a file aside for a field it does not know.
    ///
    /// NEXT_MAJOR(rho): keep Message::steers in the queue's file and remove TurnRecord::queued_steers.
    #[serde(skip)]
    pub(in crate::app::daemon_host::sessions) steers: bool,
    /// Whether the session that sent it registered for the notice of its
    /// turn's end, which the turn owes it after a restart too.
    pub(in crate::app::daemon_host::sessions) owed: bool,
    /// When it was sent, in unix milliseconds.
    #[serde(default)]
    pub(in crate::app::daemon_host::sessions) sent_ms: u64,
    /// What its client sent along: gone once the daemon ends, when the turn
    /// runs in what the session opened with.
    #[serde(skip)]
    pub(in crate::app::daemon_host::sessions) brought: Option<Brought>,
    /// The key itself, which the session that sent it may have registered
    /// for the notice of its turn's end (see `peer_wake`).
    #[serde(skip)]
    pub(in crate::app::daemon_host::sessions) claim: Option<IdempotencyKey>,
}

/// What a prompt brings besides its message.
#[derive(Clone)]
pub(in crate::app::daemon_host::sessions) struct Brought {
    pub(in crate::app::daemon_host::sessions) environment: Ambient,
    /// See [`OpenWith::hooks`].
    pub(in crate::app::daemon_host::sessions) hooks: HooksSaid,
}

impl Message {
    /// The session whose agent sent it, if it named itself.
    pub(in crate::app::daemon_host::sessions) fn prompter(&self) -> Option<&Addressed> {
        match &self.owner {
            Owner::Session(session) => Some(session),
            Owner::Person | Owner::Machine(_) | Owner::Agent | Owner::Bot => None,
        }
    }

    /// A grant that limits a turn is session control's: a person's client
    /// sends none.
    pub(in crate::app::daemon_host::sessions) fn sender(&self) -> Sender {
        match self.owner {
            Owner::Person => Sender::Person,
            Owner::Bot => Sender::SessionControl,
            _ if self.grant.is_root() => Sender::Person,
            Owner::Session(_) | Owner::Machine(_) | Owner::Agent => Sender::SessionControl,
        }
    }

    /// An agent's connection is no person's, though it may name no session.
    pub(in crate::app::daemon_host::sessions) fn prompted_by(&self) -> PromptedBy {
        match self.owner {
            Owner::Person => PromptedBy::Person,
            Owner::Session(_) | Owner::Machine(_) | Owner::Agent | Owner::Bot => PromptedBy::Agent,
        }
    }

    /// This daemon's session whose agent sent it, also one that only its
    /// shell names.
    pub(in crate::app::daemon_host::sessions) fn agent(&self) -> Option<rho_protocol::SessionId> {
        let named = self.prompter().and_then(Addressed::local);
        named
            .cloned()
            .map(session_to_wire)
            .or_else(|| self.shell_of.clone())
    }

    /// Whether no person may be there for its turn: its client said so, or
    /// it waited over a restart, which leaves nothing it brought.
    pub(in crate::app::daemon_host::sessions) fn has_nobody_there(&self) -> bool {
        self.unattended || self.brought.is_none()
    }

    /// A direct prompt from the owner gets channel news in the private chat.
    pub(in crate::app::daemon_host::sessions) fn asker(
        &self,
        session: &LoadedSession,
        limit: Option<&SessionLimit>,
    ) -> rho_bot::Asker {
        let direct = self.answers
            && !self.has_nobody_there()
            && limit.is_none()
            && self.written_by.is_none();
        if self.prompted_by() == PromptedBy::Person && (direct || session.channel().is_some()) {
            rho_bot::Asker::Owner
        } else {
            rho_bot::Asker::Other
        }
    }

    /// What its turn on `session` starts with.
    pub(in crate::app::daemon_host::sessions) fn opens_with(
        &self,
        session: &LoadedSession,
    ) -> OpenWith {
        let of_open = OpenWith::of_open(session, self.grant.clone());
        match self.brought.clone() {
            Some(Brought { environment, hooks }) => OpenWith {
                environment,
                hooks,
                ..of_open
            },
            None => of_open,
        }
    }

    /// Whether `turn` names it, now or before.
    pub(super) fn is_named(&self, turn: &TurnId) -> bool {
        self.turn == *turn || self.earlier.contains(turn)
    }

    /// The message as a list of the queue shows it.
    pub(super) fn listed(&self) -> QueuedMessage {
        let mut text = String::new();
        let mut attachments = 0;
        for block in &self.content {
            match block {
                ContentBlock::Text { text: block } => {
                    for word in block.split_whitespace() {
                        if text.len() > LISTED_CHARS * 4 {
                            break;
                        }
                        if !text.is_empty() {
                            text.push(' ');
                        }
                        text.push_str(word);
                    }
                }
                // The person did not write it.
                ContentBlock::Context { .. } => {}
                _ => attachments += 1,
            }
        }
        if let Some((end, _)) = text.char_indices().nth(LISTED_CHARS) {
            text.truncate(end);
            text.push('…');
        }
        let mut listed = QueuedMessage::new(
            self.turn.clone(),
            text,
            attachments,
            self.written_by
                .clone()
                .or_else(|| (self.owner != Owner::Person).then_some(MessageOrigin::Unknown)),
        );
        listed.about.clone_from(&self.about);
        match self.steers {
            true => listed.steering(),
            false => listed,
        }
    }
}

/// Who asks to read or remove a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) enum Asker {
    /// A person's client, which reaches every message.
    Person,
    /// A session of this daemon's, which reaches its own.
    Session(SessionId),
    /// A linked machine, which reaches what it and its sessions sent.
    Machine(DaemonId),
    /// An agent that names no session, which reaches none.
    Agent,
}

impl Asker {
    pub(super) fn reaches(&self, owner: &Owner) -> bool {
        match (self, owner) {
            (Self::Person, _) => true,
            (Self::Session(asker), Owner::Session(Addressed::Here(owner))) => asker == owner,
            (Self::Machine(asker), Owner::Machine(owner)) => asker == owner,
            (Self::Machine(asker), Owner::Session(Addressed::There(owner))) => {
                *asker == owner.machine
            }
            (Self::Session(_) | Self::Machine(_) | Self::Agent, _) => false,
        }
    }
}
