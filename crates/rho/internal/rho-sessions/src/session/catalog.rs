//! The catalog of saved sessions a person can resume, paged newest first:
//! the one query behind ACP's `session/list` and the daemon's
//! `rho/session/list` (#1670, #1667). Callers list a page with [`list`] and
//! map its summaries to their own wire. [`owned`] pages the sessions one
//! session owns, which those lists leave out, the same way.

use std::{
    borrow::Cow,
    cmp::Ordering,
    collections::{HashMap, HashSet},
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::{
        atomic::{self, AtomicBool},
        Mutex,
    },
    time::{Duration, Instant},
};

use super::{
    folder_check::{self, Presence},
    index::{self, SessionPlace},
    layout::session_dir_in_root,
    person_facing, session_root, Session, SessionSummary, SessionTarget,
};

/// Sessions per page unless a caller asks for another size. Zed's thread
/// import walks every page, and each page reads the whole session index
/// again. Listing 445 saved sessions across all workspaces took about 0.1 s
/// and 80 KB of ACP `SessionInfo` JSON on a dev machine, so a page is about
/// 18 KB and a large store still lists in a handful of requests. The
/// daemon's `rho/session/list_detailed` rows are larger, 489 B at most each
/// on a dev machine's store, so its default page is about 49 KB.
pub const DEFAULT_PAGE_SIZE: NonZeroUsize = NonZeroUsize::new(100).unwrap();

/// One page of the catalog, and the cursor of the next, if there is one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogPage {
    pub sessions: Vec<SessionSummary>,
    pub next_cursor: Option<String>,
}

/// Why a listing failed: the first two are the caller's request, the last
/// the store's.
#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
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
/// none are, as it may be a symlink to a workspace that has some.
/// `pruned` gives, by session id, the workspaces whose worktree the daemon
/// removed and adds back on attach: without `cwd`, their sessions are listed
/// too. Reads the index only: what no save wrote there is listed once
/// [`reconcile_behind`] ended. Blocking.
pub fn list(
    cwd: Option<&Path>,
    cursor: Option<&str>,
    limit: NonZeroUsize,
    pruned: &HashMap<String, PathBuf>,
) -> Result<CatalogPage, CatalogError> {
    let root = session_root().map_err(CatalogError::Store)?;
    list_in_root(&root, cwd, cursor, limit, pruned)
}

/// The least rest between two looks of [`reconcile_behind`].
const REST: Duration = Duration::from_secs(60);

/// Brings the index in line with the files on disk, for what no save wrote, on
/// a thread of its own: it looks at every session. One at a time, and then not
/// for ten times as long as that took, or [`REST`], so that a slow disk is not
/// read all day; but at once after a save here could not write its row.
pub fn reconcile_behind() {
    static DUE: Mutex<Option<Instant>> = Mutex::new(None);
    let reconcile = || {
        let root = session_root();
        let done = root
            .and_then(|root| reconcile_when_due(&root, &DUE, &index::ROW_MISSED, Instant::now()));
        if let Err(error) = done {
            tracing::warn!(target: "rho_coding_agent::session::catalog", "could not bring the session index in line: {error:#}");
        }
    };
    let thread = std::thread::Builder::new().name("session-index".into());
    if let Err(error) = thread.spawn(reconcile) {
        tracing::warn!(target: "rho_coding_agent::session::catalog", "could not start to bring the session index in line: {error}");
    }
}

fn reconcile_when_due(
    root: &Path,
    due: &Mutex<Option<Instant>>,
    row_missed: &AtomicBool,
    now: Instant,
) -> anyhow::Result<()> {
    // Opened, the index would be made, also under `--no-save`; a list fills it.
    if !index::database_path(root).exists() {
        return Ok(());
    }
    let Ok(mut due) = due.try_lock() else {
        return Ok(());
    };
    if !row_missed.swap(false, atomic::Ordering::Relaxed) && due.is_some_and(|due| now < due) {
        return Ok(());
    }
    // Also when it fails.
    *due = Some(now + REST);
    let began = Instant::now();
    if !index::fill(root)? {
        index::reconcile_all_workspaces(root)?;
    }
    let took = began.elapsed();
    *due = Some(now + took + REST.max(took * 10));
    Ok(())
}

