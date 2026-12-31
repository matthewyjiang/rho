//! One last good read and one in-flight refresh per source. Neither is
//! persisted: the old label-only disk snapshot cannot identify a login.

use std::future::Future;
use std::sync::{Arc, Mutex, Weak};

use rho_protocol::{LimitsOrigin, LimitsSample, LimitsSection};
use tokio::sync::OnceCell;

/// A private equality key, never a wire ID. A token rotation can miss the
/// cache, but a different login must never hit it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Binding {
    Machine,
    Credentials([u8; 32]),
}

pub(crate) struct Slot<T = Option<LimitsSection>> {
    cached: Mutex<Option<(Binding, LimitsSample)>>,
    active: Mutex<Weak<Refresh<T>>>,
}

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self {
            cached: Mutex::default(),
            active: Mutex::default(),
        }
    }
}

struct Refresh<T> {
    binding: Binding,
    result: OnceCell<T>,
}

impl Slot {
    pub(crate) fn last(&self, binding: Binding) -> Option<LimitsSample> {
        let cached = self.cached.lock().unwrap_or_else(|e| e.into_inner());
        let (_, sample) = cached.as_ref().filter(|(key, _)| *key == binding)?;
        let mut sample = sample.clone();
        sample.origin = LimitsOrigin::Cached;
        Some(sample)
    }

    pub(crate) fn remember(&self, binding: Binding, sample: &LimitsSample) {
        if !sample.partial {
            *self.cached.lock().unwrap_or_else(|e| e.into_inner()) =
                Some((binding, sample.clone()));
        }
    }
}

impl<T: Clone> Slot<T> {
    /// Concurrent clients can share a probe only for the same credentials.
    /// Never queue an unbounded backlog of subprocesses or OAuth refreshes.
    pub(crate) async fn refresh(
        &self,
        binding: Binding,
        fetch: impl Future<Output = T>,
    ) -> Result<T, Busy> {
        let request = {
            let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(request) = active.upgrade() {
                if request.binding != binding {
                    return Err(Busy);
                }
                request
            } else {
                let request = Arc::new(Refresh {
                    binding,
                    result: OnceCell::new(),
                });
                *active = Arc::downgrade(&request);
                request
            }
        };
        Ok(request.result.get_or_init(|| fetch).await.clone())
    }
}

#[derive(Debug)]
pub(crate) struct Busy;

#[cfg(test)]
#[path = "usage_limits_cache_tests.rs"]
mod tests;
