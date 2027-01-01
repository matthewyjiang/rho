//! The session catalog over the socket (#1670, #1667): `rho/session/list`
//! and `rho/session/list_detailed`, `rho/session/owned`,
//! `rho/session/rename`, `rho/session/seen`, and `rho/session/delete`, over
//! the session store's catalog, titles, and delete, which ACP's
//! `session/list` and `session/delete` and `rho sessions` use too, and the
//! seen state the job of a session's turns keeps (`jobs/registry_seen.rs`).
//!
//! A rename tells a loaded session's attached clients the new title. A
//! delete must unload a loaded session first, since its runtime holds the
//! file's lease: it refuses one with a turn or background work under way,
//! unless the client asks it to stop that work, which it then does once
//! nothing else refuses, or one with a settings change queued or applying,
//! or whose delete the store would refuse, holds it from prompts and
//! changes while it tears it down, and then detaches its clients as
//! `deleted`. The loaded sessions it owns, at any depth, its forks and the
//! subagents' sessions a person reopened, whose files the store deletes
//! with it, are checked and unloaded with it: one that refuses refuses the
//! delete, and leaves them all loaded.

use std::{num::NonZeroU32, num::NonZeroUsize, sync::Arc};

use rho_protocol::{
    self as wire, DetachReason, ErrorCode, RpcError, SessionDeleteParams, SessionDeleteResponse,
    SessionListDetailedResponse, SessionListParams, SessionListResponse, SessionOwnedParams,
    SessionOwnedResponse, SessionRenameParams, SessionRenameResponse, SessionSeen,
    SessionSeenParams, SessionSeenResponse,
};
use rho_sdk::SessionId;
use tokio::sync::OwnedMutexGuard;

use super::{
    being_deleted,
    engine::Engine,
    marks::{self, Listing},
    reopen::{not_found, parse_session},
    stopping,
    store::{store_blocking, store_failed},
    writing, Held, Hold, LoadedSession, Owner, Sessions,
};
use crate::app::{daemon_host::jobs::SessionJob, mesh::children::RemoteChildren};
use rho_sessions::{
    agent::{session_agent_runtime, DEFAULT_AGENT_ID},
    app::{background_delivery::CountedWork, session_runtime::CancelCause},
    session::{
        catalog::{self, CatalogError},
        DeleteOptions, ExactDelete, NoSessionFound, Session as StoredSession, SessionMark,
        SessionOrigin, SessionSummary,
    },
    sqlite_support::extended_code,
};

/// The most sessions one `rho/session/list` or `rho/session/list_detailed`
/// page holds.
//
// Measured on a copy of a dev machine's store: its 505 listable sessions
// encode to `rho/session/list_detailed` rows of 489 B at most each (418 B as
// `rho/session/list` rows), counting a 36-character `parent` on every one,
// so a full page is about 490 KB, far under the 16 MiB line limit
// (`rho_protocol::MAX_LINE_BYTES`), and twice that whole store still lists
// in one page. A client that wants more follows `next_cursor`.
const MAX_PAGE_SIZE: usize = 1000;

impl Sessions {
    /// One page of the saved sessions a person can resume, newest first:
    /// [`Self::list_detailed`]'s, without the details.
    pub(in crate::app::daemon_host) async fn list(
        &self,
        params: SessionListParams,
    ) -> Result<SessionListResponse, RpcError> {
        let page = self.list_detailed(params).await?;
        Ok(SessionListResponse {
            sessions: page.sessions.into_iter().map(|row| row.summary).collect(),
            next_cursor: page.next_cursor,
        })
    }

