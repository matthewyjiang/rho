//! The machine's triggers as its sessions see them: the clock that runs
//! them, and the session each run goes to (see `crate::app::triggers`).
//!
//! A loaded session's idle watcher hears a run arrive, as it does pull
//! request news (see `idle_wake`), and a turn under way takes it at its next
//! step. Here only what no session can do for itself happens: a session that
//! is not loaded is opened for its run, once a run, and one whose every run
//! gets a new session gets that.

use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Weak},
    time::Duration,
};

use rho_protocol::{
    self as wire, ClientEnvironment, ErrorCode, IdleWake, RpcError, SessionGrant, SessionNewParams,
    SessionNewQuery, SessionRenameParams, SessionSetup,
};
use rho_sdk::{ProcessEnvironment, SessionId};
use tokio::{task::JoinSet, time::Instant};

use super::{
    super::jobs::{JobRegistry, SessionJob},
    errors::stopping,
    grant::carrying,
    new::Opener,
    open::session_environment,
    reopen::parse_session,
    unattended::{cannot_open, NotUnattended, OpenedFor, SavedOpening},
    ConfigStore, Sessions,
};
use crate::{
    agent::AgentCatalog,
    app::triggers::{
        Destination, HeldTrigger, NewSession, Opened, Opening, Refused, Rights, TriggerHost,
        Triggers, Undelivered, CLOCK_LOOK, START_GAP,
    },
    caller_context::{CallerContext, ModeCap, Scope},
    daemon::user_login::UserLogin,
    hooks::run_for_held_trigger,
    session_environment::{Ambient, SessionEnvironment},
};

/// How long a run waits before its session, which another process has open,
/// is tried again.
const BUSY_RETRY: Duration = Duration::from_secs(30);

/// The triggers of the daemon at `rho_home`, whose sessions `sessions` will
/// hold.
pub(super) fn open(
    rho_home: &Path,
    sessions: &Weak<Sessions>,
    jobs: &Arc<JobRegistry>,
    settings: &Arc<ConfigStore>,
    login: &Arc<UserLogin>,
) -> Triggers {
    let host = Host {
        rho_home: rho_home.to_path_buf(),
        sessions: Weak::clone(sessions),
        jobs: Arc::clone(jobs),
        settings: Arc::clone(settings),
        login: Arc::clone(login),
    };
    Triggers::open(&rho_home.join("daemon"), Arc::new(host))
}

/// What the triggers ask of the daemon.
struct Host {
    rho_home: PathBuf,
    sessions: Weak<Sessions>,
    jobs: Arc<JobRegistry>,
    settings: Arc<ConfigStore>,
    login: Arc<UserLogin>,
}

impl TriggerHost for Host {
    fn recover(&self, triggers: &Triggers, since: std::time::SystemTime) {
        use crate::{
            app::{session_events::persons_blocks, triggers::Activity},
            session::Session,
        };
        use rho_sdk::model::Message;

        let mut activity = Activity::default();
        let mut receipts = Vec::new();
        let boundary = since
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        for job in self.jobs.list() {
            let Some(session) = job.subject.session() else {
                continue;
            };
            let id = wire::SessionId::new(session.to_string());
            let claimed = triggers.has_claim(&id);
            let ran =
                job.updated_at >= boundary && job.turn.as_ref().is_some_and(|turn| turn.began);
            if !claimed && !ran {
                continue;
            }
            let rows = match Session::display_by_id(
                &job.workspace,
                id.as_str(),
                (!claimed).then_some(since),
            ) {
                Ok(Some(rows)) => rows,
                Ok(None) => continue,
                Err(_) => {
                    if ran {
                        activity.active.insert(id.clone());
                        activity.uncertain.insert(id);
                    }
                    continue;
                }
            };
            for row in rows {
                if claimed && matches!(row.message, Message::System(_)) {
                    receipts.push((id.clone(), row.message));
                    continue;
                }
                let Some(at) = row.saved_at.filter(|at| ran && *at / 1000 >= boundary) else {
                    continue;
                };
                activity.active.insert(id.clone());
                let from = match &row.message_origin {
                    Some(wire::MessageOrigin::Session {
                        id,
                        machine: None,
                        address: None,
                        ..
                    }) => Some(id.clone()),
                    // A row from the checkpoint second can predate the
                    // restriction. Only a strictly later person can clear it.
                    None if at / 1000 > boundary && persons_blocks(&row).is_some() => None,
                    _ => continue,
                };
                activity.messages.push((at, id.clone(), from));
            }
        }
        triggers.recover_messages(activity);
        for (session, receipt) in receipts {
            triggers.inbox(session).saved([&receipt]);
        }
    }

