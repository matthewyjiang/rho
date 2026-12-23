//! Follows the downloads of one browser context, from the browser's events
//! to the files it saves.
//!
//! The browser reports the downloads of every context and does not say
//! whose each is. A download is this context's when its file is in the
//! context's incoming directory, where the browser makes it within 2 ms of
//! the event (chrome-headless-shell 158, Linux).

use super::name::numbered;
use super::{Downloads, Failure, Key, Outcome};
use crate::cdp::browser::{CancelDownload, DownloadProgress, DownloadState, DownloadWillBegin};
use crate::cdp::target::GetTargets;
use crate::cdp::{BrowserContextId, Command};
use crate::{Connection, Event, EventStream, StreamEnd};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::time::Instant;

/// How often the files of running downloads are measured. The browser says
/// how far one is only twice a second, in which 770 MB came over loopback
/// (chrome-headless-shell 158, Linux); a tenth of that is how far one of
/// unstated size may pass a limit before it is cancelled.
const MEASURE_EVERY: Duration = Duration::from_millis(50);

/// How long the browser may take to answer a call about a download, which
/// took it under 10 ms; after that its next events are awaited instead.
const CALL_LIMIT: Duration = Duration::from_secs(5);

/// A context's directory for unfinished downloads, removed when dropped,
/// and the browser's events from before the context may download.
pub(crate) struct Incoming {
    dir: tempfile::TempDir,
    events: EventStream,
}

impl Incoming {
    pub(crate) fn prepare(connection: &Connection, downloads: &Downloads) -> std::io::Result<Self> {
        let root = (downloads.options().incoming)()?;
        let dir = tempfile::Builder::new()
            .prefix("context-")
            .tempdir_in(root)?;
        Ok(Self {
            dir,
            events: connection.events(),
        })
    }

    /// The directory, as the browser is told it.
    pub(crate) fn path(&self) -> std::io::Result<String> {
        self.dir.path().to_str().map(str::to_owned).ok_or_else(|| {
            std::io::Error::other(format!("{} is not UTF-8", self.dir.path().display()))
        })
    }
}

/// A context's running monitor. Dropping it, as the context goes, ends what
/// still downloads and removes the incoming directory.
#[derive(Debug)]
pub(crate) struct Monitor {
    _stop: oneshot::Sender<()>,
    downloads: Downloads,
}

impl Monitor {
    /// Follows `context`'s downloads into `incoming`. While one runs that
    /// rho has not cancelled, it holds what `keep_open` returns, which keeps
    /// the browser from closing as unused.
    pub(crate) fn start<L: Send + 'static>(
        connection: Connection,
        context: BrowserContextId,
        incoming: Incoming,
        downloads: Downloads,
        keep_open: impl Fn() -> L + Send + 'static,
    ) -> Self {
        let (stop, stopped) = oneshot::channel();
        let Incoming { dir, events } = incoming;
        let following = Following {
            connection,
            context,
            dir,
            downloads: downloads.clone(),
            unclaimed: HashMap::new(),
            running: HashMap::new(),
        };
        tokio::spawn(following.run(events, stopped, keep_open));
        Self {
            _stop: stop,
            downloads,
        }
    }

    /// Tells the downloads that still run that their user is released, for
    /// their reports to say so. Call it before the context is disposed of.
    pub(crate) fn release(&self) {
        self.downloads.release();
    }
}

struct Following {
    connection: Connection,
    context: BrowserContextId,
    dir: tempfile::TempDir,
    downloads: Downloads,
    /// Downloads with no file in `dir` yet, by guid: most are other
    /// contexts'.
    unclaimed: HashMap<String, DownloadWillBegin>,
    /// This context's downloads, by guid.
    running: HashMap<String, Running>,
}

struct Running {
    /// `None` for one that is only counted.
    key: Option<Key>,
    received: u64,
    /// When `received` last grew, or the download began.
    grew: Instant,
    total: Option<u64>,
    /// Why rho cancelled it, once it has: whatever the browser still saves
    /// of it is deleted.
    cancelled: Option<Failure>,
}

impl Running {
    /// Notes that `bytes` have come so far.
    fn reached(&mut self, bytes: u64) {
        if bytes > self.received {
            self.received = bytes;
            self.grew = Instant::now();
        }
    }

    /// The size it has or is known to get.
    fn size(&self) -> u64 {
        self.received.max(self.total.unwrap_or(0))
    }
}

