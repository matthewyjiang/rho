//! Keeps the ages on surfaces true while nothing else happens.

use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};

use super::{SurfaceEntry, SurfaceView};
use crate::tui::{App, Entry};

/// The smallest step of an age.
const STEP: TimeDelta = TimeDelta::minutes(1);

impl SurfaceView {
    /// How long its ages stay true from `now` on, if it shows any. A clock
    /// that was set back makes them due as well.
    fn times_due_in(&self, now: DateTime<Utc>) -> Option<Duration> {
        let left = STEP - (now - self.now).abs();
        let left = || left.to_std().unwrap_or(Duration::ZERO);
        self.tree.tells_time.then(left)
    }
}

impl App {
    /// When the next surface has to be drawn again for its ages.
    pub(in crate::tui) fn surface_times_due_in(&self, now: DateTime<Utc>) -> Option<Duration> {
        let shown = self
            .history
            .entries()
            .iter()
            .filter_map(|entry| match entry {
                Entry::Surface(entry) => Some(entry),
                _ => None,
            });
        shown
            .chain(&self.surfaces.live)
            .filter_map(|entry| entry.view.as_ref()?.times_due_in(now))
            .min()
    }

    /// Draws the surfaces again whose ages are a minute old at `now`. Says
    /// whether there was one.
    pub(in crate::tui) fn tell_surface_times(&mut self, now: DateTime<Utc>) -> bool {
        if self.surface_times_due_in(now) != Some(Duration::ZERO) {
            return false;
        }
        let tell = |entry: &mut SurfaceEntry| {
            let due = |view: &&mut SurfaceView| view.times_due_in(now) == Some(Duration::ZERO);
            let view = entry.view.as_mut().filter(due);
            view.map(|view| view.now = now).is_some()
        };
        for entry in &mut self.surfaces.live {
            tell(entry);
        }
        let mut redraw = Vec::new();
        for (index, entry) in self.history.entries_mut().iter_mut().enumerate() {
            let Entry::Surface(entry) = entry else {
                continue;
            };
            if tell(entry) {
                redraw.push(index);
            }
        }
        self.history.lines_mut().resplice_entries(redraw);
        true
    }
}

#[cfg(test)]
#[path = "clock_tests.rs"]
mod tests;
