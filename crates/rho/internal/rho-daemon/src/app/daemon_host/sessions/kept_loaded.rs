//! What keeps a loaded session from the idle unload (see `unload`), and the
//! log lines that say so of what kept one for long.

use std::time::Duration;

use rho_sdk::SessionId;
use tokio::time::Instant;

/// How long one thing keeps a session loaded before the log says so. Work
/// that ends within it is normal, and a line for each would fill the log.
const LONG: Duration = Duration::from_secs(60 * 60);

/// One thing that keeps a session loaded. The log prints the names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum KeptBy {
    /// A turn or a subagent writes the session.
    Turn,
    /// A settings change or a delete holds it.
    Hold,
    /// A guest link shares it.
    Guest,
    /// Background work its prompts started runs on or holds a result.
    BackgroundWork,
    /// Something has its runtime, as a turn, a settings change or a reload
    /// of its MCP servers, so nobody can tell whether background work runs.
    RuntimeInUse,
    /// A session it started or prompted has yet to tell it how that went,
    /// or told it and no turn has heard it.
    AwaitedWord,
    /// It owes its starter word of its work.
    OwedWord,
    /// A question of its own waits for its answer.
    OwnQuestion,
    /// The machine's bot has yet to get an approval it asked for.
    BotApproval,
    /// A message waits in it that the daemon runs by itself.
    Queue,
    /// A client follows it.
    Client,
    /// It is to be compacted before its provider's cache runs out.
    QuietCompaction,
}

/// What keeps one session loaded, as the sweeps found it.
#[derive(Default)]
pub(super) struct KeptLoaded(Vec<Kept>);

struct Kept {
    by: KeptBy,
    since: Instant,
    logged: bool,
}

/// What the log says of one thing that kept a session loaded for [`LONG`]:
/// once that it did, and once that it ended.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum KeptLong {
    Still { by: KeptBy, so_far: Duration },
    Ended { by: KeptBy, after: Duration },
}

impl KeptLoaded {
    /// A sweep at `now` found `by` keeping the session. What to log of it:
    /// a wait of days is two lines, however many turns the session takes
    /// meanwhile, as each thing counts by itself. While the runtime is in
    /// use, background work found before is taken to run on, but neither
    /// starts nor is logged. The use itself counts only when no turn or hold
    /// explains it, or once it was logged.
    pub(super) fn found(&mut self, by: &[KeptBy], now: Instant) -> Vec<KeptLong> {
        let mut log = Vec::new();
        let in_use = by.contains(&KeptBy::RuntimeInUse);
        let explained = by.contains(&KeptBy::Turn) || by.contains(&KeptBy::Hold);
        let counted = |by: KeptBy| by != KeptBy::RuntimeInUse || !explained;
        self.0.retain_mut(|kept| {
            let lasted = now.duration_since(kept.since);
            let found = by.contains(&kept.by) && counted(kept.by);
            // A use that was logged goes on until the runtime is free: a
            // turn or hold that joins it may only wait for it. Should that
            // turn get the runtime next, its time counts too.
            let goes_on = in_use
                && (kept.by == KeptBy::BackgroundWork
                    || kept.by == KeptBy::RuntimeInUse && kept.logged);
            let holds = found || goes_on;
            if !holds && kept.logged {
                log.push(KeptLong::Ended {
                    by: kept.by,
                    after: lasted,
                });
            } else if found && !kept.logged && lasted >= LONG {
                kept.logged = true;
                log.push(KeptLong::Still {
                    by: kept.by,
                    so_far: lasted,
                });
            }
            holds
        });
        for &by in by {
            if counted(by) && !self.0.iter().any(|kept| kept.by == by) {
                self.0.push(Kept {
                    by,
                    since: now,
                    logged: false,
                });
            }
        }
        log
    }
}

impl KeptLong {
    /// Logs it for session `session`.
    pub(super) fn log(&self, session: &SessionId) {
        match self {
            Self::Still { by, so_far } => {
                tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::kept_loaded", %session, ?by, minutes = so_far.as_secs() / 60, "session kept loaded");
            }
            Self::Ended { by, after } => {
                tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::kept_loaded", %session, ?by, minutes = after.as_secs() / 60, "session no longer kept loaded");
            }
        }
    }
}

#[cfg(test)]
#[path = "kept_loaded_tests.rs"]
mod tests;
