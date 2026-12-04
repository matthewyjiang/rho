//! Steering the running turn of a session an agent of another runtime runs.
//!
//! On ACP v2 a steer goes into the turn as another `session/prompt`, which
//! the agent inserts into the work it is busy with (see
//! `acp_runtime::v2::turns`). The session's turn opens a port into its run's
//! message inbox, the one background deliveries go through, and closes it
//! as the run ends; a steer outside a turn finds none. The steer shows as a
//! user message carrying its id once the agent took it, as a Rho session's
//! shows once it applies, and its person may withdraw it until the run sends
//! it. Whether the session steers at all is its capability table's say
//! ([`super::capabilities`]): its adapter must have answered ACP v2.

use std::{collections::HashMap, sync::Mutex};

use rho_protocol::{ContentBlock, ErrorCode, RpcError, SteerId, UnsteerOutcome};

use crate::{
    cli_runtime::{
        parent_messages::{ParentMessage, ParentMessageHandle, SteerProgress, SteerTicket},
        CliPrompt,
    },
    run_artifacts::AttachmentEvent,
};

/// What a steer says if its turn ends before the agent took it.
const UNDELIVERED: &str =
    "a steer was not delivered: the turn ended before the agent took it; send it again";

/// The session's steer port, open while one of its turns runs.
#[derive(Default)]
pub(super) struct AcpSteers(Mutex<Option<TurnPort>>);

/// One turn's port: its run's inbox, and the steers sent into it.
struct TurnPort {
    messages: ParentMessageHandle,
    steers: HashMap<String, SteerTicket>,
}

impl AcpSteers {
    /// A turn starts: steers reach its run through `messages` until it
    /// ends.
    pub(super) fn open(&self, messages: ParentMessageHandle) {
        *self.lock() = Some(TurnPort {
            messages,
            steers: HashMap::new(),
        });
    }

    /// The turn ended: no later steer reaches it.
    pub(super) fn close(&self) {
        *self.lock() = None;
    }

    /// Sends a person's steer into the running turn: the agent reads
    /// `content`, and clients see `shown` once it took it. Its id, or
    /// `NotSteerable` when no turn runs.
    pub(super) fn steer(
        &self,
        content: &CliPrompt,
        shown: Vec<ContentBlock>,
    ) -> Result<SteerId, RpcError> {
        let mut port = self.lock();
        let port = port.as_mut().ok_or_else(super::steer::not_steerable)?;
        let id = format!("acp-steer-{}", uuid::Uuid::new_v4());
        let shown = AttachmentEvent::Steered {
            steer: id.clone(),
            content: shown,
        };
        let (message, ticket) = ParentMessage::steer(
            content.blocks().to_vec(),
            vec![shown],
            UNDELIVERED.to_owned(),
        );
        port.messages.send_message(message).map_err(|refused| {
            RpcError::new(
                ErrorCode::SteerRefused,
                format!("could not steer session: {refused}"),
            )
        })?;
        port.steers.insert(id.clone(), ticket);
        Ok(SteerId::new(id))
    }

    /// Withdraws steer `id` if the run has yet to send it, and says what
    /// became of it; `NotSteerable` when no turn runs.
    pub(super) fn unsteer(&self, id: &SteerId) -> Result<UnsteerOutcome, RpcError> {
        let port = self.lock();
        let port = port.as_ref().ok_or_else(super::steer::not_steerable)?;
        let Some(ticket) = port.steers.get(id.as_str()) else {
            return Ok(UnsteerOutcome::NotFound);
        };
        Ok(match ticket.withdraw() {
            SteerProgress::Queued | SteerProgress::Withdrawn => UnsteerOutcome::Withdrawn,
            SteerProgress::Sent => UnsteerOutcome::Delivered,
            SteerProgress::Delivered => UnsteerOutcome::Applied,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<TurnPort>> {
        self.0.lock().expect("ACP steers")
    }
}

#[cfg(test)]
#[path = "acp_steer_tests.rs"]
mod tests;