    /// One page of the saved sessions a person can resume, newest first,
    /// each with the agent it runs as, the session that started it, and its
    /// mark.
    pub(in crate::app::daemon_host) async fn list_detailed(
        &self,
        params: SessionListParams,
    ) -> Result<SessionListDetailedResponse, RpcError> {
        let SessionListParams { cwd, cursor, limit } = params;
        let limit = page_size(limit)?;
        // The first page carries the remote children, which never page.
        let (remote, remote_by_holder) = match (&cursor, self.remote_children.get()) {
            (None, Some(children)) => children.listed(cwd.as_deref()),
            _ => (Vec::new(), Vec::new()),
        };
        let jobs = self.jobs.clone();
        let (page, top) = store_blocking("list the sessions", move || {
            let (cwd, pruned) = (cwd.as_deref(), jobs.pruned_worktrees());
            let page = catalog::list(cwd, cursor.as_deref(), limit, &pruned);
            Ok(page.map(|page| {
                let top = match cursor {
                    None => catalog::top_after(&page, &jobs.busy_sessions(), cwd, limit, &pruned),
                    Some(_) => Vec::new(),
                };
                (page, top)
            }))
        })
        .await?
        .map_err(catalog_failed("list the sessions"))?;
        catalog::reconcile_behind();
        let listed = page.sessions.len();
        let rows: Vec<_> = page.sessions.into_iter().chain(top).collect();
        let seen = self.listing_of(rows.iter().map(|summary| summary.id.as_str()));
        let mut rows = rows
            .into_iter()
            .zip(seen)
            .map(|(summary, seen)| summary_to_wire(summary, seen));
        let sessions = rows.by_ref().take(listed).collect();
        Ok(SessionListDetailedResponse::new(sessions, page.next_cursor)
            .with_top(rows.collect())
            .with_remote(remote)
            .with_remote_by_holder(remote_by_holder))
    }

    /// Lists `children`, the sessions this daemon's sessions started on
    /// linked machines, with [`Self::list_detailed`]'s first page. The
    /// daemon's mesh hands them over once, as it starts.
    pub(in crate::app::daemon_host) fn list_remote_children(&self, children: RemoteChildren) {
        let _ = self.remote_children.set(children);
    }

    /// One page of the saved sessions session `params.session` owns, newest
    /// first: its subagents' and forks', which [`Self::list`] leaves out.
    pub(in crate::app::daemon_host) async fn list_owned(
        &self,
        params: SessionOwnedParams,
    ) -> Result<SessionOwnedResponse, RpcError> {
        let owner = parse_session(&params.session)?;
        let limit = page_size(params.limit)?;
        let cursor = params.cursor;
        let listed = {
            let owner = owner.clone();
            store_blocking("list the sessions a session owns", move || {
                Ok(catalog::owned(owner.as_str(), cursor.as_deref(), limit))
            })
            .await?
        };
        let page = listed
            .map_err(catalog_failed("list the sessions a session owns"))?
            .ok_or_else(|| not_found(&owner))?;
        let seen = self.listing_of(page.sessions.iter().map(|summary| summary.id.as_str()));
        let sessions = page
            .sessions
            .into_iter()
            .zip(seen)
            .map(|(summary, seen)| {
                let owned_as = owned_as(summary.origin);
                wire::OwnedSession::new(summary_to_wire(summary, seen), owned_as)
            })
            .collect();
        Ok(SessionOwnedResponse::new(sessions, page.next_cursor))
    }

    /// Records that a person saw a session, on the job of its turns, whose
    /// change the clients following the jobs receive. A session no job ran
    /// a turn of is never Done, so seeing it records nothing.
    pub(in crate::app::daemon_host) async fn see(
        &self,
        params: SessionSeenParams,
    ) -> Result<SessionSeenResponse, RpcError> {
        let id = parse_session(&params.session)?;
        if let Some(seen) = self.jobs.see(&id) {
            return Ok(SessionSeenResponse::new(seen));
        }
        let saved = {
            let id = id.clone();
            store_blocking("look the session up", move || {
                StoredSession::workspace_of(id.as_str())
            })
            .await?
        };
        match saved {
            Some(_) => Ok(SessionSeenResponse::new(SessionSeen::default())),
            None => Err(not_found(&id)),
        }
    }

