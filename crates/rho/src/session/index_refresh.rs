//! Reconciles the index after a list has answered from it: one pass at a
//! time, however many lists ask.

use std::{
    collections::BTreeSet,
    panic::{catch_unwind, AssertUnwindSafe},
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
};

use super::{reconcile_sessions, OpenIndex, ReconcileScope};
use crate::sqlite_support::extended_code;

/// What lists asked to have reconciled.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Wanted {
    All,
    /// By workspace key.
    Workspaces(BTreeSet<String>),
}

impl Wanted {
    pub(super) fn workspace(key: String) -> Self {
        Self::Workspaces(BTreeSet::from([key]))
    }

    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Workspaces(mut keys), Self::Workspaces(more)) => {
                keys.extend(more);
                Self::Workspaces(keys)
            }
            (Self::All, _) | (_, Self::All) => Self::All,
        }
    }

    fn scopes(self) -> Vec<ReconcileScope> {
        match self {
            Self::All => vec![ReconcileScope::All],
            Self::Workspaces(keys) => keys
                .into_iter()
                .map(|workspace_key| ReconcileScope::Workspace { workspace_key })
                .collect(),
        }
    }
}

#[derive(Debug, Default)]
enum State {
    #[default]
    Idle,
    /// `next` is what was asked for since the running pass began, which may
    /// already have read past what changed.
    Running { next: Option<Wanted> },
}

#[derive(Debug, Default)]
pub(super) struct Refresh(Mutex<State>);

impl Refresh {
    /// Runs `pass` for `wanted` on a thread of its own, or once more after
    /// the one running now.
    fn request(self: &Arc<Self>, wanted: Wanted, pass: impl Fn(Wanted) + Send + 'static) {
        {
            let mut state = self.state();
            if let State::Running { next } = &mut *state {
                *next = Some(match next.take() {
                    Some(earlier) => earlier.and(wanted),
                    None => wanted,
                });
                return;
            }
            *state = State::Running { next: None };
        }
        let refresh = Arc::clone(self);
        let started = thread::Builder::new()
            .name("session-index-refresh".to_owned())
            .spawn(move || {
                let mut wanted = Some(wanted);
                while let Some(now) = wanted {
                    // A panic must not leave the state at running, which
                    // would end every later refresh.
                    let _ = catch_unwind(AssertUnwindSafe(|| pass(now)));
                    wanted = refresh.next();
                }
            });
        if let Err(error) = started {
            tracing::warn!(%error, "could not start the session index's refresh thread");
            *self.state() = State::Idle;
        }
    }

    fn next(&self) -> Option<Wanted> {
        let mut state = self.state();
        let next = match std::mem::take(&mut *state) {
            State::Running { next } => next,
            State::Idle => None,
        };
        if next.is_some() {
            *state = State::Running { next: None };
        }
        next
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Has the index of `session_root` reconciled soon for what is `wanted`,
/// without waiting for it.
pub(super) fn reconcile_soon(index: &OpenIndex, session_root: &Path, wanted: Wanted) {
    let session_root = session_root.to_owned();
    index.refresh.request(wanted, move |wanted| {
        for scope in wanted.scopes() {
            if let Err(error) = reconcile_sessions(&session_root, scope) {
                tracing::warn!(
                    sqlite_code = extended_code(&error),
                    error = %format_args!("{error:#}"),
                    "could not reconcile the session index after a list"
                );
            }
        }
    });
}

#[cfg(test)]
#[path = "index_refresh_tests.rs"]
mod tests;