    fn state(&self, session: &wire::SessionId) -> Option<wire::JobState> {
        let id = parse_session(session).ok()?;
        let job = match self.jobs.session_job(&id) {
            SessionJob::Last(job) => job,
            SessionJob::Busy(job) => Box::new(self.jobs.get(&job)?),
            SessionJob::New => return None,
        };
        Some((&job.state).into())
    }

    fn cut_off_turn(&self, session: &wire::SessionId) -> Option<wire::TurnId> {
        match self.jobs.session_job(&parse_session(session).ok()?) {
            SessionJob::Last(job) => self.jobs.interrupted_turn(&job.id),
            SessionJob::Busy(_) | SessionJob::New => None,
        }
    }

    fn is_loaded(&self, session: &wire::SessionId) -> bool {
        let Some(sessions) = self.sessions.upgrade() else {
            return false;
        };
        parse_session(session).is_ok_and(|id| sessions.loaded().contains_key(&id))
    }

    fn folder(&self, session: &wire::SessionId) -> Result<PathBuf, String> {
        let id = parse_session(session).map_err(|error| error.message)?;
        let loaded = self
            .sessions
            .upgrade()
            .and_then(|sessions| sessions.loaded().get(&id).cloned());
        if let Some(session) = loaded {
            return match session.idle_wake {
                Some(_) => Ok(session.workspace.clone()),
                None => Err(NotUnattended::TakesNoTurns.to_string()),
            };
        }
        match self.jobs.session_job(&id) {
            SessionJob::Last(job) if job.presence.is_there() => {
                match SavedOpening::of_job(&job, OpenedFor::DaemonTurn) {
                    Ok(_) => Ok(job.workspace.clone()),
                    Err(why) => Err(why.to_string()),
                }
            }
            SessionJob::Busy(_) => Err("another program has this session open".to_owned()),
            SessionJob::Last(_) | SessionJob::New => {
                Err(format!("Rho has run no session {}", session.as_str()))
            }
        }
    }

    fn asks_in(&self, session: &wire::SessionId) -> Option<ModeCap> {
        let id = parse_session(session).ok()?;
        let loaded = self.sessions.upgrade()?.loaded().get(&id).cloned()?;
        let mode = self.rights(session)?.mode;
        loaded.waits_for_approval().then_some(mode)
    }

    fn max_output_bytes(&self) -> usize {
        self.settings.max_output_bytes()
    }

    fn rights(&self, session: &wire::SessionId) -> Option<Rights> {
        let id = parse_session(session).ok()?;
        let (grant, opening) = match self.jobs.session_job(&id) {
            SessionJob::Last(job) => (job.grant, job.opening),
            SessionJob::Busy(job) => (
                self.jobs.runs_under(&job)?.grant,
                self.jobs.get(&job)?.opening,
            ),
            SessionJob::New => return None,
        };
        Some(Rights {
            session: session.clone(),
            grant,
            max_depth: self.settings.max_session_depth(),
            mode: opening.map_or(ModeCap::STRICTEST, |opening| opening.mode()),
        })
    }

    fn find_agent<'a>(
        &'a self,
        folder: &'a Path,
        agent: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            let unreadable =
                |why: String| format!("could not read the agents in {}: {why}", folder.display());
            let login = untrusting(self.login.environment().await);
            let ambient = session_environment(&login).map_err(|error| error.message)?;
            let (cwd, trust) = (folder.to_path_buf(), ambient.project_trusts());
            let catalog =
                tokio::task::spawn_blocking(move || AgentCatalog::discover(&cwd, trust)).await;
            let catalog = catalog
                .map_err(|error| unreadable(error.to_string()))?
                .map_err(|error| unreadable(error.to_string()))?;
            match catalog.find(agent) {
                Ok(_) => Ok(()),
                // Its file is there, but does not read.
                Err(error) if error.path.is_file() => Err(error.to_string()),
                Err(error) => Err(format!("{} in {}", error.message, folder.display())),
            }
        })
    }

    fn check_environment<'a>(
        &'a self,
        adder: Option<&'a Rights>,
    ) -> Pin<Box<dyn Future<Output = ProcessEnvironment> + Send + 'a>> {
        Box::pin(async move {
            let ambient = login_ambient(&self.login).await;
            let ambient = match adder {
                Some(adder) => carrying(&adder.grant, &ambient),
                None => ambient,
            };
            let environment = SessionEnvironment::new(ambient);
            if let Some(adder) = adder {
                environment.name_session(adder.session.as_str());
            }
            if let Err(error) = environment.use_daemon_dirs(&self.rho_home, /*temp_dir*/ None) {
                tracing::warn!(%error, "a check runs without this Rho's folders");
            }
            environment.process().current()
        })
    }
}