    /// Saves a session's title, then tells the clients attached to it, if
    /// the daemon has it loaded.
    pub(in crate::app::daemon_host) async fn rename(
        &self,
        params: SessionRenameParams,
    ) -> Result<SessionRenameResponse, RpcError> {
        let id = parse_session(&params.session)?;
        let renamed = {
            let id = id.clone();
            store_blocking("rename the session", move || {
                let Some(cwd) = StoredSession::workspace_of(id.as_str())? else {
                    return Ok(None);
                };
                match StoredSession::set_title(&cwd, id.as_str(), &params.title) {
                    Ok(update) => Ok(Some(update.title)),
                    // Deleted since the lookup.
                    Err(error) if error.is::<NoSessionFound>() => Ok(None),
                    Err(error) => Err(error),
                }
            })
            .await?
        };
        let title = renamed.ok_or_else(|| not_found(&id))?;
        let loaded = self.loaded().get(&id).cloned();
        match loaded {
            Some(session) => session.retitle(title),
            // Its job's record names it as the rename did, though nothing
            // has it loaded to tell.
            None => {
                if let SessionJob::Last(job) = self.jobs.session_job(&id) {
                    self.jobs.set_title(&job.id, &title);
                }
                super::marks::lists_changed();
            }
        }
        Ok(SessionRenameResponse {})
    }

