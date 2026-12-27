//! Pictures of a scenario's phases, for before and after comparisons.
//!
//! One set per process, off until [`start`]: many scenarios start their own
//! harnesses, and one run numbers the pictures of them all in order.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

use anyhow::{bail, Context, Result};

use crate::{
    artifacts::sanitize,
    screen::ScreenModel,
    svg::{render_screen_svg, SvgOptions},
};

static SHOTS: Mutex<Option<Shots>> = Mutex::new(None);

/// Writes a picture of each phase the harnesses of this process end to `dir`.
/// Refuses a directory with files in it: an old picture would pass for a new one.
pub fn start(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("could not create {}", dir.display()))?;
    if fs::read_dir(dir)?.next().is_some() {
        bail!("{} is not empty", dir.display());
    }
    *shots() = Some(Shots::new(dir));
    Ok(())
}

/// Stops taking pictures and returns those written, or the first failure.
pub fn finish() -> Result<Vec<PathBuf>> {
    shots().take().map_or(Ok(Vec::new()), |shots| shots.written)
}

pub(crate) fn take(phase: &str, screen: &ScreenModel) {
    if let Some(shots) = shots().as_mut() {
        shots.take(phase, screen);
    }
}

fn shots() -> MutexGuard<'static, Option<Shots>> {
    SHOTS.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Shots {
    dir: PathBuf,
    phases: usize,
    last: String,
    written: Result<Vec<PathBuf>>,
}

impl Shots {
    fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
            phases: 0,
            last: String::new(),
            written: Ok(Vec::new()),
        }
    }

    /// Skips a frame that equals the last one, but still counts its phase, so
    /// a name stands for the same phase whichever binary ran.
    fn take(&mut self, phase: &str, screen: &ScreenModel) {
        // Before rho's first frame there is nothing to show.
        if screen.contents().trim().is_empty() {
            return;
        }
        self.phases += 1;
        let svg = render_screen_svg(screen, &SvgOptions::default());
        let Ok(written) = &mut self.written else {
            return;
        };
        if svg == self.last {
            return;
        }
        let path = self
            .dir
            .join(format!("{:02}-{}.svg", self.phases, sanitize(phase)));
        match fs::write(&path, &svg) {
            Ok(()) => {
                written.push(path);
                self.last = svg;
            }
            Err(error) => {
                self.written =
                    Err(error).with_context(|| format!("could not write {}", path.display()));
            }
        }
    }
}

#[cfg(test)]
#[path = "shots_tests.rs"]
mod tests;
