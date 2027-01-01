//! What a loaded session's turn lock guards, taken as a turn starts and
//! ends and for each change that must not fall between the two.

use rho_sdk::CancellationToken;

use super::{hold::Hold, kept_loaded, prompt_keys::PromptKeys, unload::Residency};

/// The state a session's turn lock guards.
pub(super) struct TurnSlot {
    pub(super) guest: Option<CancellationToken>,
    /// The turn a guarded steer can reach, from start through finish.
    pub(super) active: Option<rho_protocol::TurnId>,
    /// The cancel of the session's current or last turn. A prompt replaces
    /// it as its turn starts, and a cancel trips it and the session's
    /// handle, so a cancel never reaches a turn it did not see start. A
    /// turn that arms a T3 wake watcher replaces it once more as its run
    /// ends, so a later cancel still reaches its host calls.
    pub(super) cancel: CancellationToken,
    /// Whether a client stopped the session's current or last turn, which
    /// held the queue as it was then (see [`super::queue`]).
    pub(super) stopped: bool,
    /// The last turn's exchange was rejected. Results wait for a prompt,
    /// but live work still keeps the session loaded.
    pub(super) rejected: bool,
    /// The turn a switch to another runtime ended as it only waited to
    /// retry, which goes on where the switch leaves the session (see
    /// [`super::make_way`]).
    pub(super) makes_way: Option<rho_protocol::TurnId>,
    /// What the session's current or last turn runs, which decides what a
    /// prompt sent while it runs does. A prompt sets it as its turn starts.
    pub(super) kind: TurnKind,
    /// The turns prompts naming a key started, which a prompt sent again
    /// with the key answers as (see [`super::prompt_keys`]).
    pub(super) keys: PromptKeys,
    /// Whether the session is in use, idle, or unloaded, as the idle unload
    /// tracks it.
    pub(super) residency: Residency,
    /// What keeps it loaded, as the idle unload's sweeps found it.
    pub(super) kept: kept_loaded::KeptLoaded,
    /// What holds the session, if anything: neither a delete nor the idle
    /// unload takes a held session. Set and freed by [`super::hold::Held`].
    pub(super) hold: Option<Hold>,
    /// How many approved plans have switched the session's permission mode.
    /// The approval names the implementation turn's mode, so a mode change
    /// still waiting for the runtime when one lands is dropped (see
    /// `configure`).
    pub(super) plan_switches: u64,
    /// How many turns prompts have started.
    pub(super) prompts: u64,
    /// The prompted turn, as `prompts` counted it, whose `/compact` last
    /// reduced the conversation, which a
    /// [`rho_protocol::SessionChange::ModelAfterCompaction`] waits for.
    pub(super) compacted_prompt: Option<u64>,
}

impl TurnSlot {
    /// Of a session just opened, whose prompts sent before named `keys`.
    pub(super) fn new(keys: PromptKeys) -> Self {
        Self {
            guest: None,
            active: None,
            cancel: CancellationToken::new(),
            stopped: false,
            rejected: false,
            makes_way: None,
            kind: TurnKind::Prompt,
            keys,
            residency: Residency::InUse,
            kept: kept_loaded::KeptLoaded::default(),
            hold: None,
            plan_switches: 0,
            prompts: 0,
            compacted_prompt: None,
        }
    }
}

/// What a session's turn runs, as far as a prompt sent meanwhile goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TurnKind {
    /// A prompt: one sent meanwhile is refused as busy.
    Prompt,
    /// A T3 wake watcher's wait (see [`super::t3_wake`]), which the watch sets: one
    /// sent meanwhile, as T3 Code sends once restarted after its `rho acp`
    /// was killed, cancels the wait and runs once it ended, resuming it.
    WakeWait,
}
