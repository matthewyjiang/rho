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
use crate::cdp::{BrowserContextId, FrameId};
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

/// How often the user's directory is measured while a download runs. It is
/// measured again as each download begins and as it is stored, so this only
/// bounds how long files put there meanwhile go uncounted.
const HELD_EVERY: Duration = Duration::from_secs(1);

/// How long the browser may take to answer a call about a download, which
/// took it under 10 ms; after that its next events are awaited instead. One
/// told to cancel a download has as long to say that it ended.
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
            begun: 0,
            unclaimed: HashMap::new(),
            running: HashMap::new(),
            leftover: HashMap::new(),
            held: None,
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
    /// How many downloads the browser has begun, for any context.
    begun: u64,
    /// Downloads with no file in `dir` yet, by guid, each with its place in
    /// the order they began: most are other contexts'.
    unclaimed: HashMap<String, (u64, DownloadWillBegin)>,
    /// This context's downloads, by guid.
    running: HashMap<String, Running>,
    /// Ended downloads whose files could not be deleted yet, by guid, each
    /// with its place in the order they began: Windows deletes no file the
    /// browser still has open.
    leftover: HashMap<String, u64>,
    /// How many bytes the user's directory had, and when; `None` to measure
    /// it now.
    held: Option<(u64, Instant)>,
}

struct Running {
    /// `None` for one that is only counted.
    key: Option<Key>,
    /// Its place in the order downloads began.
    order: u64,
    /// How large its file is.
    file: u64,
    /// How many bytes the browser last said came.
    told: u64,
    /// When either changed, or the download began. They also fall: the
    /// browser starts a file over when its connection broke and the site
    /// cannot go on from there.
    moved: Instant,
    total: Option<u64>,
    /// When rho cancelled it, once it has: whatever the browser still saves
    /// of it is deleted.
    cancelled: Option<Instant>,
}

impl Running {
    fn new(key: Option<Key>, order: u64) -> Self {
        Self {
            key,
            order,
            file: 0,
            told: 0,
            moved: Instant::now(),
            total: None,
            cancelled: None,
        }
    }

    fn note(&mut self, file: u64, told: u64) {
        if (file, told) != (self.file, self.told) {
            (self.file, self.told) = (file, told);
            self.moved = Instant::now();
        }
    }

    fn received(&self) -> u64 {
        self.file.max(self.told)
    }

