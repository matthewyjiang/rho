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

use rho_protocol::Place;
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};

use super::{
    index::{open_index, open_index_to_read, sync_committed_writes},
    persistence::{session_root_in, unix_timestamp_secs, workspace_key, SessionStore},
    NoSessionFound, Session,
};

/// A session's mark. Every time is unix seconds on the clock that stamps
/// the session's saves, so it compares with `SessionSummary::updated_at`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum SessionMark {
    /// Finished with, as of `at`.
    Done { at: u64 },
    /// Hidden until `until`, which the person chose.
    Snoozed { until: u64 },
    /// Kept on top since `at`, at `place` among the pinned ones once the
    /// person moved it.
    Pinned {
        at: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        place: Option<Place>,
    },
    /// Put back on the active list at `at`.
    Kept { at: u64 },
}

impl SessionMark {
    /// Reads the `mark` column. A mark this Rho cannot read, as one a later
    /// Rho saved, reads as none, so the session stays listed.
    pub(super) fn decode(column: Option<String>) -> Option<Self> {
        serde_json::from_str(&column?).ok()
    }

    /// The mark a session last active at `active_at` shows, given the
    /// one a person `saved` and when its work was over, in unix
    /// milliseconds, if it is: done, unless the person set it apart. A pinned
    /// session stays pinned, one put back since its work was over stays on the
    /// active list, and so does one whose snooze ended since, or snoozed then.
    pub(crate) fn shown(
        saved: Option<Self>,
        finished_at: Option<u64>,
        active_at: u64,
    ) -> Option<Self> {
        let finished_at = finished_at.map(|at| at / 1000);
        match (&saved, finished_at) {
            (Some(Self::Pinned { .. }), _) | (_, None) => saved,
            (Some(Self::Snoozed { until: at } | Self::Kept { at }), Some(finished_at))
                if *at >= finished_at =>
            {
                saved
            }
            (_, Some(finished_at)) => Some(Self::Done {
                at: finished_at.max(active_at),
            }),
        }
    }

    /// Whether it keeps a session last active at `active_at` out of the
    /// person's way at `now`: snoozed until later, or done with nothing
    /// since.
    pub(super) fn puts_away(&self, active_at: u64, now: u64) -> bool {
        match self {
            Self::Snoozed { until } => *until > now,
            Self::Done { at } => active_at <= *at,
            Self::Pinned { .. } | Self::Kept { .. } => false,
        }
    }
}

/// A mark a person asks for, before the store stamps the time it is set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NewMark {
    Done,
    Snoozed { until: u64 },
    Pinned { place: Option<Place> },
    Kept,
}

impl NewMark {
    /// The mark as saved at `now` in place of `before`: only a snooze's end
    /// and a place are the person's own. Moving a pinned session leaves when
    /// it was pinned.
    pub(crate) fn at(self, before: Option<&SessionMark>, now: u64) -> SessionMark {
        match (self, before) {
            (Self::Pinned { place: Some(place) }, Some(SessionMark::Pinned { at, .. })) => {
                SessionMark::Pinned {
                    at: *at,
                    place: Some(place),
                }
            }
            (Self::Done, _) => SessionMark::Done { at: now },
            (Self::Snoozed { until }, _) => SessionMark::Snoozed { until },
            (Self::Pinned { place }, _) => SessionMark::Pinned { at: now, place },
            (Self::Kept, _) => SessionMark::Kept { at: now },
        }
    }
}

/// A session's mark before and after a change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MarkChange {
    pub(crate) before: Option<SessionMark>,
    pub(crate) after: Option<SessionMark>,
}

impl Session {
    /// Whether the session `rho_home` keeps under exactly `id`, whose last
    /// turn moved at `moved_at` and whose work was over at `finished_at` if
    /// it is, is out of the person's way ([`SessionMark::puts_away`]).
    /// `false` when nothing is saved under it.
    pub(crate) fn is_put_away(
        rho_home: &Path,
        id: &str,
        moved_at: u64,
        finished_at: Option<u64>,
    ) -> anyhow::Result<bool> {
        let now = unix_timestamp_secs();
        Ok(saved(rho_home, id)?.is_some_and(|(mark, updated_at)| {
            let active_at = updated_at.max(moved_at);
            SessionMark::shown(mark, finished_at, active_at)
                .is_some_and(|mark| mark.puts_away(active_at, now))
        }))
    }

    /// The mark the session `rho_home` keeps under exactly `id` shows
    /// ([`SessionMark::shown`]); `None` too when nothing is saved under it.
    pub(crate) fn shown_mark(
        rho_home: &Path,
        id: &str,
        finished_at: Option<u64>,
    ) -> anyhow::Result<Option<SessionMark>> {
        Ok(saved(rho_home, id)?
            .and_then(|(mark, updated_at)| SessionMark::shown(mark, finished_at, updated_at)))
    }

    /// Whether a person marked the session `rho_home` keeps under exactly
    /// `id`, whose last turn moved at `moved_at`, done with nothing since. `false`
    /// when nothing is saved under it.
    pub(crate) fn is_done(rho_home: &Path, id: &str, moved_at: u64) -> anyhow::Result<bool> {
        let saved = saved(rho_home, id)?;
        Ok(saved.is_some_and(|(mark, updated_at)| {
            matches!(mark, Some(SessionMark::Done { at }) if updated_at.max(moved_at) <= at)
        }))
    }

    /// Replaces the mark of the session saved under exactly `id`, in
    /// whichever workspace, among the sessions `rho_home` keeps, open or not,
    /// with what `change` makes of the one it has and of the time now, on the
    /// clock that stamps its saves. The session's `updated_at` stays as it
    /// was. `None` when nothing is saved under it.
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
/// `id`; `None` with nothing saved under it.
fn saved(rho_home: &Path, id: &str) -> anyhow::Result<Option<(Option<SessionMark>, u64)>> {
    let root = session_root_in(rho_home);
    let Some(cwd) = SessionStore::workspace_of(&root, id)? else {
        return Ok(None);
    };
    listed(&root, &workspace_key(&cwd), id)
}

/// The mark and `updated_at` of the row `workspace_key` and `id` name;
/// `None` while the session is not indexed. Never waits for a save, as this
/// is asked each time a session's work may be over.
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
    let after = change(before.clone(), unix_timestamp_secs());
    let saved = after.as_ref().map(serde_json::to_string).transpose()?;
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