/// What runs for no session, with no one there, runs in: the environment of
/// the user's login shell, trusting no project.
async fn login_ambient(login: &UserLogin) -> Ambient {
    let login = untrusting(login.environment().await);
    session_environment(&login).unwrap_or_else(|error| {
        // Only a variable no command can be given, which no shell prints.
        tracing::warn!(%error, "could not read the login environment");
        Ambient::Client(Arc::default())
    })
}

/// `login` without the project trust it grants: what runs with no one there
/// trusts no project by a variable.
pub(super) fn untrusting(login: ClientEnvironment) -> ClientEnvironment {
    login
        .into_iter()
        .filter(|(name, _)| !name.starts_with("RHO_TRUST_PROJECT_"))
        .collect()
}

/// The grant that holds a session, and those it starts, to `max_mode`.
fn held_to(max_mode: ModeCap) -> SessionGrant {
    let context = CallerContext {
        scope: Scope {
            max_mode: Some(max_mode),
            ..Scope::FULL
        },
        ..CallerContext::ROOT
    };
    context.into()
}

/// A new session, to be named after its trigger.
type Unnamed = (wire::SessionId, String);

impl Sessions {
    /// The machine's triggers.
    pub(in crate::app::daemon_host) fn triggers(&self) -> &Triggers {
        &self.triggers
    }

    /// What `work` on a trigger answers a request, unless the daemon stops
    /// meanwhile.
    pub(in crate::app::daemon_host) async fn answer_on_trigger<T>(
        &self,
        work: impl Future<Output = Result<T, Refused>>,
    ) -> Result<T, RpcError> {
        let done = self.unless_stopping(work).await;
        Ok(done.ok_or_else(stopping)??)
    }

    /// The sessions triggers name, for the check that they are still there.
    pub(super) fn sessions_of_triggers(&self) -> Vec<SessionId> {
        let named = self.triggers.sessions();
        named
            .iter()
            .filter_map(|session| parse_session(session).ok())
            .collect()
    }