impl Following {
    async fn run<L>(
        mut self,
        mut events: EventStream,
        mut stopped: oneshot::Receiver<()>,
        keep_open: impl Fn() -> L,
    ) {
        let mut measure = tokio::time::interval(MEASURE_EVERY);
        measure.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut open = None;
        loop {
            tokio::select! {
                biased;
                _ = &mut stopped => break,
                event = events.recv() => match event {
                    Ok(event) => self.note(&event).await,
                    Err(StreamEnd::Lagged) => {
                        events = self.connection.events();
                        self.recover();
                    }
                    Err(StreamEnd::Closed) => break,
                },
                _ = measure.tick(), if !(self.unclaimed.is_empty() && self.running.is_empty()) => {
                    self.measure().await;
                }
            }
            // One rho cancelled holds nothing, should the browser never say
            // it ended.
            if self.running.values().all(|one| one.cancelled.is_some()) {
                open = None;
            } else if open.is_none() {
                open = Some(keep_open());
            }
        }
        for running in std::mem::take(&mut self.running).into_values() {
            let failure = self.failure(&running).unwrap_or(Failure::BrowserClosed);
            self.report(running.key, Outcome::Failed(failure));
        }
    }

    async fn note(&mut self, event: &Event) {
        if let Some(Ok(begun)) = event.parse::<DownloadWillBegin>() {
            let guid = begun.guid.clone();
            self.unclaimed.insert(guid.clone(), begun);
            self.claim(&guid);
            return;
        }
        let Some(Ok(progress)) = event.parse::<DownloadProgress>() else {
            return;
        };
        let guid = &progress.guid;
        self.claim(guid);
        if let Some(running) = self.running.get_mut(guid) {
            // A count of bytes, which CDP sends as a double.
            running.reached(progress.received_bytes as u64);
            running.total = (progress.total_bytes > 0.0).then_some(progress.total_bytes as u64);
        }
        match progress.state {
            DownloadState::InProgress => self.enforce().await,
            DownloadState::Completed => {
                self.unclaimed.remove(guid);
                self.complete(guid);
            }
            DownloadState::Canceled => {
                if let Some(begun) = self.unclaimed.remove(guid) {
                    self.never_stored(&begun).await;
                }
                self.fail(guid);
            }
        }
    }

    /// Takes unclaimed download `guid` as this context's if its file is
    /// here.
    fn claim(&mut self, guid: &str) {
        if !self.unclaimed.contains_key(guid)
            || !(self.partial(guid).exists() || self.finished(guid).exists())
        {
            return;
        }
        if let Some(begun) = self.unclaimed.remove(guid) {
            let key = self.downloads.begin(&begun);
            self.running.insert(
                guid.to_owned(),
                Running {
                    key,
                    received: 0,
                    grew: Instant::now(),
                    total: None,
                    cancelled: None,
                },
            );
        }
    }

    /// Reports a download that ended before the browser made its file, if
    /// a tab of this context caused it: only then is it known whose it was.
    async fn never_stored(&self, begun: &DownloadWillBegin) {
        let Some(targets) = self.call(&GetTargets {}).await else {
            return;
        };
        let ours = targets.target_infos.iter().any(|target| {
            target.target_id.as_str() == begun.frame_id.as_str()
                && target.browser_context_id.as_ref() == Some(&self.context)
        });
        if ours {
            let key = self.downloads.begin(begun);
            self.report(key, Outcome::Failed(Failure::Interrupted));
        }
    }

    /// Finds the files of downloads that just began, and how large those
    /// of running ones are now.
    async fn measure(&mut self) {
        let unclaimed: Vec<String> = self.unclaimed.keys().cloned().collect();
        for guid in unclaimed {
            self.claim(&guid);
        }
        let dir = self.dir.path();
        for (guid, running) in &mut self.running {
            if let Ok(file) = std::fs::metadata(dir.join(partial_name(guid))) {
                running.reached(file.len());
            }
        }
        self.enforce().await;
    }

    /// Reports how far each download is, and cancels those that may not go
    /// on.
    async fn enforce(&mut self) {
        if self.running.is_empty() {
            return;
        }
        let held = self.held();
        let mut cancelled = Vec::new();
        for (guid, running) in &self.running {
            if running.cancelled.is_some() {
                continue;
            }
            let refusal = self
                .refusal(running, held)
                .or_else(|| self.stalled(running));
            match refusal {
                Some(refusal) => cancelled.push((guid.clone(), refusal)),
                None => self.report(
                    running.key,
                    Outcome::Running {
                        received: running.received,
                        total: running.total,
                    },
                ),
            }
        }
        for (guid, refusal) in cancelled {
            if let Some(running) = self.running.get_mut(&guid) {
                running.cancelled = Some(refusal);
            }
            // One that ended meanwhile has its last event on the way.
            self.call(&CancelDownload {
                guid,
                browser_context_id: self.context.clone(),
            })
            .await;
        }
    }