    /// Deletes a saved session and the sessions it owns, its subagents' and
    /// forks', unloading it and those of them loaded first.
    /// The sessions it started through session control stay.
    pub(in crate::app::daemon_host) async fn delete(
        &self,
        params: SessionDeleteParams,
    ) -> Result<SessionDeleteResponse, RpcError> {
        self.refuse_when_stopping()?;
        let id = parse_session(&params.session)?;
        // Both held until the files are gone: the stop waits for the first,
        // and a request that would reopen the session, or link or unlink a
        // pull request for it, waits for the second, then finds nothing
        // saved. A new fork holds the session's reopen lock until it is
        // loaded, so it is found here; an owned session reopened meanwhile
        // is not, and the store refuses the delete while it holds its file.
        let _unloading = self.unloading.read().await;
        let _reopening = self.reopening.lock(&id).await;
        let owned = self.owned_by(&id);
        let mut _reopening_owned = Vec::with_capacity(owned.len());
        for (child, _) in &owned {
            _reopening_owned.push(self.reopening.lock(child).await);
        }
        let loaded = self.loaded().get(&id).cloned();
        if loaded.is_none() {
            if let SessionJob::Busy(job) = self.jobs.session_job(&id) {
                return Err(writing(&job, &id));
            }
        }
        let reached: Vec<_> = {
            let loaded = self.loaded();
            let ids = owned.iter().map(|(child, _)| child).chain([&id]);
            ids.filter_map(|id| loaded.get(id).cloned()).collect()
        };
        // Refused below, so it stops nothing.
        let refused = reached.iter().any(|session| {
            let busy = || matches!(self.jobs.session_job(&session.id), SessionJob::Busy(_));
            (params.unless_attached && session.feed.followed())
                || (params.work == wire::DeleteWork::Refuse && busy())
        });
        for session in reached.iter().filter(|_| !refused) {
            session.stop_quiet_compaction(params.work).await;
        }
        // Each loaded session the delete reaches, those it owns first, is
        // held and checked before any is let go or has its turn cancelled,
        // so a refused delete leaves them all loaded and their turns running.
        let mut holds = Vec::with_capacity(owned.len() + 1);
        for (child, owner) in &owned {
            // Unloaded meanwhile, as by its idle unload.
            let Some(session) = self.loaded().get(child).cloned() else {
                continue;
            };
            let held = self.hold_to_delete(child.clone(), session, &params);
            holds.push((
                held.map_err(|error| delete_error(error, Some(owner)))?,
                Some(owner),
            ));
        }
        if let Some(session) = &loaded {
            holds.push((
                self.hold_to_delete(id.clone(), Arc::clone(session), &params)?,
                None,
            ));
        }
        // Stopping its work ends the runs too, as its runtime is torn down. One
        // still marked as running then, or that no loaded session has, was left
        // by a crash: whoever runs one holds the session that started it.
        let options = DeleteOptions {
            force: params.work == wire::DeleteWork::Stop,
        };
        // The store's refusals, checked while the sessions are still loaded,
        // whose leases on their files it skips: only those, since another
        // process may hold the session's file while the daemon has it
        // unloaded.
        {
            let (id, options) = (id.clone(), options.clone());
            let open: Vec<String> = holds.iter().map(|(hold, _)| hold.id.to_string()).collect();
            store_blocking("check the session's delete", move || {
                StoredSession::check_delete_exact(id.as_str(), &options, &open)
            })
            .await?;
        }
        // Complete every fallible preflight before Stop cancels the first
        // turn. A queued prompt may still make its first save meanwhile.
        let retried = self.retire_discarded(&id).await?;
        let mut checked = Vec::with_capacity(holds.len());
        for (hold, owner) in holds {
            // A saved transcript's own deletion supersedes an interrupted
            // delete intent. Don't stage a discard over that evidence.
            let saved = hold
                .session
                .engine
                .try_lock()
                .is_ok_and(|slot| slot.as_ref().is_some_and(Engine::is_saved));
            let staged = if saved {
                None
            } else {
                self.stage_discard(&hold.session)
                    .await
                    .map_err(|error| delete_error(error, owner))?
            };
            checked.push((hold, owner, staged));
        }
        let mut taken = Vec::with_capacity(checked.len());
        let mut discards = Vec::new();
        for (hold, owner, staged) in checked {
            let held = self.take_to_delete(hold, &params).await;
            let held = held.map_err(|error| delete_error(error, owner))?;
            if held
                .runtime
                .as_ref()
                .is_some_and(|engine| !engine.is_saved())
            {
                discards.extend(staged);
            }
            taken.push(held);
        }
        let _opening = self.choices.opening.write().await;
        let unloaded = self
            .unload_to_delete(&id, taken, discards, params.unless_attached)
            .await?;
        let _choices = self.choices.changes.lock().await;
        let deleted = {
            let id = id.clone();
            store_blocking("delete the session", move || {
                StoredSession::delete_exact(id.as_str(), options)
            })
            .await
        };
        // The store refused after its check passed, as on an I/O error, with
        // the sessions unloaded: their clients attach again to reopen those
        // that saved anything.
        let detached = match deleted {
            Ok(_) => DetachReason::Deleted,
            Err(_) => {
                // Its children go first, so some may be gone.
                self.deleted_elsewhere.notify_one();
                DetachReason::Lagged
            }
        };
        for session in &unloaded {
            session.feed.close(detached);
        }
        let child_sessions = match deleted? {
            ExactDelete::Deleted(outcome) => outcome.deleted_child_sessions,
            // A session loaded before it saved anything has no files: it is
            // gone once unloaded.
            ExactDelete::NothingSaved if loaded.is_some() || retried => Vec::new(),
            ExactDelete::NothingSaved => {
                // Another process may have deleted it, and others with it,
                // as `rho sessions rm` does before it asks for this.
                self.deleted_elsewhere.notify_one();
                return Err(not_found(&id));
            }
        };
        self.republish_choices().await?;
        drop((_choices, _opening));
        let mut gone = self.complete_discards(&id);
        gone.extend(unloaded.iter().map(|session| session.id.clone()));
        gone.extend(
            child_sessions
                .iter()
                .filter_map(|child| SessionId::from_string(child).ok()),
        );
        gone.push(id.clone());
        gone.sort();
        gone.dedup();
        self.forget_sessions(&gone.iter().collect::<Vec<_>>());
        for gone in &gone {
            for bot in self.bots.all() {
                bot.forget_session(gone);
            }
        }
        self.to_clear.notify_one();
        tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::catalog", session = %id, child_sessions = child_sessions.len(), "deleted session");
        Ok(SessionDeleteResponse {})
    }

