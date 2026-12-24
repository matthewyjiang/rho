//! What one user of the browser downloads: saved under safe names in a
//! directory of the user's, within limits, never over another file, with a
//! report of what became of each.
//!
//! The browser saves a download in an incoming directory of its context's,
//! under a guid. Only a complete one within the limits is moved from there
//! to the user's directory, under the name the site gave it made safe
//! (`name.rs`), so nothing unfinished shows up under a file's name. The
//! incoming directory goes with the context.
//!
//! A [`Downloads`] outlives its user's browser contexts, so what one saved
//! before the browser closed is still reported after.

mod monitor;
mod name;
mod space;

use crate::cdp::browser::DownloadWillBegin;
use crate::cdp::FrameId;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

pub(crate) use monitor::{Incoming, Monitor};
pub use space::{Free, MeasureFree, Resource, Space};

/// The largest file a download may save. GitHub takes no release asset past
/// 2 GiB, and the largest of the newest releases of its most starred
/// repositories was 1.92 GiB (ComfyUI), with 90% of them under 0.4 GiB.
pub const FILE_LIMIT: u64 = 2 << 30;

/// The most a user's directory may hold with what still downloads: two
/// files of [`FILE_LIMIT`].
pub const TOTAL_LIMIT: u64 = 2 * FILE_LIMIT;

/// How long a download may go without a new byte before it is cancelled, so
/// one whose site hangs does not keep the browser open for good. The longest
/// pause in eight downloads of 1 to 315 MB from GitHub, kernel.org, PyPI and
/// arXiv was 0.9 s. nginx, a common server, gives up on a client that takes
/// nothing for this long (`send_timeout`).
pub const STALL_LIMIT: Duration = Duration::from_secs(60);

/// How many downloads may wait to be reported; more are cancelled and only
/// counted. A tripwire for a page that starts one after another in a loop,
/// which would otherwise fill the directory and the report without end.
pub const REPORTS_KEPT: usize = 20;

/// How long after the browser says a download began, for whichever user, its
/// file may take to show whose it is. It took up to 4 ms
/// (chrome-headless-shell 158, Linux); past this the download is taken for
/// another user's, though it is still claimed should its file come.
const CLAIM_WITHIN: Duration = Duration::from_millis(100);

/// Makes a private directory, or checks that it is still one, and returns
/// its path. Called each time the directory is needed, as a cleaner of temp
/// files may have removed it since.
pub type PrepareDir = Arc<dyn Fn() -> std::io::Result<PathBuf> + Send + Sync>;

/// Where downloads go and how large they may be.
#[derive(Clone)]
pub struct DownloadOptions {
    /// Where each browser context gets a directory for unfinished
    /// downloads. It must be on the file system of `saved`.
    pub incoming: PrepareDir,
    /// Where finished downloads go.
    pub saved: PrepareDir,
    /// What is to stay free there.
    pub space: Space,
    /// The largest file; [`FILE_LIMIT`] unless a test lowers it.
    pub file_limit: u64,
    /// The most `saved` may hold; [`TOTAL_LIMIT`] unless a test lowers it.
    pub total_limit: u64,
    /// How long one may go without a new byte; [`STALL_LIMIT`] unless a
    /// test lowers it.
    pub stall_limit: Duration,
}

impl DownloadOptions {
    pub fn new(incoming: PrepareDir, saved: PrepareDir, space: Space) -> Self {
        Self {
            incoming,
            saved,
            space,
            file_limit: FILE_LIMIT,
            total_limit: TOTAL_LIMIT,
            stall_limit: STALL_LIMIT,
        }
    }
}

/// One user's downloads. Cloning is cheap and shares them.
#[derive(Clone)]
pub struct Downloads {
    inner: Arc<Inner>,
}

struct Inner {
    options: DownloadOptions,
    ledger: Mutex<Ledger>,
    /// Counts the ledger's changes, for those who wait for one.
    changes: watch::Sender<u64>,
}

#[derive(Default)]
struct Ledger {
    entries: Vec<Entry>,
    /// How many downloads began, counting those refused.
    begun: u64,
    /// How many were cancelled for want of room among the reports.
    unlisted: usize,
    /// The frames of tabs that closed, whose downloads may still come to
    /// light. The browser uses no frame id twice.
    closed: HashSet<FrameId>,
    /// Until when a download the browser just started may be this user's.
    unclaimed_until: Option<Instant>,
}

