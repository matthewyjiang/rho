//! Reading a settings file that another program may be saving right now.
//!
//! An editor, a shell's `>`, and `std::fs::write` empty a file before they
//! fill it. What rho reads in between can be empty, or cut off and still
//! valid TOML, with every later setting at its default: a permission mode of
//! Bypass, another credential store. So a file that changed since rho last
//! read it counts only once it has stayed the same for [`QUIET`], or
//! [`QUIET_WITHOUT_MODE`] when it lost its permission mode or, in a process
//! that has not read it before, sets none. A file that keeps
//! changing past the wait is an error, never settings.
//!
//! A file unchanged since rho read it costs one read, and so does one whose
//! times say it was last written before [`QUIET`] began. The times are not
//! trusted further than that: one in the future counts as just written, and
//! text that lost something since the last read waits [`QUIET`] whatever they
//! say.
//!
//! What this cannot catch: a program that stops for longer than the wait
//! with a file on disk that loads, and a cut-off file whose times wrongly say
//! it is old, unless it lost something since the last read. A process that
//! has not read the file before waits only [`QUIET`] for one that is
//! missing: the times of its directory tell little about it.

use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};

use crate::{
    config::{permission_mode_in, FileMode},
    config_writer::{replace_if_unchanged, ReplaceError, Replacement},
};

/// How long a file must stay the same. The longest a half-written file was
/// measured to stay as it was, over saves by vim, nano, a shell, Node.js and
/// `std::fs::write` on an idle and on an overloaded machine, was 65 ms.
const QUIET: Duration = Duration::from_millis(250);

/// The quiet time of a file that may not have its stricter permission mode
/// yet, which would leave new sessions in Bypass. A file last written longer
/// ago than this waits only [`QUIET`].
const QUIET_WITHOUT_MODE: Duration = Duration::from_secs(2);

/// How much longer than its quiet time a file that keeps changing is waited
/// for.
const PATIENCE: Duration = Duration::from_secs(2);

/// The coarsest step a file system keeps times in: FAT's.
const COARSE: Duration = Duration::from_secs(2);

/// How often a waiting read looks at the file.
const STEP: Duration = Duration::from_millis(50);

/// The last look at a settings file whose text counted.
#[derive(Default)]
struct Settled {
    look: Look,
    /// Whether the last text that parsed set a permission mode stricter
    /// than the default.
    restricted: bool,
}

/// What one look at a file found.
#[derive(Clone, Default)]
struct Look {
    /// `None` when no file is there.
    text: Option<Vec<u8>>,
    /// When it last changed, or, with no file there, its directory did;
    /// `None` when unknown, or it changed during the look.
    changed: Option<Times>,
}

/// The text of the settings file `path`, or `None` when no file is there,
/// once it is not in the middle of being saved. Blocks up to a few seconds
/// after someone else changed the file, and fails with
/// [`io::ErrorKind::ResourceBusy`] if it is still changing then.
pub(crate) fn read(path: &Path) -> io::Result<Option<String>> {
    let mut reading = Reading::start(path)?;
    while !reading.settled()? {
        clock::pause(STEP);
        reading.look_again()?;
    }
    reading.finish()
}

/// [`read`], waiting without blocking the thread.
pub(crate) async fn read_async(path: &Path) -> io::Result<Option<String>> {
    let mut reading = Reading::start(path)?;
    while !reading.settled()? {
        clock::pause_async(STEP).await;
        reading.look_again()?;
    }
    reading.finish()
}

/// Fails with [`still_saving`] where [`read`] would wait for the file at
/// `path`. A file that stays the same from one call to a later one for its
/// quiet time is taken, so asking again gets an answer.
pub(crate) fn check_settled(path: &Path) -> io::Result<()> {
    static WAITING: LazyLock<Mutex<HashMap<PathBuf, (Look, SystemTime)>>> =
        LazyLock::new(Mutex::default);
    let reading = Reading::start(path)?;
    let now = clock::now();
    let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    let same_for = waiting
        .get(path)
        .filter(|(look, _)| look.found_the_same_as(&reading.look))
        .and_then(|(_, since)| now.duration_since(*since).ok());
    if same_for.unwrap_or_default() >= reading.quiet {
        waiting.remove(path);
        remember(path, &reading.look);
        return Ok(());
    }
    if same_for.is_none() {
        waiting.insert(path.to_owned(), (reading.look, now));
    }
    Err(still_saving())
}

/// A read under way, which looks at the file every [`STEP`].
struct Reading<'a> {
    path: &'a Path,
    look: Look,
    /// How long the file must stay as `look` has it.
    quiet: Duration,
    /// Whether this process has not read the file before.
    first: bool,
    same_for: Duration,
    waited: Duration,
}

