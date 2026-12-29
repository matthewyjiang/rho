//! Checks that agy runs a conversation on the agent rho wrote for it.
//!
//! agy goes on with its default agent when it does not take the one
//! `--agent` names (see `agent_file`), and tells its client nothing: only a
//! warning in its log names the agent. The warning is there when agy answers
//! `session/new`, before any prompt, and the log of a run whose agent it
//! took never names it: measured on every release from 1.5.0 to 1.6.2.
//! Besides a file it can't read, agy does so for an account whose Google
//! flags leave custom agents off (`enable-customization-kind-agent`).
//!
//! agy fixes a conversation's agent as it creates it. Reopening one keeps
//! that agent, whatever `--agent` says, and logs nothing. So a run records
//! the conversation it saw start on its agent, and one without that record
//! is not reopened.

use std::{
    io,
    path::{Path, PathBuf},
};

/// agy's own log of the run, which each of its processes starts over.
const LOG: &str = "agy-server.log";

/// The id of the conversation that started on rho's agent. Kept out of the
/// folder agy adds to its workspace.
const RECORD: &str = "agy-conversation";

/// The check of one run directory, which a daemon session's turns share.
pub(super) struct AgentCheck {
    log: PathBuf,
    record: PathBuf,
}

impl AgentCheck {
    /// The check of a run about to start in `run_dir`. An earlier run's log
    /// goes, so it can't answer for this one.
    pub(super) fn prepare(run_dir: &Path) -> io::Result<Self> {
        let log = run_dir.join(LOG);
        match std::fs::remove_file(&log) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        Ok(Self {
            log,
            record: run_dir.join(RECORD),
        })
    }

    /// Where agy must write its log.
    pub(super) fn log(&self) -> &Path {
        &self.log
    }

    /// agy, of `version`, just answered `session/new` with `conversation`:
    /// records it if it is on `agent`, else says why the run can't go on. A
    /// log that does not show the request is no evidence, so it is refused.
    pub(super) fn opened(
        &self,
        agent: &str,
        conversation: &str,
        version: Option<&str>,
    ) -> Result<(), String> {
        let agy = match version {
            Some(version) => format!("agy {version}"),
            None => "agy".to_owned(),
        };
        let log = std::fs::read(&self.log).unwrap_or_default();
        let log = String::from_utf8_lossy(&log);
        if log.contains(agent) {
            return Err(format!(
                "antigravity: {agy} did not use the agent rho wrote for this run, so rho stopped before any prompt. Try again. If it keeps failing, update rho and agy; Google may also have custom agents turned off for your account"
            ));
        }
        if !log.contains("session/new") {
            return Err(format!(
                "antigravity: rho could not confirm that {agy} runs the agent it wrote for this run, so it stopped before any prompt. Try again. If it keeps failing, update rho and agy"
            ));
        }
        std::fs::write(&self.record, conversation).map_err(|error| {
            format!("antigravity: could not record the run's agy conversation: {error}")
        })
    }

    /// Whether `conversation` is recorded as on rho's agent.
    pub(super) fn may_reopen(&self, conversation: &str) -> Result<(), String> {
        match std::fs::read_to_string(&self.record) {
            Ok(recorded) if recorded == conversation => Ok(()),
            _ => Err(
                "antigravity: rho can't confirm that this conversation runs on the agent it wrote, so it can't continue. The transcript stays; start a new session to go on"
                    .into(),
            ),
        }
    }
}

#[cfg(test)]
#[path = "agent_check_tests.rs"]
mod tests;