/// The session [`list`] lists first of those saved under exactly `id`, by its
/// row; without one, once the index is in line with the files on disk.
/// Blocking.
pub fn find(id: &str) -> Result<Option<SessionSummary>, CatalogError> {
    let root = session_root().map_err(CatalogError::Store)?;
    find_in_root(&root, id).map_err(CatalogError::Store)
}

/// The title in the row of session `id`, saved in `cwd`. Blocking.
pub fn title(cwd: &Path, id: &str) -> anyhow::Result<Option<String>> {
    index::title(&session_root()?, cwd, id)
}

fn find_in_root(root: &Path, id: &str) -> anyhow::Result<Option<SessionSummary>> {
    let rows = || -> anyhow::Result<Vec<_>> {
        let mut rows = index::summaries_matching_id_prefix(root, id)?;
        // One without messages may lack a save whose row was lost.
        rows.retain(|row| row.id == id && row.has_messages());
        Ok(rows)
    };
    let mut saved = rows()?;
    if saved.is_empty() {
        index::reconcile_all_workspaces(root)?;
        saved = rows()?;
    }
    person_facing::keep(root, &mut saved);
    retain_listable(&mut saved, /*pruned*/ &HashMap::new());
    let first = page(saved, /*after*/ None, NonZeroUsize::MIN);
    Ok(first.sessions.into_iter().next())
}

/// The id of the newest session [`list`] lists for workspace `cwd`. It
/// creates neither the session index nor the workspace's directory when
/// nothing was ever saved there, so it can run before the first prompt and
/// under `--no-save`. Blocking, as [`list`] is.
pub fn newest(cwd: &Path) -> Result<Option<String>, CatalogError> {
    let page = list(
        Some(cwd),
        None,
        NonZeroUsize::MIN,
        /*pruned*/ &HashMap::new(),
    )?;
    Ok(page.sessions.into_iter().next().map(|newest| newest.id))
}

/// The page of at most `limit` of the sessions session `owner` owns after
/// `cursor`, newest first: its subagents' and its forks', whose files
/// deleting it deletes, but not theirs; `None` when nothing is saved as
/// `owner`. Unlike [`list`], it keeps those whose workspace is gone and
/// those with no message yet, which a delete of the owner still deletes.
/// Blocking, as [`list`] is.
pub fn owned(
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
    Ok(Some(page(children, after.as_ref(), limit)))
}

/// The place `cursor`, a page's `next_cursor`, names.
fn parse_cursor(cursor: Option<&str>) -> Result<Option<Cursor<'static>>, CatalogError> {
    cursor
        .map(|cursor| {
            Cursor::parse(cursor).ok_or_else(|| CatalogError::UnknownCursor(cursor.into()))
        })
        .transpose()
}

pub(super) fn list_in_root(
    root: &Path,
    cwd: Option<&Path>,
    cursor: Option<&str>,
    limit: NonZeroUsize,
    pruned: &HashMap<String, PathBuf>,
) -> Result<CatalogPage, CatalogError> {
    if cwd.is_some_and(|cwd| !cwd.is_absolute()) {
        return Err(CatalogError::RelativeCwd);
    }
    let after = parse_cursor(cursor)?;
    // Without an index, a workspace's transcripts are still listed.
    let summaries = first_listable(root, cwd, after.as_ref(), limit, pruned).or_else(|error| {
        tracing::warn!(target: "rho_coding_agent::session::catalog", %error, "could not list sessions by their rows");
        listable_in_root(root, cwd, pruned)
    })?;
    Ok(page(summaries, after.as_ref(), limit))
}

/// Of the sessions on the pages after `first`, [`list`]'s first, those a client
/// that puts each under the one that started it needs to show what a person sees
/// at once: the main rows not put away, which are leads and those no listed
/// session started, and the starters, at any depth, of the sessions of
/// `first` and of those `at_work`. None when they are more than `limit`: a part
/// of them would not be enough; nor when they can't be read, as [`list`] still
/// lists without an index. Blocking.
pub fn top_after(
    first: &CatalogPage,
    at_work: &HashSet<rho_sdk::SessionId>,
    cwd: Option<&Path>,
    limit: NonZeroUsize,
    pruned: &HashMap<String, PathBuf>,
) -> Vec<SessionSummary> {
    session_root()
        .map_err(CatalogError::Store)
        .and_then(|root| top_after_in_root(&root, first, at_work, cwd, limit, pruned))
        .unwrap_or_else(|error| {
            tracing::warn!(target: "rho_coding_agent::session::catalog", %error, "could not read the top sessions of later pages");
            Vec::new()
        })
}