    /// Holds `session`, loaded as `id`, for its delete, unless a settings
    /// change is queued or applying, its turn is under way and `params`
    /// refuses that, or `params.unless_attached` and a client follows it.
    /// Held from prompts and settings changes until the hold is dropped.
    /// Cancels nothing: [`Self::take_to_delete`] does, once every session
    /// the delete reaches is held and the store's check passed.
    fn hold_to_delete(
        &self,
        id: SessionId,
        session: Arc<LoadedSession>,
        params: &SessionDeleteParams,
    ) -> Result<HoldToDelete, RpcError> {
        // Under the turn lock a prompt starts its turn under, so this sees
        // every turn started before it, and a prompt after it sees the
        // delete.
        let mut turn = session.turn();
        match turn.hold {
            Some(Hold::Configuring { .. }) => return Err(busy(CHANGE_QUEUED)),
            // Deletes of one session wait on its reopen lock, so none finds
            // another under way.
            Some(Hold::Marking) => return Err(super::hold::marking()),
            Some(Hold::Deleting) => return Err(being_deleted()),
            None => {}
        }
        if params.unless_attached && session.feed.followed() {
            return Err(open_in_a_client(&id));
        }
        let busy_turn = match self.jobs.session_job(&id) {
            SessionJob::Busy(job) if job == session.job => match params.work {
                wire::DeleteWork::Refuse => return Err(busy(TURN_UNDER_WAY)),
                wire::DeleteWork::Stop => true,
            },
            SessionJob::Busy(job) => return Err(writing(&job, &id)),
            SessionJob::New | SessionJob::Last(_) => false,
        };
        let held = Held::delete(&session, &mut turn);
        drop(turn);
        Ok(HoldToDelete {
            id,
            session,
            held,
            busy_turn,
        })
    }

    /// Takes the runtime of a session [`Self::hold_to_delete`] held, unless
    /// it has background work and `params` refuses that. Puts the runtime
    /// back when the returned hold is dropped, unless the delete unloaded
    /// the session.
    ///
    /// Under [`wire::DeleteWork::Stop`], a turn under way, whichever client
    /// started it, is cancelled first as `session/cancel` does, with the
    /// session's results held, so its end starts no delivery turn, and this
    /// waits for that end, as an ACP v2 close does.
    async fn take_to_delete(
        &self,
        hold: HoldToDelete,
        params: &SessionDeleteParams,
    ) -> Result<HeldToDelete, RpcError> {
        let HoldToDelete {
            id,
            session,
            held,
            busy_turn,
        } = hold;
        if busy_turn {
            {
                let turn = session.turn();
                session.hold_wake_under(&turn);
                session.cancel_turn_for(&turn, CancelCause::Stopped);
            }
            session.give_up_waking();
            // No timeout, as an ACP v2 close waits for the turn it cancelled:
            // a cancelled turn ends, its tools' processes killed, and the
            // hold keeps any turn from starting after it. The delete's
            // `unloading` and `reopening` locks are held meanwhile.
            self.turn_ended(&session).await;
        }
        // Free once a turn that just recorded its end released it.
        let mut slot = Arc::clone(&session.engine).lock_owned().await;
        // Only the daemon's stop takes the runtime of a session in use.
        let Some(runtime) = slot.take() else {
            return Err(stopping());
        };
        // Unloading tears the runtime down, which ends its work and drops
        // its results with it, for good: a result counts whether or not a
        // wake gave up on it.
        let refused = match params.work {
            wire::DeleteWork::Refuse => runtime.has_background_work(CountedWork::Results),
            wire::DeleteWork::Stop => false,
        };
        if matches!(&runtime, Engine::Acp(turns) if turns.writer().is_some()) {
            *slot = Some(runtime);
            return Err(busy(
                "the agent is still saving its last turn; try again once it finishes",
            ));
        }
        if refused {
            *slot = Some(runtime);
            return Err(busy(BACKGROUND_WORK));
        }
        Ok(HeldToDelete {
            id,
            session,
            slot,
            runtime: Some(runtime),
            held: Some(held),
        })
    }

