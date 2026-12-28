//! A session's mark: how a person has organised it among their sessions
//! (done, snoozed, pinned, or put back), which the daemon keeps so that
//! every frontend shows the same list (`rho/session/mark`).
//!
//! The mark is the `mark` column of the session's index row, beside its
//! title: neither can be rebuilt from the transcript, so each write is made
//! durable, and a re-summary of the transcript keeps both. A session's
//! `updated_at` is the time of its newest transcript entry that is activity
//! (`SessionEntry::active_at`), so a mark, which writes no entry, never
//! moves it; clients lean on that to tell a session marked done from one
//! that was active since. Deleting a session removes its row and its mark
//! with it, and a fork is a new session with a row of its own, so it starts
//! with none.

use std::path::Path;

use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};

use super::{
    index::{open_index, open_index_to_read, sync_committed_writes},
    persistence::{session_root_in, unix_timestamp_secs, workspace_key, SessionStore},
    NoSessionFound, Session,
};

/// A session's mark. Every time is unix seconds on the clock that stamps
/// the session's saves, so it compares with `SessionSummary::updated_at`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum SessionMark {
    /// Finished with, as of `at`.
    Done { at: u64 },
    /// Hidden until `until`, which the person chose.
    Snoozed { until: u64 },
    /// Kept on top since `at`.
    Pinned { at: u64 },
    /// Put back on the active list at `at`.
    Kept { at: u64 },
}

impl SessionMark {
    /// Reads the `mark` column. A mark this Rho cannot read, as one a later
    /// Rho saved, reads as none, so the session stays listed.
    pub(super) fn decode(column: Option<String>) -> Option<Self> {
        serde_json::from_str(&column?).ok()
    }

    /// Whether it keeps a session last active at `active_at` out of the
    /// person's way at `now`: snoozed until later, or done with nothing
    /// since.
    fn puts_away(self, active_at: u64, now: u64) -> bool {
        match self {
            Self::Snoozed { until } => until > now,
            Self::Done { at } => active_at <= at,
            Self::Pinned { .. } | Self::Kept { .. } => false,
        }
    }
}

/// A mark a person asks for, before the store stamps the time it is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NewMark {
    Done,
    Snoozed { until: u64 },
    Pinned,
    Kept,
}

impl NewMark {
    /// The mark as saved at `now`: only a snooze's end is the person's own.
    pub(crate) fn at(self, now: u64) -> SessionMark {
        match self {
            Self::Done => SessionMark::Done { at: now },
            Self::Snoozed { until } => SessionMark::Snoozed { until },
            Self::Pinned => SessionMark::Pinned { at: now },
            Self::Kept => SessionMark::Kept { at: now },
        }
    }
}

/// A session's mark before and after a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MarkChange {
    pub(crate) before: Option<SessionMark>,
    pub(crate) after: Option<SessionMark>,
}

impl Session {
    /// Replaces this session's mark with what `change` makes of the one it
    /// has and of the time now, on the clock that stamps its saves. The
    /// session's `updated_at` stays as it was.
    pub(crate) fn change_mark(
        &self,
        change: impl FnOnce(Option<SessionMark>, u64) -> Option<SessionMark>,
    ) -> anyhow::Result<MarkChange> {
        change_mark(&self.session_root, &self.workspace_key, &self.id, change)
    }

    /// The session's `updated_at` as its index row lists it, which clients
    /// compare a done mark with; `None` while it is not indexed yet.
    pub(crate) fn listed_updated_at(&self) -> anyhow::Result<Option<u64>> {
        let row = listed(&self.session_root, &self.workspace_key, &self.id)?;
        Ok(row.map(|(_, updated_at)| updated_at))
    }

    /// The session's mark as its index row lists it; `None` for none, or
    /// while it is not indexed yet.
    pub(crate) fn listed_mark(&self) -> anyhow::Result<Option<SessionMark>> {
        let row = listed(&self.session_root, &self.workspace_key, &self.id)?;
        Ok(row.and_then(|(mark, _)| mark))
    }

    /// Whether the person put the session `rho_home` keeps under exactly
    /// `id`, whose last turn moved at `moved_at`, away
    /// ([`SessionMark::puts_away`]). `false` when nothing is saved under it.
    pub(crate) fn is_put_away(rho_home: &Path, id: &str, moved_at: u64) -> anyhow::Result<bool> {
        Ok(saved_mark(rho_home, id)?.is_some_and(|(mark, updated_at)| {
            mark.puts_away(updated_at.max(moved_at), unix_timestamp_secs())
        }))
    }