struct Entry {
    key: Key,
    frame: FrameId,
    report: Report,
}

/// Names a download in its ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Key(u64);

/// A download and where it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The site's name for it, made safe; [`Outcome::Saved`] says the name
    /// it was saved under, which a number may set apart.
    pub name: String,
    /// The address it came from, as the site gave it.
    pub url: String,
    pub outcome: Outcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Running {
        received: u64,
        /// The size the site stated, if it did.
        total: Option<u64>,
    },
    Saved {
        path: PathBuf,
        bytes: u64,
    },
    /// Nothing of it was kept.
    Failed(Failure),
}

/// Why a download was not saved.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    /// The browser does not say more.
    #[error("the connection failed, the disk is full, or the site or its page cancelled it")]
    Interrupted,
    #[error("a file may be at most {limit} bytes (FILE_LIMIT), and it has at least {bytes}")]
    FileTooLarge { limit: u64, bytes: u64 },
    #[error(
        "the downloads directory may hold at most {limit} bytes (TOTAL_LIMIT); it has {held}, and this file and those that began before it and still download, or are not deleted yet, have at least {bytes}"
    )]
    DirectoryFull { limit: u64, held: u64, bytes: u64 },
    #[error(
        "{of} must keep {reserve} bytes free (FREE_RESERVE) and has {free}; this file has {received} of at least {bytes} bytes"
    )]
    TooLittleFree {
        of: Resource,
        reserve: u64,
        free: u64,
        received: u64,
        bytes: u64,
    },
    #[error("no new bytes came for {limit:?} (STALL_LIMIT)")]
    Stalled { limit: Duration },
    #[error("its tab was closed before it finished")]
    TabClosed,
    /// [`crate::manager::Manager::release`] closed its context.
    #[error("its browser context was closed before it finished")]
    Released,
    #[error("the browser closed before it finished")]
    BrowserClosed,
    #[error("it could not be stored: {0}")]
    NotStored(String),
}

/// What [`Downloads::take_reports`] returns.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reports {
    pub kept: Vec<Report>,
    /// How many more there were, cancelled because [`REPORTS_KEPT`] others
    /// had not been reported yet.
    pub unlisted: usize,
}

impl Reports {
    pub fn is_empty(&self) -> bool {
        self.kept.is_empty() && self.unlisted == 0
    }
}

impl std::fmt::Debug for Downloads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Downloads").finish_non_exhaustive()
    }
}

impl Downloads {
    pub fn new(options: DownloadOptions) -> Self {
        Self {
            inner: Arc::new(Inner {
                options,
                ledger: Mutex::default(),
                changes: watch::Sender::new(0),
            }),
        }
    }

    /// Every download since the last call, each finished one once, and one
    /// that still runs each time.
    pub fn take_reports(&self) -> Reports {
        let mut ledger = self.ledger();
        let kept = ledger
            .entries
            .iter()
            .map(|entry| entry.report.clone())
            .collect();
        ledger.entries.retain(Entry::runs);
        Reports {
            kept,
            unlisted: std::mem::take(&mut ledger.unlisted),
        }
    }

    /// How many downloads have begun so far.
    pub fn begun(&self) -> u64 {
        self.ledger().begun
    }

    /// Whether more than `before` downloads have begun, as
    /// [`Downloads::begun`] counts them, once it is known whose the one the
    /// browser last started is, which takes at most [`CLAIM_WITHIN`].
    pub async fn may_begin(&self, before: u64) -> bool {
        let mut changes = self.inner.changes.subscribe();
        // Read once: other users' downloads, which move it on, may go on
        // without end.
        let until = self.ledger().unclaimed_until.unwrap_or_else(Instant::now);
        let begun = changes.wait_for(|_| self.begun() > before);
        let begun = tokio::time::timeout_at(until, begun).await;
        matches!(begun, Ok(Ok(_)))
    }

    /// Waits until at least `begun` downloads have begun, as
    /// [`Downloads::begun`] counts them, and none runs, for at most `limit`.
    pub async fn settled(&self, begun: u64, limit: Duration) {
        let mut changes = self.inner.changes.subscribe();
        let settled = async {
            // The ledger holds a sender, so the channel stays open.
            let _ = changes
                .wait_for(|_| {
                    let ledger = self.ledger();
                    ledger.begun >= begun && !ledger.entries.iter().any(Entry::runs)
                })
                .await;
        };
        let _ = tokio::time::timeout(limit, settled).await;
    }