    /// Runs the triggers as they come due, hands their runs to sessions, and
    /// tells the clients that follow them how they stand, until the daemon
    /// starts stopping. Checks and the user's hooks for held triggers run
    /// beside each other and beside the opening of sessions, so one that is
    /// slow holds up no other. For the first `reconnect` a run opens no
    /// closed session, as pull request news ([`Self::poll_pull_requests`]).
    pub(in crate::app::daemon_host) async fn run_triggers(self: &Arc<Self>, reconnect: Duration) {
        let clients_are_back = Instant::now() + reconnect;
        let mut tasks: JoinSet<Option<Unnamed>> = JoinSet::new();
        // Runs that waited while Rho was off open their sessions one by one
        // too.
        let mut last_opened: Option<Instant> = None;
        let mut unnamed: Vec<Unnamed> = Vec::new();
        loop {
            // Both subscribed before the look, so no change after it is
            // missed.
            let changed = self.triggers.changed();
            let moved = self.jobs.changed();
            tokio::pin!(moved);
            moved.as_mut().enable();

            let (check, mut wait) = self.triggers.look();
            if let Some(check) = check {
                let triggers = self.triggers.clone();
                tasks.spawn(async move {
                    // What came of it is with the trigger.
                    let _ = triggers.check(check).await;
                    None
                });
            }
            for held in self.triggers.take_held() {
                let (login, rho_home) = (Arc::clone(&self.login), self.rho_home.clone());
                tasks.spawn(async move {
                    let environment = SessionEnvironment::new(login_ambient(&login).await);
                    // Its `rho` is to find this daemon.
                    if let Err(error) =
                        environment.use_daemon_dirs(&rho_home, /*temp_dir*/ None)
                    {
                        tracing::warn!(%error, "a hook runs without this Rho's folders");
                    }
                    let HeldTrigger { name, target, held } = held;
                    run_for_held_trigger(&rho_home, environment, &name, &target, &held).await;
                    None
                });
            }
            let mut sooner = |at: Duration| wait = Some(wait.map_or(at, |wait| wait.min(at)));
            let undelivered = self.triggers.undelivered();
            let waits = !undelivered.is_empty();
            if waits {
                // A session that unloads tells nobody.
                sooner(CLOCK_LOOK);
            }
            for run in undelivered {
                if !self.session_can_take(&run) {
                    continue;
                }
                let left = clients_are_back.saturating_duration_since(Instant::now());
                if matches!(run.to, Destination::Session(_)) && !left.is_zero() {
                    sooner(left);
                    continue;
                }
                let gap = Duration::from_secs(START_GAP);
                let left =
                    last_opened.map_or(Duration::ZERO, |at| gap.saturating_sub(at.elapsed()));
                if !left.is_zero() {
                    sooner(left);
                    break;
                }
                // Its trigger may have changed since the look.
                let Some(opening) = self.triggers.opening(&run) else {
                    continue;
                };
                last_opened = Some(Instant::now());
                tasks.spawn(Arc::clone(self).open_for_run(run, opening));
            }
            self.name_sessions(&mut unnamed).await;
            self.drop_unneeded_openings();
            let followed = self.triggers.followed();
            if followed {
                self.triggers.publish();
            }
            tokio::select! {
                () = self.stopping.cancelled() => {
                    self.triggers.save_clocks();
                    return;
                }
                () = changed => {}
                () = moved, if waits || followed || !unnamed.is_empty() => {}
                () = tokio::time::sleep(wait.unwrap_or_default()), if wait.is_some() => {}
                Some(done) = tasks.join_next() => match done {
                    Ok(new) => unnamed.extend(new),
                    // Its run is not tried again before Rho restarts.
                    Err(error) => tracing::error!(%error, "a trigger's task panicked"),
                },
            }
        }
    }

    /// Whether a session is to be opened for `run` now. A loaded one hears
    /// of the run itself, and a trigger whose every run gets a new session
    /// waits for the one before to end its turn.
    fn session_can_take(&self, run: &Undelivered) -> bool {
        match &run.to {
            Destination::Session(session) => {
                parse_session(session).is_ok_and(|id| match self.loaded().get(&id) {
                    // Nothing hears it there.
                    Some(loaded) => loaded.idle_wake.is_none(),
                    None => true,
                })
            }
            Destination::New { last, .. } => {
                let last = last.as_ref().and_then(|last| parse_session(last).ok());
                !last.is_some_and(|last| self.in_a_turn(&last))
            }
        }
    }

    fn in_a_turn(&self, session: &SessionId) -> bool {
        match self.jobs.session_job(session) {
            SessionJob::Last(job) => job.state.in_progress(),
            SessionJob::Busy(_) => true,
            SessionJob::New => false,
        }
    }

    /// Opens the session `run` goes to, whose idle watcher then starts the
    /// turn that takes it. Returns a new one, to be named.
    async fn open_for_run(self: Arc<Self>, run: Undelivered, opening: Opening) -> Option<Unnamed> {
        let Undelivered { name, to } = run;
        let (opened, is_new) = match to {
            Destination::Session(session) => (self.wake_for_run(session).await, false),
            Destination::New { session, last: _ } => (self.new_for_run(&name, session).await, true),
        };
        match opened {
            Ok(session) => {
                let new = is_new.then(|| (session.clone(), name.clone()));
                self.triggers
                    .opened(&name, opening, Opened::Session(session));
                new
            }
            Err(error) if cannot_open(&error) => {
                tracing::warn!(trigger = name, %error, "could not open a session for a trigger");
                self.triggers
                    .opened(&name, opening, Opened::Failed(error.message));
                None
            }
            // A deleted session takes its triggers with it.
            Err(error) => {
                tracing::debug!(trigger = name, %error, "a trigger's session is busy");
                self.triggers.opened(&name, opening, Opened::Busy);
                tokio::time::sleep(BUSY_RETRY).await;
                self.triggers.retry(&name, opening);
                None
            }
        }
    }