    /// Whether the session `rho_home` keeps under exactly `id`, whose last
    /// turn moved at `moved_at`, is marked done with nothing since. `false`
    /// when nothing is saved under it.
    pub(crate) fn is_done(rho_home: &Path, id: &str, moved_at: u64) -> anyhow::Result<bool> {
        let saved = saved_mark(rho_home, id)?;
        Ok(saved.is_some_and(|(mark, updated_at)| {
            matches!(mark, SessionMark::Done { at } if updated_at.max(moved_at) <= at)
        }))
    }

    /// [`Self::change_mark`] of the session saved under exactly `id`, in
    /// whichever workspace, among the sessions `rho_home` keeps, open or
    /// not: `None` when nothing is saved under it.
    pub(crate) fn change_mark_of(
        rho_home: &Path,
        id: &str,
        change: impl FnOnce(Option<SessionMark>, u64) -> Option<SessionMark>,
    ) -> anyhow::Result<Option<MarkChange>> {
        let root = session_root_in(rho_home);
        let Some(cwd) = SessionStore::workspace_of(&root, id)? else {
            return Ok(None);
        };
        match change_mark(&root, &workspace_key(&cwd), id, change) {
            Ok(change) => Ok(Some(change)),
            // Deleted since the lookup.
            Err(error) if error.is::<NoSessionFound>() => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// The mark and `updated_at` of the session `rho_home` keeps under exactly
/// `id`; `None` for one without a mark or with nothing saved under it.
fn saved_mark(rho_home: &Path, id: &str) -> anyhow::Result<Option<(SessionMark, u64)>> {
    let root = session_root_in(rho_home);
    let Some(cwd) = SessionStore::workspace_of(&root, id)? else {
        return Ok(None);
    };
    let row = listed(&root, &workspace_key(&cwd), id)?;
    Ok(row.and_then(|(mark, updated_at)| Some((mark?, updated_at))))
}

/// The mark and `updated_at` of the row `workspace_key` and `id` name;
/// `None` while the session is not indexed. Never waits for a save, as each
/// turn asks this at its start and its end.
fn listed(
    session_root: &Path,
    workspace_key: &str,
    id: &str,
) -> anyhow::Result<Option<(Option<SessionMark>, u64)>> {
    let connection = open_index_to_read(session_root)?;
    let connection = connection
        .lock()
        .expect("session index connection poisoned");
    let row = connection
        .query_row(
            "select mark, updated_at from sessions where workspace_key = ?1 and id = ?2",
            params![workspace_key, id],
            |row| Ok((SessionMark::decode(row.get(0)?), row.get(1)?)),
        )
        .optional()?;
    Ok(row)
}

/// Reads and replaces the mark of the row `workspace_key` and `id` name in
/// one write transaction, so two changes at once, from this process or
/// another, each see the other's mark or come before it.
fn change_mark(
    session_root: &Path,
    workspace_key: &str,
    id: &str,
    change: impl FnOnce(Option<SessionMark>, u64) -> Option<SessionMark>,
) -> anyhow::Result<MarkChange> {
    let connection = open_index(session_root)?;
    let mut connection = connection
        .lock()
        .expect("session index connection poisoned");
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let column = transaction
        .query_row(
            "select mark from sessions where workspace_key = ?1 and id = ?2",
            params![workspace_key, id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .ok_or_else(|| NoSessionFound {
            id_prefix: id.to_owned(),
        })?;
    let before = SessionMark::decode(column.clone());
    let after = change(before, unix_timestamp_secs());
    let saved = after.map(|mark| serde_json::to_string(&mark)).transpose()?;
    // Compared as saved, so clearing a mark this Rho cannot read removes it.
    let written = saved != column;
    if written {
        transaction.execute(
            "update sessions set mark = ?3 where workspace_key = ?1 and id = ?2",
            params![workspace_key, id, saved],
        )?;
    }
    transaction.commit()?;
    // Also when nothing was written, so asking again for a mark whose flush
    // failed flushes it. The mark is already visible; say so rather than
    // imply it was lost.
    sync_committed_writes(connection)
        .map_err(|error| error.context("mark saved but could not be flushed to disk"))?;
    Ok(MarkChange { before, after })
}

#[cfg(test)]
#[path = "mark_tests.rs"]
mod tests;