fn top_after_in_root(
    root: &Path,
    first: &CatalogPage,
    at_work: &HashSet<rho_sdk::SessionId>,
    cwd: Option<&Path>,
    limit: NonZeroUsize,
    pruned: &HashMap<String, PathBuf>,
) -> Result<Vec<SessionSummary>, CatalogError> {
    let Some(next) = parse_cursor(first.next_cursor.as_deref())? else {
        return Ok(Vec::new());
    };
    let cwd = cwd.map(|cwd| saved_as(root, cwd)).transpose()?.flatten();
    let listed_of = |ids: HashSet<&str>| {
        let mut rows = index::rows_of(root, ids).map_err(CatalogError::Store)?;
        rows.retain(|row| cwd.as_ref().is_none_or(|cwd| row.cwd == *cwd));
        keep_listed(root, &mut rows, pruned);
        Ok::<_, CatalogError>(rows)
    };
    let here: HashSet<&str> = first.sessions.iter().map(|row| row.id.as_str()).collect();
    let places = index::places(root, cwd.as_deref()).map_err(CatalogError::Store)?;
    let later = || {
        places
            .iter()
            .filter(|place| !here.contains(place.id.as_str()))
    };
    // Where nothing starts sessions, all are such.
    let is_main =
        |place: &&SessionPlace| !place.is_away && (place.is_lead || place.started_by.is_none());
    if later().filter(is_main).count() > limit.get() {
        return Ok(Vec::new());
    }
    let started_by = places
        .iter()
        .filter_map(|place| place.started_by.as_deref());
    let starters = listed_of(started_by.collect())?;
    let starters: HashSet<&str> = starters.iter().map(|row| row.id.as_str()).collect();
    let starter_of = |place: &SessionPlace| starters.get(place.started_by.as_deref()?).copied();
    let is_main =
        |place: &&SessionPlace| !place.is_away && (place.is_lead || starter_of(place).is_none());
    let mut top: HashSet<&str> = later()
        .filter(is_main)
        .map(|place| place.id.as_str())
        .collect();
    let by_id: HashMap<&str, &SessionPlace> = places
        .iter()
        .map(|place| (place.id.as_str(), place))
        .collect();
    let at_work = at_work.iter().map(rho_sdk::SessionId::as_str);
    let mut under: Vec<&str> = here.iter().copied().chain(at_work).collect();
    while let Some(id) = under.pop() {
        let starter = by_id.get(id).and_then(|place| starter_of(place));
        if let Some(starter) = starter.filter(|id| !here.contains(id) && top.insert(id)) {
            under.push(starter);
        }
    }
    if top.len() > limit.get() {
        return Ok(Vec::new());
    }
    Ok(page(listed_of(top)?, Some(&next), limit).sessions)
}

/// The sessions the catalog lists after `after`, newest first, by their rows:
/// more than `limit` where there are, for [`page`] to tell that a page follows.
fn first_listable(
    root: &Path,
    cwd: Option<&Path>,
    after: Option<&Cursor<'_>>,
    limit: NonZeroUsize,
    pruned: &HashMap<String, PathBuf>,
) -> Result<Vec<SessionSummary>, CatalogError> {
    let cwd = match cwd.map(|cwd| saved_as(root, cwd)).transpose()? {
        Some(None) => return Ok(Vec::new()),
        Some(cwd) => cwd,
        None => None,
    };
    let wanted = limit.get().saturating_add(1);
    let mut after = after.map(|at| (at.updated_at, at.id.to_string(), at.cwd.to_string()));
    let mut listed = Vec::new();
    loop {
        let mut rows = index::newest_rows(root, cwd.as_deref(), after.as_ref(), wanted)
            .map_err(CatalogError::Store)?;
        let is_last = rows.len() < wanted;
        after = rows.last().map(|row| {
            let cwd = row.cwd.to_string_lossy().into_owned();
            (row.updated_at, row.id.clone(), cwd)
        });
        keep_listed(root, &mut rows, pruned);
        listed.extend(rows.into_iter().take(wanted - listed.len()));
        if is_last || listed.len() >= wanted {
            return Ok(listed);
        }
    }
}