    /// Waits until `session`'s turn, which the caller cancelled, has ended:
    /// its job no longer runs one.
    pub(super) async fn turn_ended(&self, session: &LoadedSession) {
        loop {
            // Enabled before the look, so an end after it wakes this.
            let changed = self.jobs.changed();
            tokio::pin!(changed);
            changed.as_mut().enable();
            match self.jobs.session_job(&session.id) {
                SessionJob::Busy(job) if job == session.job => changed.await,
                SessionJob::Busy(_) | SessionJob::New | SessionJob::Last(_) => return,
            }
        }
    }

    /// Unloads the sessions in `taken`, held for a delete whose checks
    /// passed, all or none: takes them out of `loaded` and tears their
    /// runtimes, which held their files, down. None when a client attached
    /// to one meanwhile and `unless_attached`, or the daemon began to stop.
    async fn unload_to_delete(
        &self,
        target: &SessionId,
        mut taken: Vec<HeldToDelete>,
        staged: Vec<rho_sessions::session::uploads::Retirement>,
        unless_attached: bool,
    ) -> Result<Vec<Arc<LoadedSession>>, RpcError> {
        {
            // Again, under the locks that evict: a client that attached
            // while the checks waited is not detached by the delete, and one
            // that attaches from here finds the session gone. No other
            // request holds two turn locks, so taking them all cannot
            // deadlock.
            let mut turns: Vec<_> = taken.iter().map(|held| held.session.turn()).collect();
            if unless_attached {
                if let Some(held) = taken.iter().find(|held| held.session.feed.followed()) {
                    return Err(open_in_a_client(&held.id));
                }
            }
            let mut evicting: Vec<_> = taken
                .iter()
                .zip(turns.iter_mut())
                .map(|(held, turn)| (&held.id, &held.session, &mut **turn))
                .collect();
            // Only the stop takes a session out of `loaded` while its
            // reopen lock is held, as each is here.
            if !self.evict(&mut evicting) {
                return Err(stopping());
            }
        }
        self.record_discards(
            target,
            staged,
            taken
                .iter()
                .map(|held| &held.id)
                .filter(|id| *id != target)
                .cloned(),
        );
        let mut sessions = Vec::with_capacity(taken.len());
        for held in &mut taken {
            let (session, runtime, hold) = held.unloaded();
            self.drain_uploads(&session).await;
            runtime.shutdown().await;
            self.jobs.forget_unused(&session.job);
            drop(hold);
            sessions.push(session);
        }
        if let Err(error) = self.retire_discarded(target).await {
            for session in sessions {
                session.feed.close(DetachReason::Lagged);
            }
            return Err(error);
        }
        Ok(sessions)
    }
}

/// A session [`Sessions::hold_to_delete`] held, whose runtime its delete
/// has yet to take.
struct HoldToDelete {
    id: SessionId,
    session: Arc<LoadedSession>,
    held: Held,
    /// Its turn is under way, which the delete cancels.
    busy_turn: bool,
}

/// A loaded session held for its delete, with its runtime taken: put back
/// when dropped, unless the delete unloaded the session.
struct HeldToDelete {
    id: SessionId,
    session: Arc<LoadedSession>,
    slot: OwnedMutexGuard<Option<Engine>>,
    runtime: Option<Engine>,
    held: Option<Held>,
}

impl HeldToDelete {
    /// The session, evicted, with its runtime and its hold, which its
    /// delete drops once the runtime is torn down.
    fn unloaded(&mut self) -> (Arc<LoadedSession>, Engine, Held) {
        let runtime = self.runtime.take().expect("taken until unloaded");
        let held = self.held.take().expect("held until unloaded");
        (Arc::clone(&self.session), runtime, held)
    }
}

impl Drop for HeldToDelete {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            *self.slot = Some(runtime);
        }
    }
}

