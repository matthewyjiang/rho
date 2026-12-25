//! Who sees what a session runs without when a hooks file is wrong.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use super::{diagnostics::missing_hook, HookConfigError};

/// Whether a person is there as a session opens, who would see a warning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Presence {
    PersonThere,
    /// A trigger's run, a script's, or one Rho opens by itself.
    NobodyThere,
}

/// Whether a person watches a session, and the hooks they are told it
/// misses. Clones share the list; a session or subagent it starts has a list
/// of its own ([`Self::of_started`]).
#[derive(Clone)]
pub(crate) struct Watch {
    presence: Presence,
    missing: Arc<Missing>,
}

#[derive(Default)]
struct Missing {
    /// With those of what it started.
    hooks: Mutex<Vec<HookConfigError>>,
    /// The session's own alone.
    own: Mutex<Vec<HookConfigError>>,
    /// The list of the session that started this one, which gets all of it
    /// too.
    starters: Option<Arc<Missing>>,
    /// The lists of what this one started, while it runs.
    started: Mutex<Vec<Weak<Missing>>>,
}

impl Missing {
    fn hooks(&self) -> MutexGuard<'_, Vec<HookConfigError>> {
        // Only ever pushed to or replaced whole.
        self.hooks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn own(&self) -> MutexGuard<'_, Vec<HookConfigError>> {
        // Only ever pushed to or replaced whole.
        self.own.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn started(&self) -> MutexGuard<'_, Vec<Weak<Missing>>> {
        // Only ever pushed to or pruned.
        self.started.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// An empty list, told in `starters` too.
    fn under(starters: Option<Arc<Missing>>) -> Arc<Self> {
        let list = Arc::new(Self {
            starters,
            ..Self::default()
        });
        if let Some(starters) = &list.starters {
            let mut started = starters.started();
            started.retain(|list| list.strong_count() > 0);
            started.push(Arc::downgrade(&list));
        }
        list
    }
}

/// Adds those of `more` that `hooks` does not hold.
fn add(hooks: &mut Vec<HookConfigError>, more: &[HookConfigError]) {
    for hook in more {
        if !hooks.contains(hook) {
            hooks.push(hook.clone());
        }
    }
}

impl Watch {
    pub(crate) fn new(presence: Presence) -> Self {
        Self {
            presence,
            missing: Arc::default(),
        }
    }

    /// The watch of a session or subagent this one's starts or reopens: the same person
    /// or nobody, told in this one's list too, and so up to the first
    /// session.
    pub(crate) fn of_started(&self) -> Self {
        Self {
            presence: self.presence,
            missing: Missing::under(Some(Arc::clone(&self.missing))),
        }
    }

    /// The watch of this session opened again, as `presence` is now.
    pub(crate) fn reopened(&self, presence: Presence) -> Self {
        Self {
            presence,
            missing: Missing::under(self.missing.starters.clone()),
        }
    }

    pub(crate) fn presence(&self) -> Presence {
        self.presence
    }

    /// What the session, and those it started, run without, as of when each
    /// loaded its hooks.
    pub(crate) fn missing(&self) -> Vec<HookConfigError> {
        self.missing.hooks().clone()
    }

    /// What the session itself runs without.
    pub(crate) fn own_missing(&self) -> Vec<HookConfigError> {
        self.missing.own().clone()
    }

    /// [`Self::missing`], as the protocol lists it.
    pub(crate) fn reported(&self) -> Vec<rho_protocol::MissingHook> {
        self.missing().iter().map(missing_hook).collect()
    }

    /// Tells of `missing`, but for what was told already.
    pub(super) fn tell(&self, missing: &[HookConfigError]) {
        add(&mut self.missing.own(), missing);
        let mut told = Some(&self.missing);
        while let Some(list) = told {
            add(&mut list.hooks(), missing);
            told = list.starters.as_ref();
        }
    }

    /// `missing` in place of what the session itself was told, as a reload
    /// finds. What it started keeps what it misses, for as long as it runs.
    pub(super) fn replace(&self, missing: &[HookConfigError]) {
        self.missing.own().clear();
        {
            // Held throughout, so nothing told meanwhile is lost. Only a
            // starter's list is ever held while one it started is read.
            let mut hooks = self.missing.hooks();
            hooks.clear();
            add(&mut hooks, missing);
            for started in self.missing.started().iter().filter_map(Weak::upgrade) {
                add(&mut hooks, &started.hooks());
            }
        }
        self.tell(missing);
    }
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;
