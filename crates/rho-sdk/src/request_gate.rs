//! Host admission for the model requests a run makes.

use std::{fmt, future::Future, pin::Pin};

use crate::SessionId;

/// Future returned by [`ModelRequestGate::admit`].
pub type ModelRequestGateFuture<'a> = Pin<Box<dyn Future<Output = ModelRequestPermit> + Send + 'a>>;

/// Holds each model request a run makes until the host has capacity for it.
///
/// The runtime awaits [`Self::admit`] before every attempt of a provider
/// request, or of a compaction within a run, retries included. It drops the
/// permit it returns once that attempt ends, before any wait to retry. While
/// an attempt waits for its permit, the run still takes its commands and
/// serves its background jobs, and a cancel ends the wait. Hosts use it to
/// bound how many requests run at once across sessions. Implementors must:
///
/// - resolve once capacity frees, never on the request it admits, which
///   waits on the permit;
/// - stay cancel-safe: the runtime drops the future when the run is
///   cancelled, and a dropped wait must give back anything it took.
pub trait ModelRequestGate: Send + Sync {
    /// Whether speculative compaction can share the active turn's slot
    /// without queuing ahead of its next request. Defaults to serial work.
    fn can_share_turn(&self) -> bool {
        false
    }

    fn admit<'a>(&'a self, session_id: &'a SessionId) -> ModelRequestGateFuture<'a>;
}

/// Capacity a [`ModelRequestGate`] gave one attempt of a request or compaction. The
/// runtime holds it while the attempt runs and drops it after, which gives
/// back whatever it holds.
pub struct ModelRequestPermit {
    held: Option<Box<dyn Send>>,
}

impl ModelRequestPermit {
    /// A permit that holds nothing, for a request the host lets run without
    /// taking capacity.
    pub fn free() -> Self {
        Self { held: None }
    }

    /// A permit holding `capacity` until the attempt ends.
    pub fn holding(capacity: impl Send + 'static) -> Self {
        Self {
            held: Some(Box::new(capacity)),
        }
    }
}

impl fmt::Debug for ModelRequestPermit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ModelRequestPermit")
            .field("holds", &self.held.is_some())
            .finish()
    }
}

#[cfg(test)]
#[path = "request_gate_tests.rs"]
mod tests;