impl Sessions {
    /// The loaded sessions session `id` owns, at any depth, as the store
    /// deletes them with it, each with its own owner: its forks, the
    /// subagents' sessions a person reopened, and theirs.
    fn owned_by(&self, id: &SessionId) -> Vec<(SessionId, Owner)> {
        let loaded = self.loaded();
        let mut owned: Vec<(SessionId, Owner)> = Vec::new();
        let mut owners = vec![id.clone()];
        // Each pass takes the sessions the last one found own; a session
        // owns no session that owns it, so the passes end.
        while !owners.is_empty() {
            let found: Vec<(SessionId, Owner)> = loaded
                .values()
                .filter_map(|session| {
                    let owner = session.owner.as_ref()?;
                    owners
                        .contains(owner.session())
                        .then(|| (session.id.clone(), owner.clone()))
                })
                .filter(|(child, _)| child != id && owned.iter().all(|(seen, _)| seen != child))
                .collect();
            owners = found.iter().map(|(child, _)| child.clone()).collect();
            owned.extend(found);
        }
        owned
    }
}

/// `error`, which a session the delete reached refused it with, said of
/// that session by what `owner`, its own owner, makes it: neither forks nor
/// subagents' sessions are listed, so the person knows them so.
fn delete_error(error: RpcError, owner: Option<&Owner>) -> RpcError {
    let Some(owner) = owner else {
        return error;
    };
    let message = match owner {
        Owner::Forked(id) => format!("a side chat forked from session {id}: {}", error.message),
        Owner::Delegated(id) => format!("a subagent's session of session {id}: {}", error.message),
    };
    RpcError { message, ..error }
}

const TURN_UNDER_WAY: &str = "the session has a turn in progress; delete it once the turn ends";
const CHANGE_QUEUED: &str =
    "a change to the session's settings is queued or applying; delete it once the change has applied";
const BACKGROUND_WORK: &str =
    "background work the session started, such as a subagent, is still running; delete it once that ends";

/// `limit` as a page size: [`catalog::DEFAULT_PAGE_SIZE`] when absent, and
/// refused over [`MAX_PAGE_SIZE`].
fn page_size(limit: Option<NonZeroU32>) -> Result<NonZeroUsize, RpcError> {
    let Some(limit) = limit else {
        return Ok(catalog::DEFAULT_PAGE_SIZE);
    };
    NonZeroUsize::try_from(limit)
        .ok()
        .filter(|size| size.get() <= MAX_PAGE_SIZE)
        .ok_or_else(|| {
            invalid(format!(
                "limit {limit} is over the session list's page limit (MAX_PAGE_SIZE = {MAX_PAGE_SIZE})"
            ))
        })
}

/// The error a listing that failed to `action` answers.
fn catalog_failed(action: &'static str) -> impl Fn(CatalogError) -> RpcError {
    move |error| match error {
        CatalogError::RelativeCwd | CatalogError::UnknownCursor(_) => invalid(error.to_string()),
        CatalogError::Store(error) => {
            // The client may show the refusal only until its next list
            // succeeds, so the log is where its cause can still be found.
            let sqlite_code = extended_code(&error);
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::catalog",
                operation = action,
                database = sqlite_code.map(|_| "sessions/index.sqlite3"),
                sqlite_code,
                error = %format_args!("{error:#}"),
                "a session list failed"
            );
            store_failed(action, &error)
        }
    }
}

/// What an owned session saved by a host of `origin` is to its owner.
fn owned_as(origin: Option<SessionOrigin>) -> wire::OwnedAs {
    match origin {
        Some(SessionOrigin::Subagent) => wire::OwnedAs::Subagent,
        Some(SessionOrigin::Fork) => wire::OwnedAs::Fork,
        Some(
            SessionOrigin::Interactive
            | SessionOrigin::Acp
            | SessionOrigin::Daemon
            | SessionOrigin::Run
            | SessionOrigin::WorkflowNode
            | SessionOrigin::Unknown,
        )
        | None => wire::OwnedAs::Unknown,
    }
}

