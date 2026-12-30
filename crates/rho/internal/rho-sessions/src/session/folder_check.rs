//! Which of the folders saved sessions name are still there, asked so that
//! a disk that stopped answering, such as a network mount whose server is
//! gone, holds up no answer about the others.
//!
//! A file system call that hangs can't be cancelled: it holds its thread
//! until the disk answers. So a look asks on threads of its own, which
//! neither the caller nor the daemon's stop waits for, and gives them
//! [`LOOK_LIMIT`]. It asks from the root down, each folder once and only
//! after the one above it answered: a mount that hangs is asked about
//! itself, never about what is in it. Later looks don't ask again until it
//! answers, so it holds one thread however many sessions are on it and
//! however often they are listed. A disk that still answers for its top
//! folder, as one the system remembers, but not for those in it holds
//! [`ASKS_PER_DISK`] at most, or twice that once clients name others in it.

use std::{
    collections::{HashMap, HashSet},
    fs::Metadata,
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

/// The longest a look takes.
//
// The 879 folders of a dev machine's sessions answered in under 1 ms in all
// (2026-12-24). With 135 of 270 sessions on a disk made to take 50 ms a
// call, slower than a network disk nearby, a whole list took 1.1 s. So only
// a disk that stopped answering, or a far slower one, runs into it, and
// then only the first list does.
const LOOK_LIMIT: Duration = Duration::from_secs(2);

/// The most folders asked about at once on one disk, those that never
/// answered included.
//
// The list above, with 20 ms a call, took 3.1 s one at a time and 0.44 s at
// 8. Chosen; more would only help a slower disk. A mount that hangs counts
// for the disk it is mounted on, so with this many dead ones there, the rest
// of that disk reads as unknown, and deleted folders' sessions show, until
// one of them answers.
const ASKS_PER_DISK: usize = 8;

/// Whether a folder is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Presence {
    Here,
    /// Nothing is there, or something that is no folder.
    Gone,
    /// Its disk did not answer in time, or answered with an error that
    /// doesn't say it is gone, as a mount whose server is gone does.
    Unknown,
}

/// Whether each of `folders` is there, within [`LOOK_LIMIT`]. Blocking.
pub(super) fn look<'a>(folders: impl IntoIterator<Item = &'a Path>) -> Looked {
    CHECKS.look(folders, Look::Some)
}

/// Whether `folder` is there, for a caller with nothing to answer without
/// it ([`Look::Named`]). Blocking.
pub(super) fn look_at(folder: &Path) -> Presence {
    CHECKS.look([folder], Look::Named).presence(folder)
}

static CHECKS: LazyLock<FolderChecks> =
    LazyLock::new(|| FolderChecks::new(LOOK_LIMIT, Arc::new(ask)));

/// How far a look goes to have each folder's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Look {
    /// At many, some of which may stay unknown: those on a disk where
    /// [`ASKS_PER_DISK`] never answered, or that had no time left after the
    /// look under way before this one.
    Some,
    /// At one a client named. It is asked about though [`Look::Some`] gave
    /// up on its disk, and has the whole limit once it is its turn.
    Named,
}

impl Look {
    /// The most folders asked about at once on one disk.
    fn asks_per_disk(self) -> usize {
        match self {
            Self::Some => ASKS_PER_DISK,
            Self::Named => 2 * ASKS_PER_DISK,
        }
    }
}

/// What a look found.
#[derive(Debug, Default)]
pub(super) struct Looked(HashMap<PathBuf, Presence>);

impl Looked {
    /// Whether `folder`, one of those looked for, is there.
    pub(super) fn presence(&self, folder: &Path) -> Presence {
        // The nearest folder at or above it that answered.
        let nearest = folder
            .ancestors()
            .find_map(|at| Some((at, *self.0.get(at)?)));
        match nearest {
            Some((at, presence)) if at == folder => presence,
            // Nothing is in a folder that is gone.
            Some((_, Presence::Gone)) => Presence::Gone,
            Some((_, Presence::Here | Presence::Unknown)) | None => Presence::Unknown,
        }
    }
}

