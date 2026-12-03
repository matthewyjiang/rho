//! Observing sessions (`rho/session/observe`): following a session's events
//! as an attach does, for a client that only reads it, such as the `read`
//! and `wait` tools of `rho mcp serve` (#1672). Observing never loads a
//! session. One the daemon has loaded is followed as an attach follows it,
//! keeping the environment it runs with. One a subagent or workflow agent
//! node run is writing is followed through the run's stream, from when the
//! run opens it until the run ends (#1668; see `child_feeds`). A saved one it has not loaded is
//! opened only to be read, starting none of its MCP servers, OpenAPI
//! sources, or hooks, replayed as its file keeps it with how its last turn
//! ended, and shut down again; the client is then detached as
//! [`DetachReason::NotLoaded`]. A reopen would start the session's servers
//! with the reader's environment, at the reader's nesting depth rather
//! than the session's own. A saved session another engine ran, a subagent
//! run on an external agent runtime, replays what the run showed instead
//! (see `engine_replay`).

use rho_protocol::{
    DetachReason, ErrorCode, RpcError, SessionAttachAnswer, SessionObserveQuery, Subscription,
};
use rho_sdk::SessionId;

use super::{
    attach_response,
    engine::Engine,
    engine_replay::{self, saved_engine},
    open::open_to_read,
    opening::opening_feed,
    options::available_auths,
    reopen::{parse_session, saved_to_read, saved_workspace},
    worktree::{Restore, Restored},
    writing, ResumeFrom, Sessions,
};
use crate::app::daemon_host::jobs::{JobId, JobRecord, SessionJob};

impl Sessions {
    /// Subscribes a client to a session's events without loading it: a
    /// loaded session's as [`Self::attach`] does, else a replay of what the
    /// session saved, after which the client is detached.
    pub(in crate::app::daemon_host) async fn observe(
        &self,
        query: SessionObserveQuery,
    ) -> Result<(SessionAttachAnswer, Subscription), RpcError> {
        self.refuse_when_stopping()?;
        let id = parse_session(&query.params.session)?;
        let after = query.params.after.as_ref();
        let from = ResumeFrom {
            after,
            entry: query.after_entry.as_ref(),
        };
        loop {
            let loaded = self.loaded().get(&id).cloned();
            if let Some(session) = loaded {
                // Under the turn lock and marked in use, as an attach, so
                // the idle unload cannot take it meanwhile. Taken already:
                // looked up again, which no longer finds it loaded.
                let Some(_turn) = session.enter() else {
                    continue;
                };
                return Ok(attach_response(
                    &session.workspace,
                    session.feed.attach(from),
                ));
            }
            // A subagent run under way writes it: its stream is the run's.
            if let Some(observed) = self.subagents.feeds().attach(&id, after) {
                return Ok(observed);
            }
            // Held while reading, so no request loads the session meanwhile
            // and the read does not find its file held.
            let _reopening = self.reopening.lock(&id).await;
            // A request that held the lock first may have loaded it.
            if self.loaded().contains_key(&id) {
                continue;
            }
            return self.read_unloaded(&id, from).await;
        }
    }

    /// The replay of saved session `id`, which the daemon has not loaded,
    /// as a client resuming from `after` gets it, then nothing: the
    /// session is read and shut down again (see [`open_to_read`]). Its
    /// reopen lock is held.
    async fn read_unloaded(
        &self,
        id: &SessionId,
        from: ResumeFrom<'_>,
    ) -> Result<(SessionAttachAnswer, Subscription), RpcError> {
        let mut last = match self.jobs.session_job(id) {
            SessionJob::Busy(job) => return Err(writing(&job, id)),
            SessionJob::Last(record) => Some(*record),
            SessionJob::New => None,
        };
        // Read from what its run left, with no worktree to restore.
        let workspace = saved_workspace(id).await?;
        if let Some(engine) = saved_engine(workspace.clone(), id).await? {
            let run = self.jobs.last_writer(id);
            return engine_replay::read(id, &workspace, engine, from.after, run.as_ref()).await;
        }
        let restored = match &mut last {
            Some(record) => self.restore_worktree(record, Restore::Reading).await?,
            None => Restored::Nothing,
        };
        let observed = self.read_saved(id, from, last.clone()).await;
        // Removed again however the read went.
        if let (Restored::ForReading, Some(record)) = (restored, &last) {
            Self::end_read_checkout(record).await;
        }
        observed
    }

    /// The replay of saved session `id` whose last job is `last`, as
    /// [`Self::read_unloaded`] answers it once its worktree is on disk.
    async fn read_saved(
        &self,
        id: &SessionId,
        from: ResumeFrom<'_>,
        last: Option<JobRecord>,
    ) -> Result<(SessionAttachAnswer, Subscription), RpcError> {
        let stored = saved_to_read(id).await?;
        // A session no daemon has run is idle, with no last turn. Its job
        // is not registered: reading it records nothing.
        let job = last.unwrap_or_else(|| {
            JobRecord::new_session(JobId::generate(), stored.cwd().to_path_buf(), id.clone())
        });
        let opened = open_to_read(stored, &self.subagents, &self.settings, &job.id).await?;
        // Read through `engine_replay` before this when an agent ran it.
        let Engine::Rho(runtime) = opened.engine else {
            return Err(RpcError::new(
                ErrorCode::SessionOpenFailed,
                format!("session {id} is run by an agent, whose journal shows it"),
            ));
        };
        let (feed, _, _) = opening_feed(
            &job,
            &runtime,
            &opened.config,
            &available_auths(runtime.credentials()).await,
        );
        // Unloaded, so nothing of it runs or wakes it: it is settled.
        feed.update_activity(|| false);
        feed.close(DetachReason::NotLoaded);
        let observed = attach_response(runtime.workspace_root(), feed.attach(from));
        runtime.shutdown().await;
        Ok(observed)
    }
}