    /// Why `running` may not go on, if it may not, with `held` bytes in the
    /// user's directory.
    fn refusal(&self, running: &Running, held: u64) -> Option<Failure> {
        let options = self.downloads.options();
        // Only counted, so its reason goes nowhere.
        let Some(key) = running.key else {
            return Some(Failure::Interrupted);
        };
        if let Some(ended) = self.downloads.ended(key) {
            return Some(ended);
        }
        if running.size() > options.file_limit {
            return Some(Failure::FileTooLarge {
                limit: options.file_limit,
                bytes: running.size(),
            });
        }
        let bytes = self
            .running
            .values()
            .filter(|other| other.cancelled.is_none())
            .map(Running::size)
            .fold(0, u64::saturating_add);
        (held.saturating_add(bytes) > options.total_limit).then_some(Failure::DirectoryFull {
            limit: options.total_limit,
            held,
            bytes,
        })
    }

    /// The failure of `running`, if no byte of it came for too long.
    fn stalled(&self, running: &Running) -> Option<Failure> {
        let limit = self.downloads.options().stall_limit;
        (running.grew.elapsed() >= limit).then_some(Failure::Stalled { limit })
    }

    /// Stores download `guid`, whose file is complete.
    fn complete(&mut self, guid: &str) {
        let Some(running) = self.running.get_mut(guid) else {
            return;
        };
        let file = self.dir.path().join(guid);
        if let Ok(complete) = file.metadata() {
            running.received = complete.len();
            running.total = None;
        }
        let refusal = self.running.get(guid).and_then(|running| {
            let refused = running.cancelled.clone();
            refused.or_else(|| self.refusal(running, self.held()))
        });
        let Some(Running { key, received, .. }) = self.running.remove(guid) else {
            return;
        };
        let outcome = match (refusal, key.and_then(|key| self.downloads.name(key))) {
            (None, Some(name)) => match self.store(&file, &name) {
                Ok(path) => Outcome::Saved {
                    path,
                    bytes: received,
                },
                Err(error) => Outcome::Failed(Failure::NotStored(error.to_string())),
            },
            (refusal, _) => Outcome::Failed(refusal.unwrap_or(Failure::Interrupted)),
        };
        // Whatever was not stored; a stored one has moved.
        let _ = std::fs::remove_file(&file);
        self.report(key, outcome);
    }

    /// Moves `file` to the user's directory as `name`, or with a number if
    /// that name is taken, which is claimed as it moves: it never replaces
    /// a file, however the two race.
    fn store(&self, file: &Path, name: &str) -> std::io::Result<PathBuf> {
        let dir = (self.downloads.options().saved)()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600))?;
        }
        let mut file = tempfile::TempPath::try_from_path(file)?;
        let mut number = 0;
        loop {
            let path = match number {
                0 => dir.join(name),
                number => dir.join(numbered(name, number)),
            };
            match file.persist_noclobber(&path) {
                Ok(()) => return Ok(path),
                Err(taken) if taken.error.kind() == std::io::ErrorKind::AlreadyExists => {
                    file = taken.path;
                    number += 1;
                }
                Err(failed) => return Err(failed.error),
            }
        }
    }

    /// Reports download `guid`, which the browser cancelled, as failed.
    fn fail(&mut self, guid: &str) {
        if let Some(running) = self.running.remove(guid) {
            let failure = self.failure(&running).unwrap_or(Failure::Interrupted);
            self.report(running.key, Outcome::Failed(failure));
        }
    }

    /// Why rho ended `running`, if it did.
    fn failure(&self, running: &Running) -> Option<Failure> {
        let cancelled = running.cancelled.clone();
        cancelled.or_else(|| self.downloads.ended(running.key?))
    }

    /// Catches up from the files after events were missed: a running
    /// download whose file is complete is stored, and one without a file
    /// has failed.
    fn recover(&mut self) {
        let running: Vec<String> = self.running.keys().cloned().collect();
        for guid in running {
            if self.finished(&guid).exists() {
                self.complete(&guid);
            } else if !self.partial(&guid).exists() {
                self.fail(&guid);
            }
        }
    }

    /// How many bytes the files in the user's directory have. One that
    /// cannot be read fails each download as it is stored.
    fn held(&self) -> u64 {
        (self.downloads.options().saved)()
            .and_then(std::fs::read_dir)
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok()?.metadata().ok())
            .filter(std::fs::Metadata::is_file)
            .map(|file| file.len())
            .fold(0, u64::saturating_add)
    }

    fn report(&self, key: Option<Key>, outcome: Outcome) {
        if let Some(key) = key {
            self.downloads.set(key, outcome);
        }
    }

    async fn call<C: Command>(&self, command: &C) -> Option<C::Response> {
        tokio::time::timeout(CALL_LIMIT, self.connection.call(command))
            .await
            .ok()?
            .ok()
    }

    fn partial(&self, guid: &str) -> PathBuf {
        self.dir.path().join(partial_name(guid))
    }

    fn finished(&self, guid: &str) -> PathBuf {
        self.dir.path().join(guid)
    }
}

/// What the browser calls download `guid` until it is complete.
fn partial_name(guid: &str) -> String {
    format!("{guid}.crdownload")
}
