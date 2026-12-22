//! What Kiro tells of a session besides ACP's own updates: a
//! `session_info_update` whose `_meta.kiro` has a `kind`.

use std::collections::HashMap;

use agent_client_protocol::v1::schema::{Meta, SessionUpdate};
use serde_json::Value;

use crate::{
    acp_runtime::steering::Fate, cli_runtime::stream_effect::StreamEffect,
    run_artifacts::AttachmentEvent,
};

#[derive(Default)]
pub(super) struct SessionNews {
    /// By the id Kiro queued each message under.
    steers: HashMap<String, Fate>,
    /// How full the context is, as Kiro last said.
    context_percent: Option<f64>,
}

impl SessionNews {
    /// Takes in one notification of Kiro's, `method` with `params`.
    pub(super) fn hear(&mut self, method: &str, params: &Value) {
        let news = &params["update"]["_meta"]["kiro"];
        let (true, Some(kind)) = (method == "session/update", news["kind"].as_str()) else {
            return;
        };
        match kind {
            "steering_injected" => {
                if let Some(id) = news["messageId"].as_str() {
                    self.steers.insert(id.to_owned(), Fate::Injected);
                }
            }
            // Sent as a turn ends, and of messages it injected too.
            "steering_cleared" => {
                let ids = news["messageIds"].as_array().into_iter().flatten();
                for id in ids.filter_map(Value::as_str) {
                    self.steers.entry(id.to_owned()).or_insert(Fate::Dropped);
                }
            }
            "context_usage" => {
                self.context_percent = news["usagePercentage"].as_f64().or(self.context_percent);
            }
            _ => {}
        }
    }

    pub(super) fn steer_fate(&self, id: &str) -> Option<Fate> {
        self.steers.get(id).copied()
    }

    /// The usage `update` reports, as a line of the transcript: Kiro counts
    /// credits and how full the context is, and neither tokens nor dollars,
    /// which are all rho's usage holds. It comes once a turn, near its end.
    pub(super) fn usage(&self, update: &SessionUpdate) -> Vec<StreamEffect> {
        let SessionUpdate::SessionInfoUpdate(info) = update else {
            return Vec::new();
        };
        let Some(credits) = info.meta.as_ref().and_then(credits) else {
            return Vec::new();
        };
        let context = match self.context_percent {
            Some(percent) => format!(", {percent:.0}% of its context full"),
            None => String::new(),
        };
        vec![StreamEffect::Attachment(AttachmentEvent::Notice(format!(
            "kiro reports {credits:.2} credits used{context}"
        )))]
    }
}

/// The credits a `session_usage` reports.
fn credits(meta: &Meta) -> Option<f64> {
    let news = meta.get("kiro")?;
    if news["kind"] != "session_usage" {
        return None;
    }
    let used = news["credits"].as_array()?;
    let credits = used.iter().filter(|used| used["unit"] == "credit");
    credits.map(|used| used["usage"].as_f64()).sum()
}

#[cfg(test)]
#[path = "session_news_tests.rs"]
mod tests;