/// What tells a disk's folders from another's: its device on Unix, the
/// drive or share the path starts with elsewhere.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Disk(#[cfg(unix)] u64, #[cfg(not(unix))] PathBuf);

/// Asks about one folder, for as long as its disk takes: whether it is
/// there and, when something is, the disk it is on.
type Ask = Arc<dyn Fn(&Path) -> (Presence, Option<Disk>) + Send + Sync>;

/// A folder's answer, as its thread tells it.
type Answer = (PathBuf, Presence, Option<Disk>);

struct FolderChecks {
    limit: Duration,
    ask: Ask,
    /// The folders asked about that have not answered, each holding a
    /// thread, by the disk the folder above is on: a mount that hangs
    /// can't say its own.
    asking: Arc<Mutex<HashMap<PathBuf, Option<Disk>>>>,
    /// Whether a look is under way. There is one at a time, so what `asking`
    /// has as it starts is what an earlier one gave up on.
    looking: Mutex<bool>,
    looked: Condvar,
}

/// The one look under way; the next may start once it is dropped.
struct Turn<'a>(&'a FolderChecks);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        *lock(&self.0.looking) = false;
        self.0.looked.notify_one();
    }
}

impl FolderChecks {
    fn new(limit: Duration, ask: Ask) -> Self {
        Self {
            limit,
            ask,
            asking: Arc::default(),
            looking: Mutex::default(),
            looked: Condvar::new(),
        }
    }