    /// The size it has or is known to get.
    fn size(&self) -> u64 {
        self.received().max(self.total.unwrap_or(0))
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
                        self.recover().await;
                    }
                    Err(StreamEnd::Closed) => break,
                },
                _ = measure.tick(), if self.watches() => {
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
        for running in self.running.values() {
            self.report(running.key, Outcome::Failed(Failure::BrowserClosed));
        }
    }

    /// Whether any file is to be measured or deleted.
    fn watches(&self) -> bool {
        !(self.unclaimed.is_empty() && self.running.is_empty() && self.leftover.is_empty())
    }

    async fn note(&mut self, event: &Event) {
        if let Some(Ok(begun)) = event.parse::<DownloadWillBegin>() {
            let guid = begun.guid.clone();
            if !self.running.contains_key(&guid) {
                self.begun += 1;
                self.unclaimed.insert(guid.clone(), (self.begun, begun));
                self.claim(&guid);
                if self.unclaimed.contains_key(&guid) {
                    self.downloads.started();
                }
            }
            return;
        }
        let Some(Ok(progress)) = event.parse::<DownloadProgress>() else {
            return;
        };
        let guid = &progress.guid;
        self.claim(guid);
        if let Some(running) = self.running.get_mut(guid) {
            // A count of bytes, which CDP sends as a double.
            running.note(running.file, progress.received_bytes as u64);
            running.total = (progress.total_bytes > 0.0).then_some(progress.total_bytes as u64);
        }
        match progress.state {
            DownloadState::InProgress => self.enforce().await,
            DownloadState::Completed => {
                self.unclaimed.remove(guid);
                self.complete(guid).await;
            }
            DownloadState::Canceled => {
                if let Some((_, begun)) = self.unclaimed.remove(guid) {
                    self.never_stored(begun);
                }
                self.fail(guid);
            }
        }
    }

    /// Takes download `guid` as this context's if its file is here. One
    /// whose beginning was missed is taken too, without its name.
    fn claim(&mut self, guid: &str) {
        if self.running.contains_key(guid)
            || self.leftover.contains_key(guid)
            || !(self.partial(guid).exists() || self.finished(guid).exists())
        {
            return;
        }
        let begun = self.unclaimed.remove(guid);
        let (order, begun) = begun.unwrap_or_else(|| {
            self.begun += 1;
            let unknown = DownloadWillBegin {
                frame_id: FrameId::from(""),
                guid: guid.to_owned(),
                url: String::new(),
                suggested_filename: String::new(),
            };
            (self.begun, unknown)
        });
        let key = self.downloads.begin(&begun);
        self.running
            .insert(guid.to_owned(), Running::new(key, order));
        self.held = None;
    }

    /// Reports a download that ended before the browser made its file, if
    /// a tab of this context caused it, or a frame in one with a process of its
    /// own: only then is it known whose it was.
    /// Asks in a task of its own, so events are not kept waiting.
    fn never_stored(&self, begun: DownloadWillBegin) {
        let connection = self.connection.clone();
        let context = self.context.clone();
        let downloads = self.downloads.clone();
        tokio::spawn(async move {
            let targets = tokio::time::timeout(CALL_LIMIT, connection.call(&GetTargets {})).await;
            let Ok(Ok(targets)) = targets else {
                return;
            };
            let ours = targets.target_infos.iter().any(|target| {
                target.target_id.as_str() == begun.frame_id.as_str()
                    && target.browser_context_id.as_ref() == Some(&context)
            });
            if let Some(key) = ours.then(|| downloads.begin(&begun)).flatten() {
                downloads.set(key, Outcome::Failed(Failure::Interrupted));
            }
        });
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
                running.note(file.len(), running.told);
            }
        }
        // One the browser never says ended, as when it had already failed
        // and the event was missed.
        let silent = |one: &Running| one.cancelled.is_some_and(|at| at.elapsed() >= CALL_LIMIT);
        let ended: Vec<(String, u64)> = self
            .running
            .extract_if(|_, one| silent(one))
            .map(|(guid, one)| (guid, one.order))
            .chain(std::mem::take(&mut self.leftover))
            .collect();
        for (guid, order) in ended {
            self.delete(guid, order);
        }
        self.enforce().await;
    }

    /// Reports how far each download is, and cancels those that may not go
    /// on.
    async fn enforce(&mut self) {
        if self.running.values().all(|one| one.cancelled.is_some()) {
            return;
        }
        let held = self.held().await;
        for (guid, refusal) in self.refusals(held) {
            self.cancel(guid, refusal);
        }
        if let Some((guid, refusal)) = self.short_of_space() {
            self.cancel(guid, refusal);
        }
        for running in self.running.values().filter(|one| one.cancelled.is_none()) {
            self.report(
                running.key,
                Outcome::Running {
                    received: running.received(),
                    total: running.total,
                },
            );
        }
    }

    /// The running downloads that may not go on, and why, with `held` bytes
    /// in the user's directory. Room goes to those that began first, so no
    /// later one, whatever size its site states, ends one that fits, nor
    /// does what is left of a later one that ended.
    fn refusals(&self, held: u64) -> Vec<(String, Failure)> {
        let options = self.downloads.options();
        let going = self
            .running
            .iter()
            .filter(|(_, one)| one.cancelled.is_none());
        let mut going: Vec<_> = going.collect();
        going.sort_by_key(|(_, one)| one.order);
        let leftover = self.leftover_sizes();
        let mut admitted: u64 = 0;
        let mut refusals = Vec::new();
        for (guid, running) in going {
            let with_this = admitted.saturating_add(running.size());
            let bytes = leftover
                .iter()
                .filter(|(order, _)| *order < running.order)
                .fold(with_this, |sum, (_, left)| sum.saturating_add(*left));
            let refusal = self.refusal(running).or_else(|| {
                (held.saturating_add(bytes) > options.total_limit).then_some(
                    Failure::DirectoryFull {
                        limit: options.total_limit,
                        held,
                        bytes,
                    },
                )
            });
            match refusal {
                Some(refusal) => refusals.push((guid.clone(), refusal)),
                None => admitted = with_this,
            }
        }
        refusals
    }

    /// The download to cancel for want of space, and why, if one is to be:
    /// of those that would not leave the reserve free, each judged as if it
    /// ran alone, the one that began last.
    fn short_of_space(&self) -> Option<(String, Failure)> {
        let space = &self.downloads.options().space;
        // Before the files' sizes, so bytes that come in between are not
        // missing from both, which could end a download that fits.
        let free = space.free(self.dir.path())?;
        let going = self
            .running
            .iter()
            .filter(|(_, one)| one.cancelled.is_none());
        let unfit = going.filter_map(|(guid, one)| {
            // In this order, as the browser renames the one to the other.
            let file = self.partial(guid).metadata();
            let file = file.or_else(|_| self.finished(guid).metadata());
            let received = file.map_or(one.file, |file| file.len());
            let bytes = one.total.unwrap_or(0).max(received);
            let needed = space.reserve.saturating_add(bytes - received);
            (free.bytes < needed).then_some((one.order, guid, received, bytes))
        });
        let (_, guid, received, bytes) = unfit.max()?;
        space.may_cancel(free).then(|| {
            let refusal = Failure::TooLittleFree {
                of: free.of,
                reserve: space.reserve,
                free: free.bytes,
                received,
                bytes,
            };
            (guid.clone(), refusal)
        })
    }

    /// Why `running` may not go on whatever else runs, if it may not.
    fn refusal(&self, running: &Running) -> Option<Failure> {
        let options = self.downloads.options();
        // One only counted, or ended in the ledger, which has the reason.
        if !running.key.is_some_and(|key| self.downloads.runs(key)) {
            return Some(Failure::Interrupted);
        }
        if running.size() > options.file_limit {
            return Some(Failure::FileTooLarge {
                limit: options.file_limit,
                bytes: running.size(),
            });
        }
        let limit = options.stall_limit;
        (running.moved.elapsed() >= limit).then_some(Failure::Stalled { limit })
    }

    /// Ends download `guid` for `why`, and has the browser cancel it, in a
    /// task of its own so events are not kept waiting.
    fn cancel(&mut self, guid: String, why: Failure) {
        let Some(running) = self.running.get_mut(&guid) else {
            return;
        };
        running.cancelled = Some(Instant::now());
        let key = running.key;
        self.report(key, Outcome::Failed(why));
        let connection = self.connection.clone();
        let cancel = CancelDownload {
            guid,
            browser_context_id: self.context.clone(),
        };
        tokio::spawn(async move {
            // One that ended meanwhile has its last event on the way.
            let _ = tokio::time::timeout(CALL_LIMIT, connection.call(&cancel)).await;
        });
    }

    /// Stores download `guid`, whose file is complete, if it may be.
    async fn complete(&mut self, guid: &str) {
        let Some(running) = self.running.get_mut(guid) else {
            return;
        };
        let file = self.dir.path().join(guid);
        running.moved = Instant::now();
        if let Ok(complete) = file.metadata() {
            running.note(complete.len(), 0);
            running.total = None;
        }
        self.held = None;
        let held = self.held().await;
        let mut refusal = self.refusals(held).into_iter().find(|(one, _)| one == guid);
        // Asked here too, or files that each finish between two looks could
        // fill the disk.
        let goes_on = |one: &Running| one.cancelled.is_none();
        if refusal.is_none() && self.running.get(guid).is_some_and(goes_on) {
            match self.short_of_space() {
                Some((last, why)) if last != guid => self.cancel(last, why),
                short => refusal = short,
            }
        }
        let Some(running) = self.running.remove(guid) else {
            return;
        };
        let name = running.key.and_then(|key| self.downloads.name(key));
        let stored = match (refusal, name) {
            (None, Some(name)) if running.cancelled.is_none() => self.store(&file, &name),
            (refusal, _) => {
                let why = refusal.map_or(Failure::Interrupted, |(_, why)| why);
                self.delete(guid.to_owned(), running.order);
                self.report(running.key, Outcome::Failed(why));
                return;
            }
        };
        match stored {
            Ok(path) => {
                self.held = None;
                let saved = Outcome::Saved {
                    path: path.clone(),
                    bytes: running.file,
                };
                // Its tab closed, or its user was released, as it was stored.
                if !self.report(running.key, saved) {
                    let _ = std::fs::remove_file(path);
                }
            }
            Err(error) => {
                self.delete(guid.to_owned(), running.order);
                let failure = Failure::NotStored(error.to_string());
                self.report(running.key, Outcome::Failed(failure));
            }
        }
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

    /// Reports download `guid`, which the browser cancelled, as failed, and
    /// deletes its file: the browser keeps that of one it could resume.
    fn fail(&mut self, guid: &str) {
        if let Some(running) = self.running.remove(guid) {
            self.delete(guid.to_owned(), running.order);
            self.report(running.key, Outcome::Failed(Failure::Interrupted));
        }
    }

    /// Deletes what there is of ended download `guid`, which began in place
    /// `order`, at a later measurement if it cannot be now.
    fn delete(&mut self, guid: String, order: u64) {
        let left = [self.partial(&guid), self.finished(&guid)]
            .into_iter()
            .filter_map(|file| std::fs::remove_file(file).err())
            .any(|error| error.kind() != std::io::ErrorKind::NotFound);
        if left {
            self.leftover.insert(guid, order);
        }
    }

    /// How large each file is that could not be deleted yet, with its
    /// download's place in the order they began.
    fn leftover_sizes(&self) -> Vec<(u64, u64)> {
        self.leftover
            .iter()
            .flat_map(|(guid, order)| {
                [self.partial(guid), self.finished(guid)].map(|file| (*order, file))
            })
            .filter_map(|(order, file)| Some((order, file.metadata().ok()?.len())))
            .collect()
    }

    /// Catches up from the files after events were missed: every file here
    /// is a download of this context's, a running one whose file is complete
    /// is stored, and one without a file has failed.
    async fn recover(&mut self) {
        let files = std::fs::read_dir(self.dir.path()).into_iter().flatten();
        for file in files.flatten() {
            if let Some(name) = file.file_name().to_str() {
                self.claim(name.strip_suffix(PARTIAL).unwrap_or(name));
            }
        }
        // Other contexts', or ended, for all that is known now; one that
        // still gets a file here is claimed at its next progress.
        self.unclaimed.clear();
        let running: Vec<String> = self.running.keys().cloned().collect();
        for guid in running {
            // In this order, as the browser renames the one to the other.
            let partial = self.partial(&guid).exists();
            if self.finished(&guid).exists() {
                self.complete(&guid).await;
            } else if !partial {
                self.fail(&guid);
            }
        }
    }

    /// How many bytes the files in the user's directory have, as of at most
    /// [`HELD_EVERY`] ago. A directory that cannot be read fails each
    /// download as it is stored.
    async fn held(&mut self) -> u64 {
        if let Some((held, at)) = self.held {
            if at.elapsed() < HELD_EVERY {
                return held;
            }
        }
        let saved = self.downloads.options().saved.clone();
        // It may have any number of files, which the user puts there too.
        let measured = tokio::task::spawn_blocking(move || {
            saved()
                .and_then(std::fs::read_dir)
                .into_iter()
                .flatten()
                .filter_map(|entry| entry.ok()?.metadata().ok())
                .filter(std::fs::Metadata::is_file)
                .map(|file| file.len())
                .fold(0, u64::saturating_add)
        });
        let held = measured.await.unwrap_or(0);
        self.held = Some((held, Instant::now()));
        held
    }

    /// Sets where the download stands; `false` for one that is only counted
    /// or already ended.
    fn report(&self, key: Option<Key>, outcome: Outcome) -> bool {
        key.is_some_and(|key| self.downloads.set(key, outcome))
    }

    fn partial(&self, guid: &str) -> PathBuf {
        self.dir.path().join(partial_name(guid))
    }

    fn finished(&self, guid: &str) -> PathBuf {
        self.dir.path().join(guid)
    }
}

/// What the browser adds to a download's guid for its file's name until it
/// is complete.
const PARTIAL: &str = ".crdownload";

fn partial_name(guid: &str) -> String {
    format!("{guid}{PARTIAL}")
}
