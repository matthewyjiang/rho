//! What of a conversation its model cannot be sent, as a daemon session
//! reports it (`SessionReport::ProviderContext`): nothing, always. Every
//! turn hands off history its model cannot read before its first request
//! (`daemon_host/sessions/handoff.rs`), so the next request leaves nothing
//! out.
//!
//! The report keeps the shape TUIs of older builds read before a resume or
//! a send, which an empty one leaves to the daemon; the typed report it
//! answers beside it is converted from this one.
//!
//! NEXT_MAJOR(rho-protocol): remove `SessionReport::ProviderContext`, and
//! this report with it; the turn-start handoff keeps it empty.

use std::collections::BTreeSet;

use rho_sdk::model::ModelIdentity;
use serde::Serialize;

/// The legacy report's shape, which older TUIs read; all but `target` is
/// always empty, since no turn sends what its model cannot read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ProviderContextReport {
    /// The model the session's next request goes to.
    target: ModelIdentity,
    omitted: usize,
    omitted_kinds: Vec<String>,
    blocks: BTreeSet<u64>,
    source: Option<ModelIdentity>,
    can_compact: bool,
    source_selectable: bool,
}

impl ProviderContextReport {
    /// The report on a session whose next request goes to `target`.
    pub(crate) fn nothing_omitted(target: ModelIdentity) -> Self {
        Self {
            target,
            omitted: 0,
            omitted_kinds: Vec::new(),
            blocks: BTreeSet::new(),
            source: None,
            can_compact: false,
            source_selectable: false,
        }
    }
}

impl From<&ProviderContextReport> for rho_protocol::SessionProviderContextReport {
    fn from(report: &ProviderContextReport) -> Self {
        let model = |identity: &ModelIdentity| rho_protocol::ModelRef {
            provider: identity.provider.clone(),
            model: identity.model.clone(),
        };
        Self {
            target: model(&report.target),
            omitted_blocks: report.omitted as u64,
            omitted_kinds: report.omitted_kinds.clone(),
            omitted_block_ids: report
                .blocks
                .iter()
                .copied()
                .map(rho_protocol::ProviderContextBlockId)
                .collect(),
            source: report.source.as_ref().map(model),
            can_compact: report.can_compact,
            source_selectable: report.source_selectable,
        }
    }
}