impl<'a> Reading<'a> {
    fn start(path: &'a Path) -> io::Result<Self> {
        let look = Look::at(path)?;
        let settled = settled();
        let last = settled.get(path);
        let quiet = if last.is_some_and(|last| look.found_the_same_as(&last.look)) {
            Duration::ZERO
        } else {
            let quiet = quiet_for(last, &look);
            let waits =
                look.changed_within(quiet) || last.is_some_and(|last| look.lost_some_of(last));
            if waits {
                quiet
            } else {
                Duration::ZERO
            }
        };
        Ok(Self {
            path,
            quiet,
            first: last.is_none(),
            // Nothing else tells a first read how long the file has stayed
            // the same. Times seen to change meanwhile are not trusted.
            same_for: match (last, look.changed) {
                (None, Some(times)) => times.age(clock::now()).unwrap_or_default(),
                _ => Duration::ZERO,
            },
            look,
            waited: Duration::ZERO,
        })
    }

    /// Whether the text counts now; an error once the wait is over.
    ///
    /// A first read waits for a missing mode no longer than
    /// [`QUIET_WITHOUT_MODE`] in all, also when the file changes meanwhile:
    /// after that, [`QUIET`] since the last change is enough.
    fn settled(&self) -> io::Result<bool> {
        let quiet = if self.first && self.waited >= QUIET_WITHOUT_MODE {
            QUIET
        } else {
            self.quiet
        };
        if self.same_for >= quiet {
            return Ok(true);
        }
        if self.waited >= quiet + PATIENCE {
            return Err(still_saving());
        }
        Ok(false)
    }

    /// Looks at the file again, one [`STEP`] after the last look.
    fn look_again(&mut self) -> io::Result<()> {
        self.waited += STEP;
        let next = Look::at(self.path)?;
        if next.found_the_same_as(&self.look) {
            self.same_for += STEP;
        } else {
            self.same_for = Duration::ZERO;
            self.quiet = quiet_for(settled().get(self.path), &next);
            self.look = next;
        }
        Ok(())
    }

    fn finish(self) -> io::Result<Option<String>> {
        remember(self.path, &self.look);
        text(self.look.text)
    }
}

/// The error of a file that is still changing when the wait ends.
pub(crate) fn still_saving() -> io::Error {
    io::Error::new(
        io::ErrorKind::ResourceBusy,
        "it is still being saved; try again",
    )
}

/// Whether `error`, of loading a settings file, is [`still_saving`].
pub(crate) fn is_still_saving(error: &anyhow::Error) -> bool {
    error
        .chain()
        .filter_map(|cause| cause.downcast_ref::<io::Error>())
        .any(|error| error.kind() == io::ErrorKind::ResourceBusy)
}

/// Replaces the settings file `path` with `text` at once, so no reader sees
/// half of it, if it still holds `read`; `None` expects no file there.
/// Reading back what it wrote waits for nothing here.
pub(crate) fn replace(
    path: &Path,
    read: Option<&str>,
    text: &str,
) -> Result<Replacement, ReplaceError> {
    let replaced = replace_if_unchanged(path, read.map(str::as_bytes), text.as_bytes())?;
    if replaced == Replacement::Done {
        let written = Look {
            text: Some(text.as_bytes().to_vec()),
            changed: last_change(path),
        };
        remember(path, &written);
    }
    Ok(replaced)
}

impl Look {
    fn at(path: &Path) -> io::Result<Self> {
        let before = last_change(path);
        let text = match std::fs::read(path) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let changed = match &text {
            Some(_) => before.filter(|before| last_change(path) == Some(*before)),
            None => directory(path).and_then(|directory| last_change(&directory)),
        };
        Ok(Self { text, changed })
    }

    /// Whether the file may have been written, or removed to be written
    /// anew, within the last `time`.
    fn changed_within(&self, time: Duration) -> bool {
        match self.changed {
            Some(changed) => changed.age(clock::now()).is_none_or(|age| age < time),
            None => self.text.is_some(),
        }
    }

    /// Whether nobody wrote the file between the looks: a save that empties
    /// it may pass through text it held before. Other files may come and go
    /// in the directory of one that is not there.
    fn found_the_same_as(&self, other: &Self) -> bool {
        self.text == other.text && (self.text.is_none() || self.changed == other.changed)
    }

    fn lost_some_of(&self, last: &Settled) -> bool {
        let len = |text: &Option<Vec<u8>>| text.as_ref().map_or(0, Vec::len);
        len(&self.text) < len(&last.look.text) || self.may_miss_its_mode(Some(last))
    }

    /// Whether the text may be without a stricter permission mode only
    /// because it is not whole: it had one in the last read, or, with no
    /// such read, it names none. A file that is not there says nothing of
    /// what it held.
    fn may_miss_its_mode(&self, last: Option<&Settled>) -> bool {
        match (self.text.as_deref().map(permission_mode_in), last) {
            (Some(FileMode::Stricter | FileMode::Default), _) => false,
            (Some(FileMode::Unset | FileMode::Unreadable) | None, Some(last)) => last.restricted,
            (Some(FileMode::Unset | FileMode::Unreadable), None) => true,
            (None, None) => false,
        }
    }
}

/// The directory the file at `path` is in, past any links, or would be.
fn directory(path: &Path) -> Option<PathBuf> {
    let destination = crate::config_writer::link_destination(path);
    let directory = destination.parent()?;
    Some(if directory.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        directory.to_owned()
    })
}

