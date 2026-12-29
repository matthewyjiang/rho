use std::sync::Arc;

/// Live phase of a one-shot model request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OneShotPhase {
    WaitingForProvider,
    Thinking,
    Responding,
    RetryingProvider,
}

/// Latest display snapshot while a one-shot request is in flight.
///
/// `text` is the canonical assistant output so far. Reasoning never appears
/// here - only the phase moves to [`OneShotPhase::Thinking`]. Published through
/// a watch channel so a slow consumer keeps only the newest snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OneShotUpdate {
    pub phase: OneShotPhase,
    pub text: Arc<str>,
}

impl OneShotUpdate {
    pub(crate) fn new(phase: OneShotPhase, text: impl AsRef<str>) -> Self {
        Self {
            phase,
            text: Arc::from(text.as_ref()),
        }
    }
}
