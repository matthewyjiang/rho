//! The catalog of saved sessions a person can resume, paged newest first:
//! the one query behind ACP's `session/list` and the daemon's
//! `rho/session/list` (#1670, #1667). Callers list a page with [`list`] and
//! map its summaries to their own wire. [`owned`] pages the sessions one
//! session owns, which those lists leave out, the same way.

use std::{borrow::Cow, cmp::Ordering, num::NonZeroUsize, path::Path};

use super::{
    index, layout::session_dir_in_root, session_root, Session, SessionSummary, SessionTarget,
};

/// Sessions per page unless a caller asks for another size. Zed's thread
/// import walks every page, and each page reads the whole session index
/// again. Listing 445 saved sessions across all workspaces took about 0.1 s
/// and 80 KB of ACP `SessionInfo` JSON on a dev machine, so a page is about
/// 18 KB and a large store still lists in a handful of requests. The
/// daemon's `rho/session/list_detailed` rows are larger, 489 B at most each
/// on a dev machine's store, so its default page is about 49 KB.
pub(crate) const DEFAULT_PAGE_SIZE: NonZeroUsize = NonZeroUsize::new(100).unwrap();

/// One page of the catalog, and the cursor of the next, if there is one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CatalogPage {
    pub(crate) sessions: Vec<SessionSummary>,
    pub(crate) next_cursor: Option<String>,
}

/// Why a listing failed: the first two are the caller's request, the last
/// the store's.
#[derive(Debug, thiserror::Error)]
pub(crate) enum CatalogError {
    #[error("cwd must be an absolute path")]
    RelativeCwd,
    /// A cursor no listing issued.
    #[error("unknown session list cursor '{0}'")]
    UnknownCursor(String),
    #[error(transparent)]
    Store(anyhow::Error),
}

/// The page of at most `limit` person-facing sessions after `cursor`, a
/// page's `next_cursor`, newest first: those saved in workspace `cwd`, an
/// absolute path, or in every workspace without one. `cwd` is canonicalized
/// as a new session's workspace is, so a symlink to a workspace lists its
/// sessions; one that does not resolve to a directory lists none. Blocking:
/// reads SQLite and walks session directories, but waits for no save: see
/// [`index::list_indexed`] for what may be a moment old.
pub(crate) fn list(
    cwd: Option<&Path>,
    cursor: Option<&str>,
    limit: NonZeroUsize,
) -> Result<CatalogPage, CatalogError> {
    let root = session_root().map_err(CatalogError::Store)?;
    list_in_root(&root, cwd, cursor, limit)
}

/// The id of the newest session [`list`] lists for workspace `cwd`. Unlike
/// a listing, it creates neither the session index nor the workspace's
/// directory when nothing was ever saved there, so it can run before the
/// first prompt and under `--no-save`. Blocking, as [`list`] is.
pub(crate) fn newest(cwd: &Path) -> Result<Option<String>, CatalogError> {
    let root = session_root().map_err(CatalogError::Store)?;
    let Ok(cwd) = crate::paths::canonicalize(cwd) else {
        return Ok(None);
    };
    if !session_dir_in_root(&root, &cwd).is_dir() {
        return Ok(None);
    }
    // A row behind its transcript could name the wrong session, for good.
    let saved = saved_in_root(&root, Some(&cwd), Reading::Reconciled)?;
    let page = page(saved, listable, None, NonZeroUsize::MIN);
    Ok(page.sessions.into_iter().next().map(|newest| newest.id))
}

/// The page of at most `limit` of the sessions session `owner` owns after
/// `cursor`, newest first: its subagents' and its forks', whose files
/// deleting it deletes, but not theirs; `None` when nothing is saved as
/// `owner`. Unlike [`list`], it keeps those whose workspace is gone and
/// those with no message yet, which a delete of the owner still deletes.
/// Blocking, as [`list`] is.
pub(crate) fn owned(
    owner: &str,
    cursor: Option<&str>,
    limit: NonZeroUsize,
) -> Result<Option<CatalogPage>, CatalogError> {
    let root = session_root().map_err(CatalogError::Store)?;
    owned_in_root(&root, owner, cursor, limit)
}

fn owned_in_root(
    root: &Path,
    owner: &str,
    cursor: Option<&str>,
    limit: NonZeroUsize,
) -> Result<Option<CatalogPage>, CatalogError> {
    let after = parse_cursor(cursor)?;
    let Some(cwd) =
        super::persistence::SessionStore::workspace_of(root, owner).map_err(CatalogError::Store)?
    else {
        return Ok(None);
    };
    index::sync_workspace(root, &cwd).map_err(CatalogError::Store)?;
    let children = index::child_summaries(root, &SessionTarget::new(owner, cwd))
        .map_err(CatalogError::Store)?;
    // Every child, an empty one too: deleting the owner deletes them all.
    Ok(Some(page(children, |_| true, after.as_ref(), limit)))
}

/// The place `cursor`, a page's `next_cursor`, names.
fn parse_cursor(cursor: Option<&str>) -> Result<Option<Cursor<'static>>, CatalogError> {
    cursor
        .map(|cursor| {
            Cursor::parse(cursor).ok_or_else(|| CatalogError::UnknownCursor(cursor.into()))
        })
        .transpose()
}

fn list_in_root(
    root: &Path,
    cwd: Option<&Path>,
    cursor: Option<&str>,
    limit: NonZeroUsize,
) -> Result<CatalogPage, CatalogError> {
    if cwd.is_some_and(|cwd| !cwd.is_absolute()) {
        return Err(CatalogError::RelativeCwd);
    }
    let after = parse_cursor(cursor)?;
    Ok(page(
        saved_in_root(root, cwd, Reading::Indexed)?,
        listable,
        after.as_ref(),
        limit,
    ))
}

