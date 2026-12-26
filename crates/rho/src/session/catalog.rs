//! The catalog of saved sessions a person can resume, paged newest first:
//! the one query behind ACP's `session/list` and the daemon's
//! `rho/session/list` (#1670, #1667). Callers list a page with [`list`] and
//! map its summaries to their own wire. [`owned`] pages the sessions one
//! session owns, which those lists leave out, the same way.

use std::{
    borrow::Cow,
    cmp::Ordering,
    num::NonZeroUsize,
    path::{Path, PathBuf},
};

use super::{
    folder_check::{self, Presence},
    index,
    layout::session_dir_in_root,
    person_facing, session_root, SessionSummary, SessionTarget,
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
/// sessions; one that is gone or no directory lists none. One whose disk
/// doesn't answer lists those saved in it as spelled, and is an error when
/// none are, as it may be a symlink to a workspace that has some. Blocking:
/// reads SQLite and walks session directories.
pub(crate) fn list(
    cwd: Option<&Path>,
    cursor: Option<&str>,
    limit: NonZeroUsize,
) -> Result<CatalogPage, CatalogError> {
    let root = session_root().map_err(CatalogError::Store)?;
    list_in_root(&root, cwd, cursor, limit)
}

/// The id of the newest session [`list`] lists for workspace `cwd`. It
/// creates neither the session index nor the workspace's directory when
/// nothing was ever saved there, so it can run before the first prompt and
/// under `--no-save`. Blocking, as [`list`] is.
pub(crate) fn newest(cwd: &Path) -> Result<Option<String>, CatalogError> {
    let page = list(Some(cwd), None, NonZeroUsize::MIN)?;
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
    let mut children = index::child_summaries(root, &SessionTarget::new(owner, cwd))
        .map_err(CatalogError::Store)?;
    let added = children.iter().flat_map(|child| &child.added_dirs);
    let folders = folder_check::look(added.map(PathBuf::as_path));
    drop_gone_dirs(&mut children, &folders);
    // Every child, an empty one too: deleting the owner deletes them all.
    Ok(Some(page(children, after.as_ref(), limit, |_| true)))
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
    let summaries = listable(
        root,
        cwd,
        index::WhenBusy::Answer,
        index::FileCheck::LeftToCaller,
    )?;
    // Every session costs a look at the disk, and a page shows a few of them.
    let is_there = |summary: &SessionSummary| cwd.is_some() || summary.path.exists();
    let mut page = page(summaries, after.as_ref(), limit, is_there);
    index::read_messages(root, &mut page.sessions, |summary| summary)
        .map_err(CatalogError::Store)?;
    Ok(page)
}

/// Every session the catalog lists, in no order: [`list`]'s sessions,
/// unpaged, and without the messages, which [`index::read_messages`] reads for
/// those a caller shows. Blocking, as [`list`] is.
pub(super) fn listable_in_root(
    root: &Path,
    cwd: Option<&Path>,
    when_busy: index::WhenBusy,
) -> Result<Vec<SessionSummary>, CatalogError> {
    listable(root, cwd, when_busy, index::FileCheck::Every)
}

fn listable(
    root: &Path,
    cwd: Option<&Path>,
    when_busy: index::WhenBusy,
    check: index::FileCheck,
) -> Result<Vec<SessionSummary>, CatalogError> {
    if cwd.is_some_and(|cwd| !cwd.is_absolute()) {
        return Err(CatalogError::RelativeCwd);
    }
    let mut summaries = saved_in_root(root, cwd, when_busy, check)?;
    retain_listable(&mut summaries);
    Ok(summaries)
}

/// The person-facing sessions saved in workspace `cwd`, or in every
/// workspace without one, listable or not.
fn saved_in_root(
    root: &Path,
    cwd: Option<&Path>,
    when_busy: index::WhenBusy,
    check: index::FileCheck,
) -> Result<Vec<SessionSummary>, CatalogError> {
    let Some(cwd) = cwd else {
        return person_facing::list_all(root, when_busy, index::Messages::LeftOut, check)
            .map_err(CatalogError::Store);
    };
    // In the form a session's workspace is saved under.
    let presence = folder_check::look_at(cwd);
    let saved_as = match presence {
        Presence::Here => crate::paths::canonicalize(cwd).ok(),
        Presence::Unknown => Some(cwd.to_path_buf()),
        Presence::Gone => None,
    };
    match saved_as {
        // Listing would create the directory.
        Some(cwd) if session_dir_in_root(root, &cwd).is_dir() => {
            person_facing::list(root, &cwd, when_busy, index::Messages::LeftOut)
                .map_err(CatalogError::Store)
        }
        Some(_) if presence == Presence::Unknown => Err(CatalogError::Store(anyhow::anyhow!(
            "could not look at {}, so the sessions saved in it are not known",
            cwd.display()
        ))),
        Some(_) | None => Ok(Vec::new()),
    }
}

/// Keeps the `summaries` the catalog lists: sessions `/resume` hides, those
/// with nothing saved yet, are left out, as are sessions whose workspace
/// directory is gone, which neither ACP's `session/load` nor the daemon's
/// attach reopens. One whose disk doesn't answer is not known to be gone,
/// so its sessions stay. Their added directories are held to the same.
fn retain_listable(summaries: &mut Vec<SessionSummary>) {
    summaries.retain(SessionSummary::has_messages);
    let folders = folder_check::look(summaries.iter().flat_map(|summary| {
        std::iter::once(&summary.cwd)
            .chain(&summary.added_dirs)
            .map(PathBuf::as_path)
    }));
    summaries.retain(|summary| folders.presence(&summary.cwd) != Presence::Gone);
    drop_gone_dirs(summaries, &folders);
}

/// Drops the added directories of `summaries` that `folders`, a look at
/// them, found gone: an attach restores the others, and ACP's
/// `session/load` refuses one that is gone.
fn drop_gone_dirs(summaries: &mut [SessionSummary], folders: &folder_check::Looked) {
    for summary in summaries {
        summary
            .added_dirs
            .retain(|dir| folders.presence(dir) != Presence::Gone);
    }
}

/// The page of at most `limit` of the `summaries` after `after` that
/// `is_there` keeps, newest first. Asks it only of those up to the page's end.
fn page(
    mut summaries: Vec<SessionSummary>,
    after: Option<&Cursor<'_>>,
    limit: NonZeroUsize,
    is_there: impl Fn(&SessionSummary) -> bool,
) -> CatalogPage {
    summaries.retain(|summary| after.is_none_or(|after| after.precedes(summary)));
    summaries.sort_by(|left, right| Cursor::at(left).cmp_list_order(&Cursor::at(right)));
    let mut rest = summaries.into_iter().filter(is_there);
    let sessions: Vec<_> = rest.by_ref().take(limit.get()).collect();
    let next_cursor = rest
        .next()
        .and(sessions.last())
        .map(|last| Cursor::at(last).encode());
    CatalogPage {
        sessions,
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
