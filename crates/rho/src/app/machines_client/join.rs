//! Results of `rho machines link --all`, also read over ssh.
use rho_protocol::{DaemonIdentity, LinkedMachine, VouchRefusal};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// The longest `link --all` waits for the machine it joins through to
/// connect with this one before asking it.
//
// Tripwire: the supervisor reads a new link from its store within
// STORE_POLL (5 s) and dials it then, which takes milliseconds on
// loopback. A first dial that fails gives up within CONNECT_TIMEOUT
// (10 s) and one answer step (30 s, `mesh::dial_budget`), and the next try
// starts 2 seconds later (the supervisor's MIN_BACKOFF): 47 s. 60 s leaves
// that try 13 s, hundreds of times what one takes.
pub(in crate::app) const JOIN_WAIT: Duration = Duration::from_secs(60);

/// What `rho machines link TARGET --all` did, and `--json` prints: the link
/// with the machine TARGET names, then what came of each machine that one
/// is linked with.
#[derive(Debug, Serialize, Deserialize)]
pub(in crate::app) struct LinkedAll {
    /// The machine TARGET names.
    pub(in crate::app) machine: LinkedMachine,
    /// Whether the two were linked before.
    pub(in crate::app) already_linked: bool,
    #[serde(flatten)]
    pub(in crate::app) others: Others,
}

/// What came of linking with the machines another one is linked with.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Others {
    Asked {
        others: Vec<OtherMachine>,
    },
    /// They could not be asked for, as `error` says; the link with the
    /// machine itself stands.
    NotAsked {
        error: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct OtherMachine {
    /// The machine, as it names itself.
    pub(crate) machine: DaemonIdentity,
    #[serde(flatten)]
    pub(crate) result: OtherResult,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub(crate) enum OtherResult {
    Linked {
        link: Box<LinkedMachine>,
    },
    AlreadyLinked {
        link: Box<LinkedMachine>,
    },
    /// `message` names the machine, why, and what to do; `refusal` is why
    /// it made no link code, when that is what went wrong.
    NotLinked {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refusal: Option<VouchRefusal>,
        message: String,
    },
}
