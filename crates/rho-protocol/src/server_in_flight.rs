//! The requests a connection read and has not answered yet, by method, and
//! which of them it still waits for once the daemon's shutdown closes it:
//! a call that changes something for as long as it takes, one that only
//! reads for [`READ_GRACE`].

use std::{
    collections::BTreeMap,
    future::Future,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    time::Duration,
};

use tokio::{sync::watch, task::JoinSet, time::Instant};

use crate::{server_effect::Effect, server_outbox::Outbox, ErrorCode, RpcError};

/// How long a connection the daemon's shutdown closes waits for its calls
/// that only read, before it answers them [`ErrorCode::DaemonStopping`].
//
// Chosen, not measured: a client asks again within a second of a restart, so
// waiting longer for an answer costs it more than asking the next daemon. It
// must leave most of the turns' drain budget (`DRAIN_TIMEOUT`, 4 s from the
// stop request, in the daemon's `sessions/stop.rs`), as `CLOSE_GRACE` does.
// docs/protocol.md gives it to clients.
pub(crate) const READ_GRACE: Duration = Duration::from_secs(1);

/// What a connection that the daemon's shutdown closes had not answered
/// after a second ([`crate::HostService::closing_slowly`]), by method and
/// never with a request's params.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SlowClose {
    /// The calls that only read, which it gave up on, each answered
    /// [`ErrorCode::DaemonStopping`]. What such a call left running on a
    /// blocking thread still runs.
    pub abandoned: Vec<String>,
    /// The calls that may change something, which it still waits for,
    /// however long they take.
    pub waiting: Vec<String>,
}

/// One connection's calls: their tasks, and which requests they have yet to
/// answer.
#[derive(Default)]
pub(crate) struct Calls {
    pub(crate) tasks: JoinSet<()>,
    pub(crate) in_flight: Arc<InFlight>,
}

/// The requests a connection has yet to answer.
#[derive(Default)]
pub(crate) struct InFlight {
    next: AtomicU64,
    unanswered: Mutex<BTreeMap<u64, (String, Effect)>>,
    /// Set once the connection waits for no more calls that only read.
    reads_abandoned: watch::Sender<bool>,
    /// Set by then too, if it still waited for calls that change something.
    waited: Mutex<Option<Waited>>,
}

/// The calls a closing connection waited for longer than [`READ_GRACE`].
#[derive(Debug)]
pub(crate) struct Waited {
    shutdown: Instant,
    /// How many ended since, by method, and how long after the shutdown the
    /// last did.
    pub(crate) calls: BTreeMap<String, (usize, Duration)>,
}

impl InFlight {
    /// Counts a request for `method` as unanswered until the returned
    /// [`Unanswered`] drops.
    pub(crate) fn track(self: &Arc<Self>, method: String, effect: Effect) -> Unanswered {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.lock().insert(id, (method, effect));
        Unanswered {
            id,
            effect,
            in_flight: Arc::clone(self),
        }
    }

    /// `call`, dropped part-way if it only reads and the connection waits
    /// for it no more, or `outbox` has no writer left to send its answer. One
    /// that may change something always runs to its end.
    pub(crate) fn run(
        self: &Arc<Self>,
        effect: Effect,
        outbox: &Outbox,
        call: impl Future<Output = ()> + Send,
    ) -> impl Future<Output = ()> + Send {
        let in_flight = Arc::clone(self);
        let outbox = outbox.clone();
        async move {
            match effect {
                Effect::Changes => {
                    // It may go on after its answer, which alone the writer
                    // waits for.
                    drop(outbox);
                    call.await;
                }
                Effect::Reads => {
                    let mut abandoned = in_flight.reads_abandoned.subscribe();
                    tokio::select! {
                        biased;
                        () = call => {}
                        _ = abandoned.wait_for(|abandoned| *abandoned) => {}
                        () = outbox.closed() => {}
                    }
                }
            }
        }
    }

    /// Gives the calls that only read [`READ_GRACE`] from now, then abandons
    /// them. What the connection had not answered by then, if anything.
    pub(crate) async fn abandon_slow_reads(&self) -> Option<SlowClose> {
        let shutdown = Instant::now();
        tokio::time::sleep(READ_GRACE).await;
        let mut slow = SlowClose::default();
        {
            let unanswered = self.lock();
            for (method, effect) in unanswered.values() {
                match effect {
                    Effect::Reads => slow.abandoned.push(method.clone()),
                    Effect::Changes => slow.waiting.push(method.clone()),
                }
            }
            if !slow.waiting.is_empty() {
                *self.waited() = Some(Waited {
                    shutdown,
                    calls: BTreeMap::new(),
                });
            }
        }
        self.reads_abandoned.send_replace(true);
        (slow != SlowClose::default()).then_some(slow)
    }

    /// What the connection waited for, once it answered every call.
    pub(crate) fn take_waited(&self) -> Option<Waited> {
        self.waited().take()
    }

    fn waited(&self) -> MutexGuard<'_, Option<Waited>> {
        self.waited.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<u64, (String, Effect)>> {
        self.unanswered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// A request a connection read and has not answered, until this drops.
pub(crate) struct Unanswered {
    id: u64,
    effect: Effect,
    in_flight: Arc<InFlight>,
}

impl Unanswered {
    /// What to answer the request when its call ended without an answer:
    /// the connection abandoned it, or its handler panicked.
    pub(crate) fn why(&self) -> RpcError {
        match self.effect {
            Effect::Reads if *self.in_flight.reads_abandoned.borrow() => RpcError::new(
                ErrorCode::DaemonStopping,
                "the daemon is stopping or restarting; ask again once one answers",
            ),
            Effect::Reads | Effect::Changes => RpcError::new(
                ErrorCode::InternalError,
                "the daemon failed while handling this request",
            ),
        }
    }
}

impl Drop for Unanswered {
    fn drop(&mut self) {
        let ended = self.in_flight.lock().remove(&self.id);
        if let (Some((method, Effect::Changes)), Some(waited)) =
            (ended, &mut *self.in_flight.waited())
        {
            let (calls, last) = waited.calls.entry(method).or_default();
            *calls += 1;
            *last = waited.shutdown.elapsed();
        }
    }
}

#[cfg(test)]
#[path = "server_in_flight_tests.rs"]
mod tests;
