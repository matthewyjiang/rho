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
    /// The last turn's end, while a lookup may still mark the session for it.
    pub(super) settling: Option<super::marks::Settling>,
    /// Whether a client stopped the session's current or last turn, which
    /// held the queue as it was then (see [`super::queue`]).
    pub(super) stopped: bool,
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