    /// Waits for the look under way, if any; `None` past `deadline`.
    fn turn(&self, deadline: Instant) -> Option<Turn<'_>> {
        let left = deadline.saturating_duration_since(Instant::now());
        let (mut looking, _) = self
            .looked
            .wait_timeout_while(lock(&self.looking), left, |looking| *looking)
            .unwrap_or_else(PoisonError::into_inner);
        if *looking {
            return None;
        }
        *looking = true;
        Some(Turn(self))
    }

    fn look<'a>(&self, folders: impl IntoIterator<Item = &'a Path>, look: Look) -> Looked {
        let mut deadline = Instant::now() + self.limit;
        // What to ask about once the folder above has answered, and what to
        // ask about now, by the disk of the folder above.
        let mut below: HashMap<&Path, Vec<&Path>> = HashMap::new();
        let mut ready: HashMap<Option<Disk>, Vec<&Path>> = HashMap::new();
        let mut seen = HashSet::new();
        for folder in folders {
            for at in folder.ancestors() {
                if !seen.insert(at) {
                    break;
                }
                // A relative path ends in an empty one.
                match at.parent().filter(|above| !above.as_os_str().is_empty()) {
                    Some(above) => below.entry(above).or_default().push(at),
                    None => {
                        ready.entry(None).or_default().push(at);
                        break;
                    }
                }
            }
        }
        let mut looked = Looked::default();
        if ready.is_empty() {
            return looked;
        }
        let Some(_turn) = self.turn(deadline) else {
            tracing::warn!(target: "rho_coding_agent::session::folder_check", limit = ?self.limit, "another look at folders took all the time of this one (LOOK_LIMIT)");
            return looked;
        };
        if look == Look::Named {
            deadline = Instant::now() + self.limit;
        }
        let (questions, taken) = mpsc::channel();
        let taken = Arc::new(Mutex::new(taken));
        let (tell, answers) = mpsc::channel();
        let mut threads = 0;
        // Those this look waits for, each with the disk of the one above.
        let mut waiting: HashMap<PathBuf, Option<Disk>> = HashMap::new();
        loop {
            for (disk, ready) in &mut ready {
                while !ready.is_empty() && self.asked_on(disk, &waiting) < look.asks_per_disk() {
                    let Some(at) = ready.pop() else { break };
                    if lock(&self.asking).contains_key(at) {
                        continue;
                    }
                    if threads <= waiting.len() {
                        if let Err(error) = self.start(&taken, &tell) {
                            tracing::warn!(target: "rho_coding_agent::session::folder_check", %error, "could not start looking for the sessions' folders");
                            break;
                        }
                        threads += 1;
                    }
                    lock(&self.asking).insert(at.to_path_buf(), disk.clone());
                    waiting.insert(at.to_path_buf(), disk.clone());
                    // `taken` is held here too, so this can't fail.
                    let _ = questions.send(at.to_path_buf());
                }
            }
            if waiting.is_empty() {
                return looked;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok((at, presence, disk)) = answers.recv_timeout(left) else {
                break;
            };
            let above = waiting.remove(&at).flatten();
            if presence != Presence::Gone {
                let below = below.remove(at.as_path()).unwrap_or_default();
                ready.entry(disk.or(above)).or_default().extend(below);
            }
            looked.0.insert(at, presence);
        }
        tracing::warn!(target: "rho_coding_agent::session::folder_check",
            unanswered = ?waiting.keys(),
            limit = ?self.limit,
            "folders did not answer in time (LOOK_LIMIT); the sessions in them stay listed"
        );
        looked
    }

    /// How many folders are asked about below those on `disk`: those the
    /// look under way is `waiting` for, answered or not until it takes the
    /// answer, as each has a thread, and those an earlier one gave up on.
    fn asked_on(&self, disk: &Option<Disk>, waiting: &HashMap<PathBuf, Option<Disk>>) -> usize {
        let asking = lock(&self.asking);
        let given_up = asking.iter().filter(|(at, _)| !waiting.contains_key(*at));
        let on_disk = given_up.chain(waiting).filter(|(_, on)| *on == disk);
        on_disk.count()
    }

    /// Starts a thread that answers `questions` through `tell` until the
    /// look that asks them ends.
    fn start(
        &self,
        questions: &Arc<Mutex<mpsc::Receiver<PathBuf>>>,
        tell: &mpsc::Sender<Answer>,
    ) -> std::io::Result<()> {
        let (questions, tell) = (Arc::clone(questions), tell.clone());
        let (ask, asking) = (Arc::clone(&self.ask), Arc::clone(&self.asking));
        // Not a blocking task of the runtime, which its stop would wait for.
        std::thread::Builder::new()
            .name("folder-check".into())
            .spawn(move || loop {
                // Let go of before it asks, so another thread takes the next.
                let next = lock(&questions).recv();
                let Ok(at) = next else { return };
                let (presence, disk) = ask(&at);
                lock(&asking).remove(&at);
                // Nobody waits any more when this fails.
                let _ = tell.send((at, presence, disk));
            })
            .map(drop)
    }
}

fn ask(folder: &Path) -> (Presence, Option<Disk>) {
    match std::fs::metadata(folder) {
        Ok(metadata) if metadata.is_dir() => (Presence::Here, Some(disk_of(folder, &metadata))),
        Ok(_) => (Presence::Gone, None),
        Err(error) if crate::git::is_missing(&error) && !is_unreachable(&error) => {
            (Presence::Gone, None)
        }
        Err(_) => (Presence::Unknown, None),
    }
}

#[cfg(unix)]
fn disk_of(_folder: &Path, metadata: &Metadata) -> Disk {
    Disk(std::os::unix::fs::MetadataExt::dev(metadata))
}

#[cfg(not(unix))]
fn disk_of(folder: &Path, _metadata: &Metadata) -> Disk {
    Disk(folder.ancestors().last().unwrap_or(folder).to_path_buf())
}

/// Whether `error`, which reads as nothing being at the path, says that the
/// server it names can't be reached.
#[cfg(windows)]
fn is_unreachable(error: &std::io::Error) -> bool {
    // ERROR_BAD_NETPATH and ERROR_BAD_NET_NAME, which std takes for
    // `NotFound`.
    matches!(error.raw_os_error(), Some(53 | 67))
}

#[cfg(not(windows))]
fn is_unreachable(_error: &std::io::Error) -> bool {
    false
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
#[path = "folder_check_tests.rs"]
mod tests;