    /// Whether a download runs.
    pub fn is_running(&self) -> bool {
        self.ledger().entries.iter().any(Entry::runs)
    }

    /// Cancels the downloads `frames` caused, those of a tab that closes:
    /// the browser itself would finish them.
    pub fn close_tab(&self, frames: &[FrameId]) {
        self.ledger().closed.extend(frames.iter().cloned());
        self.end(&Failure::TabClosed, |entry| frames.contains(&entry.frame));
    }

    /// Whether nothing holds these downloads but this handle, none runs and
    /// none waits to be reported, so dropping them loses nothing.
    pub fn is_spent(&self) -> bool {
        let ledger = self.ledger();
        Arc::strong_count(&self.inner) == 1 && ledger.entries.is_empty() && ledger.unlisted == 0
    }

    /// Ends those that run as their user is released, which the browser
    /// would report as any other failure.
    fn release(&self) {
        self.end(&Failure::Released, |_| true);
    }

    /// Fails the running downloads `which` picks. The monitor cancels what
    /// the ledger no longer has running.
    fn end(&self, why: &Failure, which: impl Fn(&Entry) -> bool) {
        for entry in &mut self.ledger().entries {
            if entry.runs() && which(entry) {
                entry.report.outcome = Outcome::Failed(why.clone());
            }
        }
        self.changed();
    }

    /// Notes that the browser started a download that may be this user's.
    fn started(&self) {
        self.ledger().unclaimed_until = Some(Instant::now() + CLAIM_WITHIN);
        self.changed();
    }

    /// Records that `download` began, unless [`REPORTS_KEPT`] others wait
    /// to be reported.
    fn begin(&self, download: &DownloadWillBegin) -> Option<Key> {
        let key = {
            let mut ledger = self.ledger();
            ledger.begun += 1;
            let key = Key(ledger.begun);
            if ledger.entries.len() < REPORTS_KEPT {
                let outcome = if ledger.closed.contains(&download.frame_id) {
                    Outcome::Failed(Failure::TabClosed)
                } else {
                    Outcome::Running {
                        received: 0,
                        total: None,
                    }
                };
                ledger.entries.push(Entry {
                    key,
                    frame: download.frame_id.clone(),
                    report: Report {
                        name: name::safe_name(&download.suggested_filename),
                        url: download.url.clone(),
                        outcome,
                    },
                });
                Some(key)
            } else {
                ledger.unlisted += 1;
                None
            }
        };
        self.changed();
        key
    }

    /// Sets where download `key` stands, if it still runs: how one ended
    /// stays as first set. Whether it was set.
    fn set(&self, key: Key, outcome: Outcome) -> bool {
        let running = {
            let mut ledger = self.ledger();
            let mut entries = ledger.entries.iter_mut();
            entries
                .find(|entry| entry.key == key && entry.runs())
                .map(|entry| entry.report.outcome = outcome)
                .is_some()
        };
        self.changed();
        running
    }

    /// The name download `key` is to be saved under.
    fn name(&self, key: Key) -> Option<String> {
        let ledger = self.ledger();
        let entry = ledger.entries.iter().find(|entry| entry.key == key)?;
        Some(entry.report.name.clone())
    }

    /// Whether download `key` still runs, as far as the ledger knows.
    fn runs(&self, key: Key) -> bool {
        let ledger = self.ledger();
        let mut entries = ledger.entries.iter();
        entries.any(|entry| entry.key == key && entry.runs())
    }

    fn options(&self) -> &DownloadOptions {
        &self.inner.options
    }

    fn changed(&self) {
        self.inner.changes.send_modify(|changes| *changes += 1);
    }

    /// No critical section leaves the ledger half-changed, so a poisoned
    /// lock still holds a whole one.
    fn ledger(&self) -> MutexGuard<'_, Ledger> {
        self.inner
            .ledger
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl Entry {
    fn runs(&self) -> bool {
        matches!(self.report.outcome, Outcome::Running { .. })
    }
}

#[cfg(test)]
#[path = "downloads_tests.rs"]
mod tests;
