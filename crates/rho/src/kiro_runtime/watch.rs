//! Whether Kiro runs the agent rho fenced, by what it says of a session.
//!
//! Kiro answers success to a session mode it does not know and falls back to
//! its own agent, with every tool. So a run takes no answer for it: it reads
//! what Kiro then says the session is on, before the first prompt and for as
//! long as the run lasts ([`FenceWatch::check`]).
//!
//! What Kiro sends on one connection can be about other sessions, such as a
//! sub-agent's, so what it said is kept by session.

use std::collections::{HashMap, HashSet};

use agent_client_protocol::v1::schema::SessionConfigOption;
use serde_json::Value;

use crate::acp_runtime::seen_options::SelectOption;

use super::{
    fence::{KiroFence, AGENT_ID},
    models::{AUTOPILOT_CONFIG_ID, MODE_CONFIG_ID},
};

/// Kiro runs a session on another agent than the one asked for, as it
/// knows none by that id. Sent about agents of the person's too.
const AGENT_NOT_FOUND: &str = "_kiro/customAgent/not_found";

/// The categories of tools a session has, all of them each time.
const TOOLS_CHANGED: &str = "_kiro/tools/didChange";

/// What Kiro said of each session on one connection.
#[derive(Default)]
pub(super) struct FenceWatch {
    sessions: HashMap<String, Told>,
}

#[derive(Default)]
struct Told {
    /// Kiro does not know the agent rho sent it.
    agent_not_found: bool,
    /// The latest categories of the session's tools.
    tool_tags: HashSet<String>,
}

impl FenceWatch {
    /// Takes in one notification of Kiro's, `method` with `params`.
    pub(super) fn hear(&mut self, method: &str, params: &Value) {
        let Some(session) = params["sessionId"].as_str() else {
            return;
        };
        match method {
            AGENT_NOT_FOUND if params["requestedAgent"] == AGENT_ID => {
                self.told(session).agent_not_found = true;
            }
            TOOLS_CHANGED => {
                let tags = params["tags"].as_array().into_iter().flatten();
                self.told(session).tool_tags = tags
                    .filter_map(|tag| tag["tag"].as_str().map(str::to_owned))
                    .collect();
            }
            _ => {}
        }
    }

    fn told(&mut self, session: &str) -> &mut Told {
        self.sessions.entry(session.to_owned()).or_default()
    }

    /// Fails unless Kiro runs `session`, whose select options are now
    /// `options`, on rho's agent, as `fence` has it.
    pub(super) fn check(
        &self,
        fence: KiroFence,
        session: &str,
        options: &[SessionConfigOption],
    ) -> Result<(), String> {
        let told = self.sessions.get(session);
        let current = |id: &str| {
            options
                .iter()
                .find(|option| option.id.to_string() == id)
                .and_then(SelectOption::read)
                .map(|option| option.current)
        };
        if told.is_some_and(|told| told.agent_not_found) {
            return Err(unfenced("Kiro did not take the agent Rho sent"));
        }
        match current(MODE_CONFIG_ID) {
            Some(mode) if mode == AGENT_ID => {}
            Some(mode) => return Err(unfenced(&format!("Kiro is on its agent `{mode}`"))),
            None => return Err(unfenced("Kiro does not say which agent it is on")),
        }
        // A build may offer no `autopilot`.
        if let Some(autopilot) = current(AUTOPILOT_CONFIG_ID) {
            if autopilot != fence.autopilot() {
                return Err(unfenced(&format!("Kiro's autopilot is `{autopilot}`")));
            }
        }
        let mut refused: Vec<_> = told
            .into_iter()
            .flat_map(|told| &told.tool_tags)
            .filter(|tag| !fence.admits_tool_tag(tag))
            .map(String::as_str)
            .collect();
        refused.sort_unstable();
        if !refused.is_empty() {
            return Err(unfenced(&format!(
                "Kiro has tools this mode does not allow ({})",
                refused.join(", ")
            )));
        }
        Ok(())
    }
}

/// `why` Kiro is not held to the run's permission mode, as a person reads it.
fn unfenced(why: &str) -> String {
    format!("kiro: stopped, as Rho's permission mode is not in force: {why}")
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;