    async fn wake_for_run(&self, session: wire::SessionId) -> Result<wire::SessionId, RpcError> {
        let id = parse_session(&session)?;
        let loaded = self.session_unattended(&id, OpenedFor::DaemonTurn).await?;
        match loaded.idle_wake {
            Some(_) => Ok(session),
            None => Err(NotUnattended::TakesNoTurns.into()),
        }
    }

    /// The session `new`, named after the trigger `name`. One an agent's
    /// trigger starts is its session's child, so the agent gives it no right
    /// its own `sessions new` could not, and opens in no mode more permissive
    /// than `max_mode`, the one its session was in then, nor in a named one
    /// more permissive than a person chose for the sessions that one starts.
    async fn new_for_run(&self, name: &str, new: NewSession) -> Result<wire::SessionId, RpcError> {
        let NewSession {
            folder,
            agent,
            permission_mode,
            parent,
            max_mode,
        } = new;
        // Here for its words, which the list shows: the opening refuses it too.
        if let Some(agent) = &agent {
            self.triggers.find_agent(&folder, agent).await?;
        }
        let limit = self.triggers.mode_limit(parent.as_ref(), max_mode);
        let mode = match (permission_mode, &parent) {
            (None, _) => None,
            (Some(mode), None) => Some(ModeCap::from_wire(mode)),
            (Some(mode), Some(parent)) => {
                // Naming a mode takes the place of the one a person chose for
                // the sessions this one starts, so that limits it here.
                let chosen = self.linked_child_mode(parent).await?.map(ModeCap);
                // Nor does its own grant let it start a session above its cap,
                // which it may be above since a person raised its mode.
                let starter = parse_session(parent)
                    .ok()
                    .and_then(|parent| self.job_writing(&parent))
                    .and_then(|job| self.jobs.runs_under(&job));
                let granted = starter.and_then(|starter| starter.grant.scope.max_mode);
                let limits = [limit, chosen, granted].into_iter().flatten();
                Some(limits.fold(ModeCap::from_wire(mode), ModeCap::lower))
            }
        };
        let mut query = SessionNewQuery::from(SessionNewParams {
            cwd: folder,
            // Hooks follow the setting, for an agent's trigger as far as its
            // session trusts them.
            environment: untrusting(self.login.environment().await).knowing_hooks_setting(),
            agent,
            setup: SessionSetup {
                idle_wake: IdleWake::Turn,
                ..SessionSetup::default()
            },
            parent,
            grant: limit.map(held_to),
            worktree: false,
        });
        query.permission_mode = mode.map(|mode| mode.0.into());
        // Boxed, as `open_new` is: opening keeps much on the stack.
        let session = Box::pin(self.open_new_for(query, Opener::Trigger))
            .await?
            .session;
        let loaded = parse_session(&session)
            .ok()
            .and_then(|id| self.loaded().get(&id).cloned());
        if let Some(loaded) = loaded {
            loaded.retitle(name.to_owned());
        }
        Ok(session)
    }

    /// Saves the names of the `unnamed` sessions, each as soon as it saved
    /// something to name. A run is no person's message, so nothing else
    /// names them.
    async fn name_sessions(&self, unnamed: &mut Vec<Unnamed>) {
        for (session, title) in std::mem::take(unnamed) {
            let named = self
                .rename(SessionRenameParams {
                    session: session.clone(),
                    title: title.clone(),
                })
                .await;
            match named {
                Ok(_) => {}
                Err(error) if error.error_code() == Some(ErrorCode::SessionNotFound) => {
                    // Gone unsaved, it is loaded no more.
                    let loaded =
                        parse_session(&session).is_ok_and(|id| self.loaded().contains_key(&id));
                    if loaded {
                        unnamed.push((session, title));
                    }
                }
                Err(error) => {
                    tracing::warn!(session = session.as_str(), %error, "could not name a trigger's session");
                }
            }
        }
    }
}

impl From<Refused> for RpcError {
    fn from(refused: Refused) -> Self {
        let code = match refused {
            Refused::NotSaved(_) | Refused::Unreadable(_) => ErrorCode::InternalError,
            _ => ErrorCode::InvalidParams,
        };
        Self::new(code, refused.to_string())
    }
}

#[cfg(test)]
#[path = "triggers_tests.rs"]
mod tests;
