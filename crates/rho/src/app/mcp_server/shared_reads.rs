//! Reading a stored set for many requests at once, as a server does that
//! checks a bearer token on each. However many ask, one read runs and at most
//! one more waits for it, whose result all that wait share. So whoever sends
//! made-up tokens queues no reads before a device's. A read asked for is not
//! undone when its request goes away, so reads of their own would pile up.
//!
//! A read that does not return, as one behind a keychain's dialog nobody
//! answers, holds up the next only for [`READ_PATIENCE`], and the log says so.
//!
//! Each result is as fresh as a read of the request's own: it was read after
//! the request asked.

use std::{
    fmt,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use rho_providers::credentials::CredentialError;
use tokio::{
    sync::{watch, Semaphore},
    time::timeout,
};

use super::token_store::{Accounts, StoredSet};
use crate::app::{http_refusal_log::RefusalLog, server_log::ServerLog};

/// How long a read holds up the next one.
//
// A read takes 0.52 ms through gnome-keyring (`daemon_http::server`'s
// `RECHECK_INTERVAL`), and rho gives up on one on Linux after 2 s, so only a
// read that hangs, or waits for a person at a keychain's dialog, takes this
// long.
pub(crate) const READ_PATIENCE: Duration = Duration::from_secs(5);

/// The most reads under way at once, each on a blocking thread: one, and those
/// past [`READ_PATIENCE`]. With this many hanging, the store is taken not to
/// answer at all, and the next waits for one to return.
//
// A tripwire, not a measurement: one read at a time is the rule. Each set has
// its own, so the bridge, with its tokens and links, has at most 16 threads
// in reads, of the 512 tokio allows for blocking work.
const MAX_READS: usize = 8;

/// A read's result, once it has one.
type Outcome<S> = Option<Result<S, SharedError>>;

/// Why a read failed, for each that shared it. It says all of the error,
/// which quotes nothing the store holds ([`super::token_store::load`]).
#[derive(Clone, Debug)]
pub(crate) struct SharedError(Arc<anyhow::Error>);

impl fmt::Display for SharedError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:#}", self.0)
    }
}

impl std::error::Error for SharedError {}

impl SharedError {
    /// Why the store itself could not be read, as when it is locked; `None`
    /// when what it holds does not read.
    pub(crate) fn unavailable(&self) -> Option<&str> {
        match self.0.downcast_ref()? {
            CredentialError::StoreUnavailable(why) => Some(why),
            CredentialError::InvalidData(_) => None,
        }
    }
}

/// The reads of one set from one store.
pub(crate) struct SharedReads<S> {
    accounts: Accounts,
    /// The read that has yet to begin, which whoever asks now shares.
    next: Arc<Mutex<Option<watch::Receiver<Outcome<S>>>>>,
    /// Held by the read that runs, for at most [`READ_PATIENCE`].
    turn: Arc<tokio::sync::Mutex<()>>,
    /// [`MAX_READS`] permits, one held by each read until it returns.
    under_way: Arc<Semaphore>,
    /// Reads past [`READ_PATIENCE`].
    overdue: Arc<RefusalLog>,
}

impl<S: StoredSet + Clone + Send + Sync + 'static> SharedReads<S> {
    /// The reads a server that logs to `log` makes from `accounts`.
    pub(crate) fn new(log: ServerLog, accounts: Accounts) -> Self {
        Self {
            accounts,
            next: Arc::default(),
            turn: Arc::default(),
            under_way: Arc::new(Semaphore::new(MAX_READS)),
            overdue: Arc::new(RefusalLog::new(log, "slow reads of the credential store")),
        }
    }

    /// [`Accounts::load_fresh`], shared with whoever else asks meanwhile.
    pub(crate) async fn load_fresh(&self) -> anyhow::Result<S> {
        let mut read = self.next_read();
        let outcome = read
            .wait_for(Option::is_some)
            .await
            .map_err(|_| anyhow::anyhow!("reading the {} was cut short", S::WHAT))?;
        match &*outcome {
            Some(Ok(set)) => Ok(set.clone()),
            Some(Err(error)) => Err(error.clone().into()),
            None => unreachable!("waited for an outcome"),
        }
    }

    /// The read that has yet to begin, asked for if none was.
    fn next_read(&self) -> watch::Receiver<Outcome<S>> {
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(read) = &*next {
            return read.clone();
        }
        let (done, read) = watch::channel(None);
        *next = Some(read.clone());
        let (accounts, next, turn, under_way, overdue) = (
            self.accounts.clone(),
            Arc::clone(&self.next),
            Arc::clone(&self.turn),
            Arc::clone(&self.under_way),
            Arc::clone(&self.overdue),
        );
        tokio::spawn(async move {
            let turn = turn.lock().await;
            let _under_way = under_way.acquire().await;
            // It begins: whoever asks from now on needs a later one.
            next.lock().unwrap_or_else(PoisonError::into_inner).take();
            let reading = accounts.load_fresh();
            tokio::pin!(reading);
            let in_time = timeout(READ_PATIENCE, &mut reading).await;
            if in_time.is_err() {
                overdue.log(format_args!(
                    "reading the {} from the credential store has taken over {READ_PATIENCE:?}; {} of at most {MAX_READS} reads under way",
                    S::WHAT,
                    MAX_READS - under_way.available_permits(),
                ));
            }
            drop(turn);
            let outcome = match in_time {
                Ok(outcome) => outcome,
                Err(_) => reading.await,
            };
            done.send_replace(Some(outcome.map_err(|error| SharedError(Arc::new(error)))));
        });
        read
    }
}

#[cfg(test)]
#[path = "shared_reads_tests.rs"]
mod tests;