/// Every session the catalog lists, in no order: [`list`]'s sessions,
/// unpaged, with the index reconciled first, as a search of it needs.
/// Blocking.
pub(crate) fn listable_in_root(
    root: &Path,
    cwd: Option<&Path>,
) -> Result<Vec<SessionSummary>, CatalogError> {
    if cwd.is_some_and(|cwd| !cwd.is_absolute()) {
        return Err(CatalogError::RelativeCwd);
    }
    let mut summaries = saved_in_root(root, cwd, Reading::Reconciled)?;
    summaries.retain(listable);
    Ok(summaries)
}

#[derive(Clone, Copy, Debug)]
enum Reading {
    /// As the index has them, for a daemon, which reconciles it afterwards.
    Indexed,
    /// After reconciling the index with the disk.
    Reconciled,
}

/// The person-facing sessions saved in workspace `cwd`, or in every
/// workspace without one, listable or not.
fn saved_in_root(
    root: &Path,
    cwd: Option<&Path>,
    reading: Reading,
) -> Result<Vec<SessionSummary>, CatalogError> {
    let list = |cwd: Option<&Path>| match (reading, cwd) {
        (Reading::Indexed, _) => list_indexed(root, cwd),
        (Reading::Reconciled, Some(cwd)) => Session::list_in_root(root, cwd),
        (Reading::Reconciled, None) => Session::list_all_in_root(root),
    };
    match cwd {
        // In the form a session's workspace is saved under.
        Some(cwd) => match crate::paths::canonicalize(cwd) {
            // Checked before listing, which creates the workspace's session
            // directory; a session in a missing workspace cannot load anyway.
            Ok(cwd) if cwd.is_dir() => list(Some(&cwd)),
            Ok(_) | Err(_) => Ok(Vec::new()),
        },
        None => list(None),
    }
    .map_err(CatalogError::Store)
}

fn list_indexed(root: &Path, cwd: Option<&Path>) -> anyhow::Result<Vec<SessionSummary>> {
    let mut sessions = match (index::list_indexed(root, cwd), cwd) {
        (Ok(sessions), _) => sessions,
        // Which reads the workspace's transcripts when the index fails.
        (Err(_), Some(cwd)) => return Session::list_in_root(root, cwd),
        (Err(error), None) => return Err(error),
    };
    sessions.retain(SessionSummary::is_person_facing);
    Ok(sessions)
}

/// Whether the catalog lists `summary`: sessions `/resume` hides, those with
/// nothing saved yet, are left out, as are sessions whose workspace
/// directory is gone, which neither ACP's `session/load` nor the daemon's
/// attach reopens.
fn listable(summary: &SessionSummary) -> bool {
    summary.has_messages() && summary.cwd.is_dir()
}

/// The page of at most `limit` of the `summaries` it should `keep`, after
/// `after`, newest first.
fn page(
    mut summaries: Vec<SessionSummary>,
    keep: fn(&SessionSummary) -> bool,
    after: Option<&Cursor<'_>>,
    limit: NonZeroUsize,
) -> CatalogPage {
    let limit = limit.get();
    summaries.retain(|summary| keep(summary) && after.is_none_or(|after| after.precedes(summary)));
    summaries.sort_by(|left, right| Cursor::at(left).cmp_list_order(&Cursor::at(right)));
    let next_cursor = summaries
        .get(limit)
        .map(|_| Cursor::at(&summaries[limit - 1]).encode());
    summaries.truncate(limit);
    for summary in &mut summaries {
        // Like the workspace, only the added directories still there: an
        // attach restores them, and ACP's `session/load` refuses one that is
        // gone.
        summary.added_dirs.retain(|dir| dir.is_dir());
    }
    CatalogPage {
        sessions: summaries,
        next_cursor,
    }
}

/// A session's place in list order: newest `updated_at` first, then id, then
/// workspace, which also orders one id saved in two workspaces. A cursor is
/// the place of the last session a page returned, and the next page starts
/// right after it. Keying on a session rather than an offset keeps a walk
/// from repeating entries, or skipping one deleted between pages; a session
/// saved during the walk moves ahead of the cursor and is missed.
#[derive(Debug, PartialEq, Eq)]
struct Cursor<'a> {
    updated_at: u64,
    id: Cow<'a, str>,
    cwd: Cow<'a, str>,
}

impl<'a> Cursor<'a> {
    fn at(summary: &'a SessionSummary) -> Self {
        Self {
            updated_at: summary.updated_at,
            id: Cow::Borrowed(&summary.id),
            cwd: summary.cwd.to_string_lossy(),
        }
    }

    fn encode(&self) -> String {
        serde_json::json!([self.updated_at, self.id, self.cwd]).to_string()
    }

    /// The cursor a page's `next_cursor` encoded, or `None` for a string no
    /// listing issued.
    fn parse(cursor: &str) -> Option<Cursor<'static>> {
        serde_json::from_str::<(u64, String, String)>(cursor)
            .ok()
            .map(|(updated_at, id, cwd)| Cursor {
                updated_at,
                id: Cow::Owned(id),
                cwd: Cow::Owned(cwd),
            })
    }

    fn cmp_list_order(&self, other: &Cursor<'_>) -> Ordering {
        other
            .updated_at
            .cmp(&self.updated_at)
            .then_with(|| self.id.cmp(&other.id))
            .then_with(|| self.cwd.cmp(&other.cwd))
    }

    fn precedes(&self, summary: &SessionSummary) -> bool {
        self.cmp_list_order(&Cursor::at(summary)) == Ordering::Less
    }
}

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;
