//! Which of the folders saved sessions name are still there, asked so that
//! a disk that stopped answering, such as a network mount whose server is
//! gone, holds up no answer about the others.
//!
//! A file system call that hangs can't be cancelled: it holds its thread
//! until the disk answers. So a look asks on threads of its own, which
//! neither the caller nor the daemon's stop waits for, and gives them
//! [`LOOK_LIMIT`]. It asks from the root down, each folder once and only
//! after the one above it answered: a mount that hangs is asked about
//! itself, never about what is in it. Until it answers, later looks don't
//! ask again, so it holds one thread however many sessions are on it and
//! however often they are listed.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{mpsc, Arc, LazyLock, Mutex, MutexGuard, PoisonError},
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

/// The most folders a look asks about at once.
//
// The list above, with 20 ms a call, took 3.1 s one at a time and 0.44 s at
// 8. Chosen; more would only help a slower disk.
const ASKS_AT_ONCE: usize = 8;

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
    static CHECKS: LazyLock<FolderChecks> =
        LazyLock::new(|| FolderChecks::new(LOOK_LIMIT, Arc::new(ask)));
    CHECKS.look(folders)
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

/// Asks about one folder, for as long as its disk takes.
type Ask = Arc<dyn Fn(&Path) -> Presence + Send + Sync>;

struct FolderChecks {
    limit: Duration,
    ask: Ask,
    /// The folders asked about that have not answered, each holding a
    /// thread.
    asking: Arc<Mutex<HashSet<PathBuf>>>,
    /// Held by the one look at a time, so what `asking` has as a look
    /// starts is what an earlier one gave up on.
    looking: Mutex<()>,
}

impl FolderChecks {
    fn new(limit: Duration, ask: Ask) -> Self {
        Self {
            limit,
            ask,
            asking: Arc::default(),
            looking: Mutex::default(),
        }
    }

    fn look<'a>(&self, folders: impl IntoIterator<Item = &'a Path>) -> Looked {
        let _one = lock(&self.looking);
        let deadline = Instant::now() + self.limit;
        // What to ask about once the folder above has answered, and what to
        // ask about now.
        let mut below: HashMap<&Path, Vec<&Path>> = HashMap::new();
        let mut ready: Vec<&Path> = Vec::new();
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
                        ready.push(at);
                        break;
                    }
                }
            }
        }
        let mut looked = Looked::default();
        let (questions, taken) = mpsc::channel();
        let taken = Arc::new(Mutex::new(taken));
        let (tell, answers) = mpsc::channel();
        let mut threads = 0;
        let mut waiting: HashSet<PathBuf> = HashSet::new();
        loop {
            while waiting.len() < ASKS_AT_ONCE {
                let Some(at) = ready.pop() else { break };
                if lock(&self.asking).contains(at) {
                    continue;
                }
                waiting.insert(at.to_path_buf());
                // `taken` is held here too, so this can't fail.
                let _ = questions.send(at.to_path_buf());
                if threads < waiting.len() {
                    match self.start(&taken, &tell) {
                        Ok(()) => threads += 1,
                        Err(error) => {
                            tracing::warn!(%error, "could not start looking for the sessions' folders");
                        }
                    }
                }
            }
            if waiting.is_empty() {
                return looked;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok((at, presence)) = answers.recv_timeout(left) else {
                break;
            };
            waiting.remove(&at);
            if presence != Presence::Gone {
                ready.extend(below.remove(at.as_path()).unwrap_or_default());
            }
            looked.0.insert(at, presence);
        }
        tracing::warn!(
            unanswered = ?waiting,
            limit = ?self.limit,
            "folders did not answer in time (LOOK_LIMIT); the sessions in them stay listed"
        );
        looked
    }

    /// Starts a thread that answers `questions` through `tell` until the
    /// look that asks them ends.
    fn start(
        &self,
        questions: &Arc<Mutex<mpsc::Receiver<PathBuf>>>,
        tell: &mpsc::Sender<(PathBuf, Presence)>,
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
                lock(&asking).insert(at.clone());
                let presence = ask(&at);
                lock(&asking).remove(&at);
                // Nobody waits any more when this fails.
                let _ = tell.send((at, presence));
            })
            .map(drop)
    }
}

fn ask(folder: &Path) -> Presence {
    match std::fs::metadata(folder) {
        Ok(metadata) if metadata.is_dir() => Presence::Here,
        Ok(_) => Presence::Gone,
        Err(error) if crate::git::is_missing(&error) => Presence::Gone,
        Err(_) => Presence::Unknown,
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
#[path = "folder_check_tests.rs"]
mod tests;
