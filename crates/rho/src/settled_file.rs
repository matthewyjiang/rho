//! Reading a settings file that another program may be saving right now.
//!
//! An editor, a shell's `>`, and `std::fs::write` empty a file before they
//! fill it. What rho reads in between can be empty, or cut off and still
//! valid TOML, with every later setting at its default: a permission mode of
//! Bypass, another credential store. So text rho has not used before counts
//! only once the file has stayed the same for [`QUIET`]. A file that keeps
//! changing past the wait is an error, never settings.
//!
//! A file rho already read costs one read, and so does one whose times say
//! it was last written before [`QUIET`] began. The times are not trusted
//! further than that: one in the future counts as just written, and text
//! that lost something since the last read waits whatever they say.
//!
//! What this cannot catch: a program that stops for longer than the wait
//! with a file on disk that loads.

use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, OnceLock, PoisonError},
    time::{Duration, SystemTime},
};

/// How long a file must stay the same. The longest a half-written file was
/// measured to stay as it was, over saves by vim, nano, a shell, Node.js and
/// `std::fs::write` on an idle and on an overloaded machine, was 65 ms.
const QUIET: Duration = Duration::from_millis(250);

/// [`QUIET`] for a file that no longer sets the permission mode it did,
/// which leaves new sessions in Bypass.
const QUIET_WITHOUT_MODE: Duration = Duration::from_secs(2);

/// How much longer than its quiet time a file that keeps changing is waited
/// for.
const PATIENCE: Duration = Duration::from_secs(2);

/// How often a waiting read looks at the file.
const STEP: Duration = Duration::from_millis(50);

/// Text of a settings file that counts.
#[derive(Default)]
struct Settled {
    /// `None` for a file that was not there.
    text: Option<Vec<u8>>,
    /// Whether the last text that parsed set a permission mode stricter
    /// than the default.
    restricts: bool,
}

/// What one look at a file found.
#[derive(PartialEq, Eq)]
struct Look {
    /// `None` when no file is there.
    text: Option<Vec<u8>>,
    /// When it last changed; `None` when unknown, or it changed during the
    /// look.
    changed: Option<SystemTime>,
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

/// A read under way, which looks at the file every [`STEP`].
struct Reading<'a> {
    path: &'a Path,
    look: Look,
    /// How long the file must stay as `look` has it.
    quiet: Duration,
    same_for: Duration,
    waited: Duration,
}

impl<'a> Reading<'a> {
    fn start(path: &'a Path) -> io::Result<Self> {
        let look = Look::at(path)?;
        let settled = settled();
        let last = settled.get(path);
        let waits = last.is_none_or(|last| last.text != look.text)
            && (look.just_changed() || last.is_some_and(|last| look.lost_some_of(last)));
        Ok(Self {
            path,
            quiet: if waits {
                quiet_for(last, &look)
            } else {
                Duration::ZERO
            },
            look,
            same_for: Duration::ZERO,
            waited: Duration::ZERO,
        })
    }

    /// Whether the text counts now; an error once the wait is over.
    fn settled(&self) -> io::Result<bool> {
        if self.same_for >= self.quiet {
            return Ok(true);
        }
        if self.waited >= self.quiet + PATIENCE {
            return Err(io::Error::new(
                io::ErrorKind::ResourceBusy,
                "it is still being saved; try again",
            ));
        }
        Ok(false)
    }

    /// Looks at the file again, one [`STEP`] after the last look.
    fn look_again(&mut self) -> io::Result<()> {
        self.waited += STEP;
        let next = Look::at(self.path)?;
        if next == self.look {
            self.same_for += STEP;
        } else {
            self.same_for = Duration::ZERO;
            self.quiet = quiet_for(settled().get(self.path), &next);
            self.look = next;
        }
        Ok(())
    }

    fn finish(self) -> io::Result<Option<String>> {
        remember(self.path, self.look.text.clone());
        text(self.look.text)
    }
}

/// Records that rho itself just replaced `path` with `text`, whole, so
/// reading it back waits for nothing.
pub(crate) fn wrote(path: &Path, text: &str) {
    remember(path, Some(text.as_bytes().to_vec()));
}

impl Look {
    fn at(path: &Path) -> io::Result<Self> {
        let before = last_change(path);
        let text = match std::fs::read(path) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        Ok(Self {
            text,
            changed: before.filter(|before| last_change(path) == Some(*before)),
        })
    }

    /// Whether the file may have been written within [`QUIET`]. No file, as
    /// before anyone set rho up, was not.
    fn just_changed(&self) -> bool {
        self.text.is_some()
            && !self.changed.is_some_and(|changed| {
                clock::now()
                    .duration_since(changed)
                    .is_ok_and(|age| age >= QUIET)
            })
    }

    fn lost_some_of(&self, last: &Settled) -> bool {
        let len = |text: &Option<Vec<u8>>| text.as_ref().map_or(0, Vec::len);
        len(&self.text) < len(&last.text) || (last.restricts && !self.restricts())
    }

    fn restricts(&self) -> bool {
        self.text.as_deref().and_then(restricts).unwrap_or(false)
    }
}

/// When the file at `path` last changed, by the later of its times: a sync
/// that sets the modification time back cannot set back the change time
/// Unix keeps.
fn last_change(path: &Path) -> Option<SystemTime> {
    let metadata = std::fs::metadata(path).ok()?;
    let modified = metadata.modified().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let changed = SystemTime::UNIX_EPOCH
            + Duration::new(
                u64::try_from(metadata.ctime()).ok()?,
                u32::try_from(metadata.ctime_nsec()).ok()?,
            );
        Some(modified.max(changed))
    }
    #[cfg(not(unix))]
    Some(modified)
}

fn quiet_for(last: Option<&Settled>, look: &Look) -> Duration {
    if last.is_some_and(|last| last.restricts) && !look.restricts() {
        QUIET_WITHOUT_MODE
    } else {
        QUIET
    }
}

/// Whether `text` sets a permission mode stricter than the default; `None`
/// when it does not parse.
fn restricts(text: &[u8]) -> Option<bool> {
    let doc = std::str::from_utf8(text)
        .ok()?
        .parse::<toml_edit::DocumentMut>()
        .ok()?;
    let mode = doc
        .get("behavior")
        .and_then(|behavior| behavior.get("permission_mode"));
    Some(mode.is_some_and(|mode| mode.as_str() != Some("bypass")))
}

fn text(text: Option<Vec<u8>>) -> io::Result<Option<String>> {
    text.map(String::from_utf8)
        .transpose()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.utf8_error()))
}

/// What each settings file held when rho last used it.
fn settled() -> MutexGuard<'static, HashMap<PathBuf, Settled>> {
    static SETTLED: OnceLock<Mutex<HashMap<PathBuf, Settled>>> = OnceLock::new();
    SETTLED
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

fn remember(path: &Path, text: Option<Vec<u8>>) {
    let mut settled = settled();
    let last = settled.entry(path.to_owned()).or_default();
    // A file that does not parse is never used, so it lifts no restriction.
    last.restricts = text
        .as_deref()
        .map_or(Some(false), restricts)
        .unwrap_or(last.restricts);
    last.text = text;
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

/// A clock a test moves: no pause takes real time.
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
        NOW.with_borrow(|now| now.unwrap_or_else(SystemTime::now))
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
