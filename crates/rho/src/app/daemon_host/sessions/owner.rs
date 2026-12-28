//! Which session's delete takes a loaded session with it: the delete
//! unloads such a session first, so the store can delete its file too.

use rho_sdk::SessionId;

use super::open::Opening;

/// The session whose delete takes a loaded session with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Owner {
    /// A fork's: the session it forks (see `fork.rs`).
    Forked(SessionId),
    /// A subagent's, which a person reopened: the session that started it.
    Delegated(SessionId),
}

impl Owner {
    /// The owner of the session `opening` opens, if one has it.
    pub(super) fn of(opening: &Opening) -> anyhow::Result<Option<Self>> {
        Ok(match opening {
            Opening::Fork(parent) => Some(Self::Forked(SessionId::from_string(parent.id())?)),
            Opening::Saved(stored) => match stored.forked_from()? {
                Some(parent) => Some(Self::Forked(SessionId::from_string(&parent.id)?)),
                None => stored
                    .subagent_parent()?
                    .map(|parent| SessionId::from_string(&parent.id).map(Self::Delegated))
                    .transpose()?,
            },
            Opening::New { .. } => None,
        })
    }

    pub(super) fn session(&self) -> &SessionId {
        match self {
            Self::Forked(session) | Self::Delegated(session) => session,
        }
    }

    /// The session that started the subagent, for a subagent's.
    pub(super) fn subagent_of(&self) -> Option<&SessionId> {
        match self {
            Self::Delegated(session) => Some(session),
            Self::Forked(_) => None,
        }
    }
}