/// `summary` as a listed row, with what the daemon says of it beside
/// (`Sessions::listing_of`).
pub(super) fn summary_to_wire(
    summary: SessionSummary,
    listing: Listing,
) -> wire::DetailedSessionSummary {
    let engine = summary.runtime();
    let bot_channel = rho_other_agents::paths::rho_dir()
        .ok()
        .and_then(|rho_home| summary.bot_channel(&rho_home))
        .map(|channel| channel.to_string());
    let SessionSummary {
        id,
        path: _,
        cwd,
        created_at: _,
        updated_at,
        message_count: _,
        title,
        first_user_message,
        last_user_message,
        added_dirs,
        origin: _,
        agent,
        started_by,
        runs_on: _,
        mark,
    } = summary;
    // Its file still names the runtime's own agent it opened as, which gave
    // way to rho's plain one when the session moved to rho's loop.
    let agent = agent.map(|agent| match (engine, session_agent_runtime(&agent)) {
        (wire::AgentRuntime::Rho, Some(_)) => DEFAULT_AGENT_ID.to_owned(),
        _ => agent,
    });
    let Listing { job, finished_at } = listing;
    let mark = SessionMark::shown(mark, finished_at, updated_at);
    let summary = wire::SessionSummary {
        session: wire::SessionId::new(id),
        cwd,
        added_dirs,
        title,
        // As plain text: an untitled session is labelled with its first.
        first_user_message: first_user_message
            .as_deref()
            .and_then(rho_sessions::title::label),
        last_user_message: last_user_message
            .as_deref()
            .and_then(rho_sessions::title::label),
        updated_at,
    };
    // `parent` on the wire, as `rho/session/new` names the session that
    // starts another.
    let parent = started_by.map(wire::SessionId::new);
    let place = match &mark {
        Some(SessionMark::Pinned { place, .. }) => place.clone(),
        _ => None,
    };
    wire::DetailedSessionSummary::new(summary, agent, parent, mark.map(marks::mark_to_wire))
        .with_place(place)
        .on_engine(engine)
        .with_seen(job.seen)
        .with_parent_address(job.parent_address)
        .with_started_by_machine(job.started_by_machine)
        .with_bot_channel(bot_channel)
}

fn invalid(message: impl Into<String>) -> RpcError {
    RpcError::new(ErrorCode::InvalidParams, message)
}

/// The refusal of a delete that spares a session a client follows.
fn open_in_a_client(id: &SessionId) -> RpcError {
    RpcError::new(
        ErrorCode::SessionInUse,
        format!("session {id} is open in a client; close it there first"),
    )
}

fn busy(message: &str) -> RpcError {
    RpcError::new(ErrorCode::SessionBusy, message)
}

impl LoadedSession {
    /// Tells the session's clients it is titled `title` now, and records
    /// the title on its job, where the job list reads it once the session
    /// unloads.
    pub(super) fn retitle(&self, title: String) {
        self.jobs.set_title(&self.job, &title);
        self.feed
            .publish([wire::SessionEvent::TitleChanged { title }]);
        super::marks::lists_changed();
    }

    /// Has the session's job show as `prompt`'s placeholder
    /// ([`rho_sessions::title::placeholder`]) from the moment it queues, when it
    /// is the session's first, until a title replaces it, as a subagent
    /// run's job shows as its task; for good if none ever does. A session
    /// with a title or a message names itself already; one with neither
    /// can show as no more than an earlier prompt that saved no message,
    /// as one cancelled while it queued, which this one replaces. A rename
    /// or a title names the feed as it names the job. A prompt that opens
    /// with a slash command, which the session may run, or rewrite as
    /// `/agent:` does, before it saves a message, shows as none: the
    /// session is named by the message it saves instead.
    pub(super) fn show_until_titled(&self, prompt: &[wire::ContentBlock]) {
        let command = || {
            super::feed::message_text(prompt)
                .trim_start()
                .starts_with('/')
        };
        if self.feed.name().is_some() || command() {
            return;
        }
        // As the feed will name the session once it saves the message.
        if let Some(placeholder) = super::feed::message_name(prompt) {
            self.jobs.set_title(&self.job, &placeholder);
        }
    }
}

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;
