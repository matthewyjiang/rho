//! Each forge host's line ([`Lines`]): the reads that wait for the host, and
//! the task that makes them, one batch after another. All that wait go
//! together, then the poll when its pass is due, then all that wait by then,
//! so neither starves the other. A slow host holds up only its own line.

use std::{
    collections::{HashMap, HashSet},
    hash::Hash,
    sync::{Arc, Mutex, PoisonError},
};

use tokio::{sync::oneshot, task::JoinHandle};

use super::{
    model::{BranchId, Budget, FetchPlan, Found, PrId},
    reader::Reader,
    reads::{read_into, Read, Reads},
    service::Shared,
};

/// Every host's line, by host.
#[derive(Default)]
pub(super) struct Lines(Mutex<Hosts>);

#[derive(Default)]
struct Hosts {
    lines: HashMap<String, Line>,
    /// The daemon stops: nothing is read any more.
    stopped: bool,
}

/// What waits for one host.
#[derive(Default)]
struct Line {
    asks: Vec<Ask>,
    poll: Option<Poll>,
    /// What reads the host while anything waits for it.
    task: Option<JoinHandle<()>>,
}

/// A read outside the poll, and who waits for its answer.
struct Ask {
    want: Want,
    /// When it was asked for, in unix milliseconds.
    now: u64,
    answer: oneshot::Sender<Answer>,
}

/// What a read outside the poll asks.
pub(super) enum Want {
    Detail(PrId),
    /// The pull request of a branch, in full.
    Branch(BranchId),
}

/// What the batch an [`Ask`] went in learned.
pub(super) struct Answer {
    /// Without what a paused host was not asked.
    pub(super) reads: Arc<Reads>,
    /// What the batch was read as of, in unix milliseconds.
    pub(super) at: u64,
    /// The host's budget, when it was paused as the batch ended.
    pub(super) paused: Option<Budget>,
}

/// A poll pass that waits.
struct Poll {
    now: u64,
    /// Dropped once the pass ends.
    done: oneshot::Sender<()>,
}

impl Shared {
    /// What `host` answers to `want`, asked for at `now`, in a batch that
    /// starts after this call; `None` once the daemon stops.
    pub(super) async fn ask(self: &Arc<Self>, host: &str, want: Want, now: u64) -> Option<Answer> {
        let (answer, answered) = oneshot::channel();
        self.join_line(host, |line| line.asks.push(Ask { want, now, answer }));
        answered.await.ok()
    }

    /// Makes one poll pass over `host` at `now`, and returns once it ended.
    /// At once when another pass waits already, which will read all that is
    /// due then, so the passes of a host that hangs do not pile up.
    pub(super) async fn poll(self: &Arc<Self>, host: &str, now: u64) {
        let (done, ended) = oneshot::channel();
        self.join_line(host, |line| {
            line.poll.get_or_insert(Poll { now, done });
        });
        // It is never sent, only dropped.
        let _ = ended.await;
    }

    /// Ends every read under way, and answers none from now on.
    pub(super) fn stop_reading(&self) {
        let mut hosts = self.lines.0.lock().unwrap_or_else(PoisonError::into_inner);
        hosts.stopped = true;
        for (_, line) in hosts.lines.drain() {
            if let Some(task) = line.task {
                task.abort();
            }
        }
    }

    fn join_line(self: &Arc<Self>, host: &str, join: impl FnOnce(&mut Line)) {
        let mut hosts = self.lines.0.lock().unwrap_or_else(PoisonError::into_inner);
        if hosts.stopped {
            return;
        }
        let line = hosts.lines.entry(host.to_owned()).or_default();
        join(line);
        // One that ended without clearing this has panicked.
        if line.task.as_ref().is_none_or(JoinHandle::is_finished) {
            let serving = Arc::clone(self).serve(host.to_owned());
            line.task = Some(tokio::spawn(serving));
        }
    }

    /// What waits for `host` now; `None` when nothing does, which ends the
    /// host's task.
    fn next(&self, host: &str) -> Option<(Vec<Ask>, Option<Poll>)> {
        let mut hosts = self.lines.0.lock().unwrap_or_else(PoisonError::into_inner);
        let line = hosts.lines.get_mut(host)?;
        let asks = std::mem::take(&mut line.asks);
        let poll = line.poll.take();
        if asks.is_empty() && poll.is_none() {
            line.task = None;
            return None;
        }
        Some((asks, poll))
    }

    /// Reads `host` until nothing waits for it.
    async fn serve(self: Arc<Self>, host: String) {
        let mut reader = Reader::new(&self.forges, &self.budgets, &host);
        // What a batch is read as of never goes back: a poll that let a
        // later show go first would else keep its newer read as the older.
        let mut at = 0;
        while let Some((mut asks, poll)) = self.next(&host) {
            asks.retain(|ask| !ask.answer.is_closed());
            if let Some(newest) = asks.iter().map(|ask| ask.now).max() {
                at = at.max(newest);
                self.answer(&mut reader, asks, at).await;
            }
            if let Some(Poll { now, done }) = poll {
                at = at.max(now);
                self.tick_host(&mut reader, at).await;
                drop(done);
            }
        }
    }

    /// Reads all that `asks` want in one go, each thing once, with the detail
    /// of a pull request a lookup found anew in a second query, keeps it as
    /// [`Self::keep_unjudged`] does, and answers each.
    async fn answer(&self, reader: &mut Reader, asks: Vec<Ask>, at: u64) {
        let mut reads = Reads::default();
        let mut plan = FetchPlan::default();
        for ask in &asks {
            match &ask.want {
                Want::Detail(pr) => plan.details.push(pr.clone()),
                Want::Branch(branch) => {
                    plan.details.extend(self.state().found(branch).cloned());
                    plan.branches.push(branch.clone());
                }
            }
        }
        once_each(&mut plan.branches);
        once_each(&mut plan.details);
        let branches = plan.branches.clone();
        read_into(reader, plan, at, &mut reads).await;
        let found = branches.iter().filter_map(|branch| {
            let Ok(Found::Pr(found)) = reads.branches.get(branch)? else {
                return None;
            };
            let read = reads.prs.get(&found.id);
            matches!(read, Some(Read::Summary(_))).then(|| found.id.clone())
        });
        let mut plan = FetchPlan {
            details: found.collect(),
            ..FetchPlan::default()
        };
        once_each(&mut plan.details);
        read_into(reader, plan, at, &mut reads).await;
        self.keep_unjudged(&mut reads, at);
        let (reads, paused) = (Arc::new(reads), reader.paused(at));
        for ask in asks {
            // One whose turn was cancelled meanwhile waits no more.
            let _ = ask.answer.send(Answer {
                reads: Arc::clone(&reads),
                at,
                paused: paused.clone(),
            });
        }
    }
}

/// Drops what is in `asked` already, further on.
fn once_each<T: Clone + Eq + Hash>(asked: &mut Vec<T>) {
    let mut seen = HashSet::new();
    asked.retain(|one| seen.insert(one.clone()));
}

#[cfg(test)]
#[path = "line_tests.rs"]
mod tests;