/// Keeps the `rows` the catalog lists.
fn keep_listed(root: &Path, rows: &mut Vec<SessionSummary>, pruned: &HashMap<String, PathBuf>) {
    person_facing::keep(root, rows);
    retain_listable(rows, pruned);
    rows.retain(|row| row.path.exists());
}

/// Every session the catalog lists, in no order: [`list`]'s sessions,
/// unpaged. Blocking, as [`list`] is.
fn listable_in_root(
    root: &Path,
    cwd: Option<&Path>,
    pruned: &HashMap<String, PathBuf>,
) -> Result<Vec<SessionSummary>, CatalogError> {
    if cwd.is_some_and(|cwd| !cwd.is_absolute()) {
        return Err(CatalogError::RelativeCwd);
    }
    let mut summaries = saved_in_root(root, cwd)?;
    retain_listable(&mut summaries, pruned);
    Ok(summaries)
}

/// The person-facing sessions saved in workspace `cwd`, or in every
/// workspace without one, listable or not.
fn saved_in_root(root: &Path, cwd: Option<&Path>) -> Result<Vec<SessionSummary>, CatalogError> {
    let Some(cwd) = cwd else {
        return Session::list_all_in_root(root).map_err(CatalogError::Store);
    };
    match saved_as(root, cwd)? {
        Some(cwd) => Session::list_in_root(root, &cwd).map_err(CatalogError::Store),
        None => Ok(Vec::new()),
    }
}

/// Workspace `cwd` in the form its sessions are saved under; `None` when none
/// can be.
fn saved_as(root: &Path, cwd: &Path) -> Result<Option<PathBuf>, CatalogError> {
    let presence = folder_check::look_at(cwd);
    let saved_as = match presence {
        Presence::Here => rho_other_agents::paths::canonicalize(cwd).ok(),
        Presence::Unknown => Some(cwd.to_path_buf()),
        Presence::Gone => None,
    };
    match saved_as {
        // Listing would create the directory.
        Some(cwd) if session_dir_in_root(root, &cwd).is_dir() => Ok(Some(cwd)),
        Some(_) if presence == Presence::Unknown => Err(CatalogError::Store(anyhow::anyhow!(
            "could not look at {}, so the sessions saved in it are not known",
            cwd.display()
        ))),
        Some(_) | None => Ok(None),
    }
}

/// Keeps the `summaries` the catalog lists: sessions `/resume` hides, those
/// with nothing saved yet, are left out, as are sessions whose workspace
/// directory is gone, which cannot be reopened, unless `pruned` says the
/// daemon removed that session's worktree there: attach adds it back. One
/// whose disk doesn't answer is not known to be gone, so its sessions stay.
/// Added directories are held to the same, but nothing adds those back.
fn retain_listable(summaries: &mut Vec<SessionSummary>, pruned: &HashMap<String, PathBuf>) {
    summaries.retain(SessionSummary::has_messages);
    let folders = folder_check::look(summaries.iter().flat_map(|summary| {
        std::iter::once(&summary.cwd)
            .chain(&summary.added_dirs)
            .map(PathBuf::as_path)
    }));
    summaries.retain(|summary| {
        folders.presence(&summary.cwd) != Presence::Gone
            || pruned.get(&summary.id) == Some(&summary.cwd)
    });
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

/// The page of at most `limit` of the `summaries` after `after`, newest
/// first.
fn page(
    mut summaries: Vec<SessionSummary>,
    after: Option<&Cursor<'_>>,
    limit: NonZeroUsize,
) -> CatalogPage {
    let limit = limit.get();
    summaries.retain(|summary| after.is_none_or(|after| after.precedes(summary)));
    summaries.sort_by(|left, right| Cursor::at(left).cmp_list_order(&Cursor::at(right)));
    let next_cursor = summaries
        .get(limit)
        .map(|_| Cursor::at(&summaries[limit - 1]).encode());
    summaries.truncate(limit);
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