/// The times a file system keeps of a file's last change.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Times {
    modified: SystemTime,
    /// Unix's change time, which a sync that sets the modification time
    /// cannot set.
    #[cfg(unix)]
    changed: SystemTime,
}

impl Times {
    /// How long ago the file last changed, by the latest of its times that
    /// is not in the future; `None` when all are. A time in whole seconds
    /// may be up to [`COARSE`] too early.
    fn age(self, now: SystemTime) -> Option<Duration> {
        [
            self.modified,
            #[cfg(unix)]
            self.changed,
        ]
        .into_iter()
        .filter_map(|time| {
            let age = now.duration_since(time).ok()?;
            let whole = time
                .duration_since(SystemTime::UNIX_EPOCH)
                .is_ok_and(|since| since.subsec_nanos() == 0);
            Some(if whole {
                age.saturating_sub(COARSE)
            } else {
                age
            })
        })
        .min()
    }
}

fn last_change(path: &Path) -> Option<Times> {
    let metadata = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    Some(Times {
        modified: metadata.modified().ok()?,
        #[cfg(unix)]
        changed: SystemTime::UNIX_EPOCH
            + Duration::new(
                u64::try_from(metadata.ctime()).ok()?,
                u32::try_from(metadata.ctime_nsec()).ok()?,
            ),
    })
}

fn quiet_for(last: Option<&Settled>, look: &Look) -> Duration {
    if look.may_miss_its_mode(last) && look.changed_within(QUIET_WITHOUT_MODE) {
        QUIET_WITHOUT_MODE
    } else {
        QUIET
    }
}

fn text(text: Option<Vec<u8>>) -> io::Result<Option<String>> {
    text.map(String::from_utf8)
        .transpose()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.utf8_error()))
}

/// What each settings file held when rho last used it.
fn settled() -> MutexGuard<'static, HashMap<PathBuf, Settled>> {
    static SETTLED: LazyLock<Mutex<HashMap<PathBuf, Settled>>> = LazyLock::new(Mutex::default);
    SETTLED.lock().unwrap_or_else(PoisonError::into_inner)
}

fn remember(path: &Path, look: &Look) {
    let mut settled = settled();
    let last = settled.entry(path.to_owned()).or_default();
    // Every touch of a file passes here, and most find it unchanged.
    if look.found_the_same_as(&last.look) {
        return;
    }
    last.restricted = match look.text.as_deref().map(permission_mode_in) {
        Some(FileMode::Stricter) => true,
        Some(FileMode::Default | FileMode::Unset) | None => false,
        // Never used, so it lifts no restriction.
        Some(FileMode::Unreadable) => last.restricted,
    };
    last.look = look.clone();
}

#[cfg(not(test))]
mod clock {
    use std::time::{Duration, SystemTime};

    pub(super) fn now() -> SystemTime {
        SystemTime::now()
    }

    /// Sleeps, letting a runtime worker's other tasks move to another
    /// thread first.
    pub(super) fn pause(step: Duration) {
        use tokio::runtime::{Handle, RuntimeFlavor};
        match Handle::try_current().map(|handle| handle.runtime_flavor()) {
            Ok(RuntimeFlavor::MultiThread) => {
                tokio::task::block_in_place(|| std::thread::sleep(step));
            }
            _ => std::thread::sleep(step),
        }
    }

    pub(super) async fn pause_async(step: Duration) {
        tokio::time::sleep(step).await;
    }
}

/// A clock a test moves: no pause takes real time, and until it is set every
/// file counts as just changed, however slow the test's machine.
#[cfg(test)]
pub(crate) mod clock {
    use std::{
        cell::RefCell,
        time::{Duration, SystemTime},
    };

    type OnPause = Box<dyn FnMut(Duration)>;

    thread_local! {
        static NOW: RefCell<Option<SystemTime>> = const { RefCell::new(None) };
        static ON_PAUSE: RefCell<Option<OnPause>> = const { RefCell::new(None) };
    }

    /// The time this thread's reads see from now on.
    pub(crate) fn set_now(now: SystemTime) {
        NOW.set(Some(now));
    }

    /// Calls `on_pause` in place of each pause of this thread's reads, with
    /// how long it would take: what another program does meanwhile.
    pub(crate) fn on_pause(on_pause: impl FnMut(Duration) + 'static) {
        ON_PAUSE.set(Some(Box::new(on_pause)));
    }

    pub(super) fn now() -> SystemTime {
        NOW.with_borrow(|now| now.unwrap_or(SystemTime::UNIX_EPOCH))
    }

    pub(super) fn pause(step: Duration) {
        ON_PAUSE.with_borrow_mut(|on_pause| {
            if let Some(on_pause) = on_pause {
                on_pause(step);
            }
        });
    }

    pub(super) async fn pause_async(step: Duration) {
        pause(step);
        tokio::task::yield_now().await;
    }
}

#[cfg(test)]
#[path = "settled_file_tests.rs"]
mod tests;
