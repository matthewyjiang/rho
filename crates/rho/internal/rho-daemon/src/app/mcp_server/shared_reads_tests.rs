use std::sync::{
    atomic::{AtomicUsize, Ordering},
    mpsc,
};

use pretty_assertions::assert_eq;
use rho_providers::credentials::{CredentialResult, CredentialStore};
use serde::{Deserialize, Serialize};
use tempfile::TempDir;

use super::*;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Read(usize);

impl StoredSet for Read {
    const ACCOUNT: &'static str = "test";
    const WHAT: &'static str = "test reads";
}

/// A store whose reads each say they began, with what lets them go, and
/// return how many began before.
struct SlowStore {
    began: tokio::sync::mpsc::UnboundedSender<mpsc::Sender<()>>,
    reads: AtomicUsize,
}

impl CredentialStore for SlowStore {
    fn get_secret(&self, _: &str) -> CredentialResult<Option<String>> {
        let before = self.reads.fetch_add(1, Ordering::SeqCst);
        let (go, wait) = mpsc::channel();
        self.began.send(go).unwrap();
        wait.recv().unwrap();
        Ok(Some(before.to_string()))
    }

    fn set_secret(&self, _: &str, _: &str) -> CredentialResult<()> {
        unreachable!("only read")
    }

    fn delete_secret(&self, _: &str) -> CredentialResult<bool> {
        unreachable!("only read")
    }
}

type Begun = tokio::sync::mpsc::UnboundedReceiver<mpsc::Sender<()>>;

/// The reads of a [`SlowStore`], and each that begins.
fn slow_reads() -> (SharedReads<Read>, Begun, TempDir) {
    let (began, begun) = tokio::sync::mpsc::unbounded_channel();
    let store = Arc::new(SlowStore {
        began,
        reads: AtomicUsize::default(),
    });
    let locks = TempDir::new().unwrap();
    let accounts = Accounts::at(store, locks.path().to_owned());
    (
        SharedReads::new(ServerLog::Stderr("test"), accounts),
        begun,
        locks,
    )
}

// Covers: however many requests ask while the store is slow, one more read
// answers them all, those that went away included, and it begins after they
// asked, so none is answered from before a token was revoked.
// Owner: the shared token reads.
#[tokio::test]
async fn requests_that_wait_share_one_read_that_begins_after_they_asked() {
    let (reads, mut begun, _locks) = slow_reads();
    let first = reads.load_fresh();
    tokio::pin!(first);
    assert!(futures_util::poll!(&mut first).is_pending());
    let first_goes = begun.recv().await.unwrap();
    let mut later: Vec<_> = (0..10).map(|_| Box::pin(reads.load_fresh())).collect();
    for read in &mut later {
        assert!(futures_util::poll!(read).is_pending());
    }
    later.truncate(3);

    first_goes.send(()).unwrap();
    let mut answers = vec![first.await.unwrap()];
    begun.recv().await.unwrap().send(()).unwrap();
    for read in later {
        answers.push(read.await.unwrap());
    }
    assert_eq!(answers, [Read(0), Read(1), Read(1), Read(1)]);
}

// Covers: a read that hangs, as behind a keychain's dialog, does not keep
// every later request waiting with it.
// Owner: the shared token reads.
#[tokio::test]
async fn a_read_that_hangs_holds_up_the_next_only_for_a_while() {
    let (reads, mut begun, _locks) = slow_reads();
    let hanging = reads.load_fresh();
    tokio::pin!(hanging);
    assert!(futures_util::poll!(&mut hanging).is_pending());
    let hanging_goes = begun.recv().await.unwrap();
    let next = reads.load_fresh();
    tokio::pin!(next);
    assert!(futures_util::poll!(&mut next).is_pending());

    tokio::time::pause();
    tokio::time::advance(READ_PATIENCE).await;
    tokio::time::resume();
    begun.recv().await.unwrap().send(()).unwrap();
    assert_eq!(next.await.unwrap(), Read(1));
    hanging_goes.send(()).unwrap();
    assert_eq!(hanging.await.unwrap(), Read(0));
}

// Covers: a read that hangs, as at a keychain's dialog, is a problem while it
// does, though it neither fails nor returns, and none once it returns.
// Owner: the shared token reads, which the daemon's status asks.
#[tokio::test(start_paused = true)]
async fn a_store_that_does_not_answer_is_a_problem_until_it_does() {
    let (reads, mut begun, _locks) = slow_reads();
    let mut problem = reads.problem();
    let watching = tokio::spawn(Arc::new(reads).watch("tests", READ_PATIENCE));

    let goes = begun.recv().await.unwrap();
    assert_eq!(*problem.borrow(), None);
    tokio::time::advance(READ_PATIENCE).await;
    problem.wait_for(Option::is_some).await.unwrap();

    goes.send(()).unwrap();
    problem.wait_for(Option::is_none).await.unwrap();
    watching.abort();
}
