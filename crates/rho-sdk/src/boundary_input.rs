//! Host-owned input collected at synchronized runtime boundaries.
use tokio::sync::{mpsc, oneshot};

use crate::{Error, RunId, SessionId, UserInput};

/// The runtime checkpoint requesting pending host input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum InputBoundary {
    /// Before a provider request, after the preceding tool batch has settled.
    BeforeProvider,
    /// Before committing an end-turn response. An empty reply closes this run's
    /// delivery window; later arrivals belong to the host's idle queue. A steer
    /// makes the run leave this checkpoint, unanswered, for one more provider
    /// step. A host that holds it open for work of its own must therefore also
    /// wait for the run's next request.
    BeforeCompletion,
}

/// Runtime half of an opt-in, host-serviced boundary input channel.
///
/// Hosts retain notification policy and queues. The runtime knows neither the
/// source nor the meaning of these inputs. Install a fresh channel on an idle
/// session for each run and service requests alongside its event stream.
#[derive(Clone, Debug)]
pub struct BoundaryInputSource {
    sender: mpsc::Sender<BoundaryInputRequest>,
}

/// One checkpoint, identified independently of human steering and host questions.
/// Dropping the request fails the run rather than silently allowing completion.
pub struct BoundaryInputRequest {
    session_id: SessionId,
    run_id: RunId,
    boundary: InputBoundary,
    response: oneshot::Sender<BoundaryReply>,
}

impl std::fmt::Debug for BoundaryInputRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BoundaryInputRequest")
            .field("session_id", &self.session_id)
            .field("run_id", &self.run_id)
            .field("boundary", &self.boundary)
            .finish_non_exhaustive()
    }
}

pub(crate) enum BoundaryReply {
    Respond {
        input: Option<UserInput>,
        accepted: oneshot::Sender<()>,
    },
    FinishAfterTool(String),
    RespondOrEnd,
}

/// Creates a channel with room for the sole outstanding checkpoint of a run.
/// There is no notification capacity here: pending work stays in the host queues.
pub fn boundary_input_channel() -> (BoundaryInputSource, mpsc::Receiver<BoundaryInputRequest>) {
    let (sender, receiver) = mpsc::channel(1);
    (BoundaryInputSource { sender }, receiver)
}

impl BoundaryInputRequest {
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }
    pub fn run_id(&self) -> &RunId {
        &self.run_id
    }
    pub fn boundary(&self) -> InputBoundary {
        self.boundary
    }

    /// At [`InputBoundary::BeforeProvider`], request an empty successful reply
    /// instead of another provider step. Use only in place of `respond(None)`:
    /// leave later arrivals for the next run, but keep servicing checkpoints.
    ///
    /// This is advisory. Only a sole successful synchronous model tool call
    /// matching `call_id` with no other content or pending work qualifies.
    /// Otherwise (including at other boundaries) this acts like `respond(None)`.
    pub fn finish_after_tool(self, call_id: String) {
        let _ = self.response.send(BoundaryReply::FinishAfterTool(call_id));
    }

    /// At [`InputBoundary::BeforeProvider`], has nothing to add and lets the
    /// model end here: if it answers the next request without text or a tool
    /// call, that is its end of the turn rather than a failure to retry. Use
    /// only in place of `respond(None)`, once the run has done what it was for.
    ///
    /// [`InputBoundary::BeforeCompletion`] still follows, and the run completes
    /// with an empty reply; the empty answer isn't kept in history. An answer
    /// the provider cut short or refused is no such end. At other boundaries
    /// this acts like `respond(None)`.
    pub fn respond_or_end(self) {
        let _ = self.response.send(BoundaryReply::RespondOrEnd);
    }

    /// Hands the collected input to the runtime and waits for its acceptance.
    ///
    /// Sending is synchronous; the returned future waits for acknowledgement.
    /// This lets a host hold its publication gate through the reply send, then
    /// release that gate before awaiting acceptance.
    ///
    /// Returns false if the run disappeared, was cancelled or left the checkpoint
    /// for a steer before acceptance.
    /// Keep the drained batch reserved until this returns; restore it on false.
    /// Do not race this future against other host work after sending the reply.
    /// The runtime checkpoints nonempty input into `Session::history` before
    /// acknowledgement, without awaiting events or provider work. An accepted
    /// input remains recoverable through `Session::snapshot` if the run is then
    /// dropped or its event consumer disconnects. Disk persistence stays with
    /// the host, as with all SDK session commits.
    ///
    /// For `BeforeCompletion`, sending `None` is the finalization handoff. The
    /// host must leave arrivals after its collection snapshot for the next run.
    /// A steer that comes with the reply still applies at one more provider step,
    /// so keep serving until the run ends.
    ///
    /// Accepted input enters history as
    /// [`crate::model::Message::BoundaryInput`], not human input, and the run
    /// emits `RunEvent::BoundaryInputApplied`. Providers send its blocks as
    /// user-role content, so frame the internal origin in the body.
    pub fn respond(
        self,
        input: Option<UserInput>,
    ) -> impl std::future::Future<Output = bool> + Send {
        let (accepted, receiver) = oneshot::channel();
        let sent = self
            .response
            .send(BoundaryReply::Respond { input, accepted })
            .is_ok();
        async move { sent && receiver.await.is_ok() }
    }
}

impl BoundaryInputSource {
    pub(crate) async fn request(
        &self,
        session_id: &SessionId,
        run_id: &RunId,
        boundary: InputBoundary,
    ) -> Result<BoundaryReply, Error> {
        let (response, receiver) = oneshot::channel();
        self.sender
            .send(BoundaryInputRequest {
                session_id: session_id.clone(),
                run_id: run_id.clone(),
                boundary,
                response,
            })
            .await
            .map_err(|_| disconnected())?;
        receiver.await.map_err(|_| disconnected())
    }
}

fn disconnected() -> Error {
    Error::Interrupted {
        message: "boundary input host disconnected before acknowledging the checkpoint".into(),
        source: None,
    }
}

#[cfg(test)]
#[path = "boundary_input_tests.rs"]
mod tests;
