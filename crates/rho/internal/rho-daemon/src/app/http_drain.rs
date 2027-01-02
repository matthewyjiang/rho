//! Draining the daemon's HTTP listeners as it stops, restarts or listens
//! elsewhere, so the calls under way are answered first.

use std::{
    future::Future,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use rho_sdk::CancellationToken;
use tokio::sync::{watch, Notify};

/// The calls under way, and the signal that tells each connection to close
/// after the call it serves.
pub(crate) struct Drain {
    calls: InFlight,
    begin: watch::Sender<bool>,
    /// Cancelled to end whatever settling left open, as the process goes on.
    pub(crate) over: CancellationToken,
}

impl Drain {
    pub(crate) fn new() -> Self {
        Self {
            calls: InFlight::default(),
            begin: watch::Sender::new(false),
            over: CancellationToken::new(),
        }
    }

    /// The calls under way, for a connection to count its calls in, or itself
    /// for as long as it may carry one.
    pub(crate) fn calls(&self) -> InFlight {
        self.calls.clone()
    }

    /// Resolves once draining began, so a connection closes after the call
    /// it serves and the client's next call lands on what serves next.
    pub(crate) fn began(&self) -> impl Future<Output = ()> + Send + 'static {
        let mut begin = self.begin.subscribe();
        async move { drop(begin.wait_for(|began| *began).await) }
    }

    /// Tells every connection to close after the call it serves, then waits
    /// for the calls under way, at most `timeout`. Returns how many are still
    /// under way: zero once they all ended.
    pub(crate) async fn settle(&self, timeout: Duration) -> usize {
        self.begin.send_replace(true);
        self.calls.drained(timeout).await;
        self.calls.count()
    }
}

/// The calls under way, which a drain waits for.
#[derive(Clone, Default)]
pub(crate) struct InFlight {
    count: Arc<AtomicUsize>,
    /// Wakes a drain each time a call ends.
    ended: Arc<Notify>,
}

/// One call under way, or a connection that may carry one, until dropped.
pub(crate) struct Call(InFlight);

impl InFlight {
    /// Counts a call under way until the returned guard drops.
    pub(crate) fn enter(&self) -> Call {
        self.count.fetch_add(1, Ordering::SeqCst);
        Call(self.clone())
    }

    fn count(&self) -> usize {
        self.count.load(Ordering::SeqCst)
    }

    /// Resolves once no call is under way, or after `timeout`.
    async fn drained(&self, timeout: Duration) {
        let _ = tokio::time::timeout(timeout, async {
            loop {
                let ended = self.ended.notified();
                if self.count() == 0 {
                    return;
                }
                ended.await;
            }
        })
        .await;
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        self.0.count.fetch_sub(1, Ordering::SeqCst);
        self.0.ended.notify_waiters();
    }
}
