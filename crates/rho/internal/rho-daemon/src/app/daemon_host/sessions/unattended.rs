//! Opening a session with no client connected, for a turn the daemon
//! starts, as for pull request news (see `pull_request_wake`).
//!
//! [`Sessions::session_unattended`] is the one way. While the daemon still
//! holds what the idle unload kept of the session's last opening, the
//! session reopens with that: its client's environment and MCP servers.
//! Otherwise, as after a daemon restart, it reopens with what its job saved
//! ([`SavedOpening`]) in the environment of the user's login shell, without
//! the MCP servers its client brought: they are back once a client reopens
//! it. A client that attaches meanwhile shares the session as it is, as any
//! client of a loaded one does.
//!
//! A session opened so never has more rights than it had:
//! - It runs in the mode it was last in, or a stricter one if that is what
//!   it opens in now. A configured default never loosens it.
//! - Its project trust is the one it had. The login shell's
//!   `RHO_TRUST_PROJECT_*` neither add to it nor take from it, so a
//!   client that opened the session finds it trusting what it did. Only the
//!   setting that trusts projects' hooks takes from it: turned off since,
//!   or never set, as the app that opened the session may have its own
//!   switch off by now. While never set, a session with hooks trust is not
//!   opened at all if its project defines hooks, or may define a blocking
//!   one in a file that is wrong.
//! - Its grant is its last turn's, held to its job's limit.
//! - It runs on the model its file keeps, or is not opened: the login may
//!   lack that model's key, and nobody is there to see its conversation go
//!   to another provider.
//! - It asks questions and for secrets, and draws surfaces, only if it did.
//!
//! A prompt another session sends an unloaded one through session control has
//! no client there either. It is somebody's request, so it opens the session
//! itself, in its own environment and under its own trust and grant, whether
//! or not the session takes turns the daemon starts. Only what the session
//! can do comes from its last opening ([`Sessions::last_setup`]).
//!
//! What is saved holds no secret: [`SavedOpening`] has no field that could.
//! A session with none saved, or one this daemon cannot read, is not
//! opened, nor is one that takes no turns the daemon starts, but for a
//! message its queue holds ([`OpenedFor`]).
//!
//! A session that cannot be opened shows why as a turn that failed. One
//! with nothing saved does not: nothing went wrong in a session an earlier
//! rho last opened. It waits to be opened once, which its starter hears as
//! it loads (see `restart_notice`).

use std::{path::Path, sync::Arc};

use rho_protocol::{
    ChildThreads, ClientEnvironment, ErrorCode, IdleWake, RpcError, SecretAsks, SessionOptions,
    SessionPart, SessionSetup, Surfaces,
};
use rho_sdk::SessionId;
use serde::{Deserialize, Deserializer, Serialize};

use super::{
    super::jobs::{JobRecord, SessionJob},
    engine::Engine,
    grant::OpenWith,
    mode_cap::{refuse_closed_above, within_cap, Unoffered},
    open::{config_for_saved, OpenedSession},
    open_count::CountedOpen,
    open_failed,
    reopen::FirstTurn,
    writing, LoadedSession, SessionLimit, Sessions,
};
use rho_other_agents::grant_limits::ModeCap;
use rho_other_agents::permission::PermissionMode;
use rho_sessions::{
    app::{session_address::Addressed, session_options, session_runtime::CurrentModel},
    caller_context::CallerContext,
};
use rho_sessions::{
    workspace::{ProjectTrust, ProjectTrusts},
    worktree::Allowed,
};

/// What a session's job keeps of its last opening, to open it again with no
/// client. No field can hold a variable, a server or a credential. A field
/// this daemon does not know makes it unreadable, as it may be a right the
/// session did not have.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::app::daemon_host) struct SavedOpening {
    idle_wake: IdleWake,
    child_threads: ChildThreads,
    questions: bool,
    surfaces: Surfaces,
    session_secret_asks: SecretAsks,
    project_trust: ProjectTrusts,
    /// The mode the session was last in: the most permissive it opens in.
    permission_mode: ModeCap,
}

/// What a session is opened for with no client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) enum OpenedFor {
    /// A turn the daemon starts on its own, as for news or a trigger.
    DaemonTurn,
    /// A message that waits in its queue, which its sender asked it to run,
    /// so it need not take turns of the daemon's own.
    Queue,
}

/// Why a job's session is not opened with no client.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(in crate::app::daemon_host) enum NotUnattended {
    /// Its job saved no opening, or none this daemon can read.
    #[error("Rho can't open this session by itself until you open it once")]
    NothingSaved,
    /// Its client asked for no turns the daemon starts.
    #[error("this session takes no turns that Rho starts")]
    TakesNoTurns,
    /// It trusted its project's hooks, the project defines some, or may, and
    /// nobody chose whether Rho trusts them.
    #[error(
        "Rho can't open this session by itself: \"Trust projects' hooks\" was never set, on or off"
    )]
    HooksUndecided,
}

impl NotUnattended {
    /// Whether the session shows no failed turn for it: nothing went wrong
    /// there, and it opens once a person opens it or sets the setting.
    fn is_quiet(self) -> bool {
        match self {
            Self::NothingSaved | Self::HooksUndecided => true,
            Self::TakesNoTurns => false,
        }
    }
}

impl From<NotUnattended> for RpcError {
    fn from(why: NotUnattended) -> Self {
        Self::new(ErrorCode::SessionOpenFailed, why.to_string())
    }
}

/// Why [`Sessions::open_unattended`] opened no session.
struct NotOpened {
    error: RpcError,
    /// See [`NotUnattended::is_quiet`].
    quiet: bool,
}

impl From<RpcError> for NotOpened {
    fn from(error: RpcError) -> Self {
        Self {
            error,
            quiet: false,
        }
    }
}

impl From<NotUnattended> for NotOpened {
    fn from(why: NotUnattended) -> Self {
        Self {
            error: why.into(),
            quiet: why.is_quiet(),
        }
    }
}

impl SavedOpening {
    /// What `session`, just opened, opened with.
    pub(super) fn of(session: &LoadedSession) -> Self {
        Self::of_setup(
            &session.setup,
            session.environment.project_trust(),
            mode_of(&session.feed.options()),
        )
    }

    pub(super) fn of_setup(
        setup: &SessionSetup,
        project_trust: ProjectTrusts,
        mode: PermissionMode,
    ) -> Self {
        // Destructured so that a new part of a setup is decided here.
        let SessionSetup {
            // The session's file keeps these.
            additional_directories: _,
            system_prompt: _,
            // They may hold secrets.
            mcp_servers: _,
            // Its file keeps the parts left out but questions.
            without,
            child_threads,
            idle_wake,
            // With no client, nobody could sign in.
            sign_in: _,
            surfaces,
            // Retired.
            secret_asks: _,
            session_secret_asks,
            // Only a new session takes one.
            model: _,
        } = setup;
        Self {
            idle_wake: *idle_wake,
            child_threads: *child_threads,
            questions: !without.contains(&SessionPart::Questions),
            surfaces: *surfaces,
            session_secret_asks: *session_secret_asks,
            project_trust,
            permission_mode: ModeCap(mode),
        }
    }

    /// The opening a job record holds, `None` for one this daemon cannot
    /// read, so that never costs the whole record.
    pub(in crate::app::daemon_host) fn if_readable<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Self>, D::Error> {
        let saved = serde_json::Value::deserialize(deserializer)?;
        Ok(serde_json::from_value(saved)
            .inspect_err(|error| {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::unattended", %error, "could not read what a session last opened with; Rho opens it with no client only once a client opened it again");
            })
            .ok())
    }

    /// The opening of `job`'s session, if the daemon may open it with no
    /// client: one that takes the turns the daemon starts, as its client
    /// asked or because it reports to its starter. A host that runs a
    /// session's children wakes it itself. Whether its project's hooks may
    /// run is [`Self::of_job_under`]'s to say.
    pub(in crate::app::daemon_host) fn of_job(
        job: &JobRecord,
        opened_for: OpenedFor,
    ) -> Result<&Self, NotUnattended> {
        let saved = job.opening.as_ref().ok_or(NotUnattended::NothingSaved)?;
        let takes_turns = saved.child_threads == ChildThreads::Daemon
            && match opened_for {
                OpenedFor::DaemonTurn => {
                    saved.idle_wake == IdleWake::Turn || job.reports_to.is_some()
                }
                OpenedFor::Queue => true,
            };
        takes_turns
            .then_some(saved)
            .ok_or(NotUnattended::TakesNoTurns)
    }

    /// [`Self::of_job`] with what `setting`, the one that trusts projects'
    /// hooks, leaves of the session's trust in its project's: what every
    /// opening with no client goes by.
    pub(in crate::app::daemon_host) fn of_job_under(
        job: &JobRecord,
        opened_for: OpenedFor,
        setting: Option<bool>,
    ) -> Result<Self, NotUnattended> {
        Self::of_job(job, opened_for)?.under_hooks_setting(setting, &job.workspace)
    }

    /// This opening, in `workspace`, under `setting`. While nobody chose, a
    /// session that trusted hooks opens only where its project defines none,
    /// not even one that may block tools but is wrong,
    /// and without the trust, so a hooks file that appears later does not
    /// run. A folder that is gone, as a worktree the reopen adds back, may
    /// define some.
    fn under_hooks_setting(
        &self,
        setting: Option<bool>,
        workspace: &Path,
    ) -> Result<Self, NotUnattended> {
        let may_define_hooks =
            || !workspace.is_dir() || rho_sessions::hooks::project_may_have_hooks(workspace);
        let mut opening = self.clone();
        match setting {
            Some(true) => {}
            None if self.trusts_hooks() && may_define_hooks() => {
                return Err(NotUnattended::HooksUndecided)
            }
            Some(false) | None => opening.project_trust.hooks = ProjectTrust::Untrusted,
        }
        Ok(opening)
    }

    /// Whether the session trusted its project's hooks.
    pub(super) fn trusts_hooks(&self) -> bool {
        self.project_trust.hooks.is_trusted()
    }

    /// Who lets git start what its repository names, for a worktree of the
    /// session that rho adds back while it trusts hooks as `trust` says.
    pub(super) fn allowed(&self, trust: ProjectTrust) -> Allowed {
        rho_sessions::permission_policy::worktree_programs(trust, Some(self.permission_mode.0))
    }

    /// The mode the session was last in.
    pub(super) fn mode(&self) -> ModeCap {
        self.permission_mode
    }

    /// The session runs in `mode` now; whether that is news.
    pub(in crate::app::daemon_host) fn set_mode(&mut self, mode: PermissionMode) -> bool {
        std::mem::replace(&mut self.permission_mode, ModeCap(mode)) != ModeCap(mode)
    }

    /// What reopens the session, which `had` this trust before the settings
    /// took from it, under `grant` in `login`, the environment of the user's
    /// login shell.
    fn open_with(
        &self,
        login: &ClientEnvironment,
        grant: CallerContext,
        had: ProjectTrusts,
    ) -> Result<OpenWith, RpcError> {
        // The login's own `RHO_SESSION_*` give way to the grant's.
        Ok(OpenWith::under(grant, login, self.setup())?.holding(had, self.project_trust))
    }

    /// The setup the session opened with, but for what [`Self::of_setup`]
    /// leaves out.
    fn setup(&self) -> SessionSetup {
        let without = match self.questions {
            true => Default::default(),
            false => [SessionPart::Questions].into(),
        };
        SessionSetup {
            without,
            child_threads: self.child_threads,
            idle_wake: self.idle_wake,
            surfaces: self.surfaces,
            session_secret_asks: self.session_secret_asks,
            ..SessionSetup::default()
        }
    }
}

impl Sessions {
    /// A plain prompt or attach brings no setup for future turns. Keep the
    /// previous one, but always record this opening's trust and mode.
    pub(super) fn opening_to_save(&self, session: &LoadedSession) -> SavedOpening {
        if session.setup == SessionSetup::default() {
            SavedOpening::of_setup(
                &self.last_setup(&session.id),
                session.environment.project_trust(),
                mode_of(&session.feed.options()),
            )
        } else {
            SavedOpening::of(session)
        }
    }

    /// The mode session `id` is in, while it is loaded here.
    pub(super) fn loaded_mode(&self, id: &SessionId) -> Option<PermissionMode> {
        let session = self.loaded().get(id).cloned()?;
        Some(mode_of(&session.feed.options()))
    }
}

/// The mode `options` say a session is in; the strictest for one this rho
/// does not know, which no session it runs is in.
fn mode_of(options: &SessionOptions) -> PermissionMode {
    ModeCap::from_wire(options.permission_mode.current).0
}

impl LoadedSession {
    /// Tells the session's clients its `options`, and keeps the mode they
    /// say on its job, for opening it later with no client.
    pub(super) fn update_options(&self, options: SessionOptions) {
        self.jobs.set_opening_mode(&self.job, mode_of(&options));
        self.feed.update_options(options);
    }

    /// The session's agent left plan mode for `mode`, which it gives back.
    /// Kept on its job at once, as a trigger the agent's next call adds goes
    /// by it; the options follow as the turn ends.
    pub(super) fn left_plan(&self, mode: PermissionMode) -> PermissionMode {
        self.jobs.set_opening_mode(&self.job, mode);
        mode
    }
}

impl OpenedSession {
    /// This session in the most permissive mode it offers within `cap`: as
    /// it opened, when that already is. Shut down when it cannot run in one,
    /// or opened on another model than `own`, the one its file keeps.
    pub(super) async fn held_to(
        mut self,
        own: Option<&CurrentModel>,
        cap: ModeCap,
    ) -> Result<Self, RpcError> {
        let held = match self.on_its_model(own) {
            Ok(()) => self.hold_within(cap).await,
            Err(error) => Err(error),
        };
        match held {
            Ok(()) => Ok(self),
            Err(error) => {
                self.engine.shutdown().await;
                Err(open_failed(error))
            }
        }
    }

    /// Whether it runs on `own`, the model its file keeps, if it keeps one:
    /// an open that cannot use it falls back to the config's.
    fn on_its_model(&self, own: Option<&CurrentModel>) -> anyhow::Result<()> {
        let runs_on = match &self.engine {
            Engine::Rho(runtime) => runtime.current_model(),
            // It signs in by itself, on the model its folder keeps.
            Engine::Acp(_) => return Ok(()),
        };
        match own {
            Some(own) if *own != runs_on => anyhow::bail!(
                "Rho can't use its model, {}, by itself. Open the session to go on",
                own.model
            ),
            Some(_) | None => Ok(()),
        }
    }

    async fn hold_within(&mut self, cap: ModeCap) -> anyhow::Result<()> {
        let (current, available) = match &self.engine {
            Engine::Rho(runtime) => {
                let mode = runtime.permission_mode();
                let modes = session_options::permission_modes(mode, &self.config);
                (mode.into(), modes)
            }
            Engine::Acp(turns) => {
                let modes = turns.options().permission_mode;
                (modes.current, modes.available)
            }
        };
        let mode = within_cap(current, &available, cap).map_err(|Unoffered| {
            anyhow::anyhow!("it runs in no mode as strict as {}", cap.0.label())
        })?;
        let Some(mode) = mode.and_then(|mode| PermissionMode::try_from(mode).ok()) else {
            return Ok(());
        };
        match &mut self.engine {
            Engine::Rho(runtime) => runtime.set_permission_mode(mode, &self.config).await?,
            // The tools it is served follow as its turn starts.
            Engine::Acp(turns) => turns.open_in(mode)?,
        }
        Ok(())
    }
}

/// Whether `error`, which [`Sessions::session_unattended`] answered, says
/// that the session cannot be opened, and why, rather than that it is busy,
/// open elsewhere or gone, or that the daemon stops.
pub(super) fn cannot_open(error: &RpcError) -> bool {
    !matches!(
        error.error_code(),
        Some(
            ErrorCode::SessionBusy
                | ErrorCode::SessionInUse
                | ErrorCode::SessionNotFound
                | ErrorCode::DaemonStopping
        )
    )
}

impl Sessions {
    /// Session `id`, loaded: as it is, or reopened with no client, from
    /// what the daemon holds or saved of its last opening, never with more
    /// rights than it had. One that cannot be opened ([`cannot_open`]) shows
    /// why as a turn that failed, and its starter is told, if it reports to
    /// one, unless nothing went wrong ([`NotUnattended::is_quiet`]). A queue
    /// says so itself.
    pub(super) async fn session_unattended(
        &self,
        id: &SessionId,
        opened_for: OpenedFor,
    ) -> Result<Arc<LoadedSession>, RpcError> {
        if let Some(session) = self.loaded().get(id) {
            return Ok(Arc::clone(session));
        }
        let open = self.begin_open();
        // Before the lock: a login shell that hangs must not hold up a
        // client that opens the session.
        let login = self.login.environment().await;
        let _reopening = self.reopening.lock(id).await;
        let loaded = self.loaded().get(id).cloned();
        if let Some(session) = loaded {
            return Ok(session);
        }
        self.open_unattended(&open, id, opened_for, &login)
            .await
            .map_err(|NotOpened { error, quiet }| {
                if !quiet && opened_for == OpenedFor::DaemonTurn && cannot_open(&error) {
                    self.show_not_opened(id, &error);
                }
                error
            })
    }

    /// The setup a prompt from session control reopens session `id` with:
    /// what its job saved of its last opening, and its client's MCP servers
    /// while the daemon still holds them. The default one for a session with
    /// nothing saved, or whose children its client's host ran: that host is
    /// not there to run any.
    pub(super) fn last_setup(&self, id: &SessionId) -> SessionSetup {
        match self.last_opening(id) {
            Some(saved) if saved.child_threads == ChildThreads::Daemon => SessionSetup {
                mcp_servers: self.pull_requests.kept_mcp_servers(id),
                ..saved.setup()
            },
            Some(_) | None => SessionSetup::default(),
        }
    }

    /// Refuses a prompt of session `id` before it reopens the session, when
    /// that was last in a mode above `cap` or `limit`
    /// ([`refuse_closed_above`]). One that is loaded is checked as its turn
    /// starts.
    pub(super) fn refuse_closed_above(
        &self,
        id: &SessionId,
        cap: ModeCap,
        limit: Option<&SessionLimit>,
    ) -> Result<(), RpcError> {
        if self.loaded().contains_key(id) {
            return Ok(());
        }
        match self.last_opening(id) {
            Some(saved) => refuse_closed_above(id, saved.permission_mode, cap, limit),
            None => Ok(()),
        }
    }

    /// What session `id`'s job saved of its last opening, while no other job
    /// writes the session.
    fn last_opening(&self, id: &SessionId) -> Option<SavedOpening> {
        match self.jobs.session_job(id) {
            SessionJob::Last(job) => job.opening,
            SessionJob::Busy(_) | SessionJob::New => None,
        }
    }

    /// Whether session `id`'s client asked for no turns the daemon starts.
    pub(super) fn takes_no_daemon_turns(&self, id: &SessionId) -> bool {
        match self.jobs.session_job(id) {
            SessionJob::Last(job) => {
                SavedOpening::of_job(&job, OpenedFor::DaemonTurn)
                    == Err(NotUnattended::TakesNoTurns)
            }
            SessionJob::Busy(_) | SessionJob::New => false,
        }
    }

    /// Whether session `id` waits for a person to set the setting that
    /// trusts projects' hooks ([`NotUnattended::HooksUndecided`]), as last
    /// read.
    pub(super) fn waits_for_hooks_setting(&self, id: &SessionId, opened_for: OpenedFor) -> bool {
        let SessionJob::Last(job) = self.jobs.session_job(id) else {
            return false;
        };
        SavedOpening::of_job_under(&job, opened_for, self.settings.last_hooks_setting())
            == Err(NotUnattended::HooksUndecided)
    }

    /// [`Self::waits_for_hooks_setting`], the settings read again first if
    /// the file changed.
    pub(super) async fn still_waits_for_hooks_setting(
        &self,
        id: &SessionId,
        opened_for: OpenedFor,
    ) -> bool {
        // One that does not load leaves the last that did.
        let _ = self.settings.agent_config().await;
        self.waits_for_hooks_setting(id, opened_for)
    }

    /// [`Self::session_unattended`] for a session that is not loaded, its
    /// reopen lock held.
    async fn open_unattended(
        &self,
        open: &CountedOpen<'_>,
        id: &SessionId,
        opened_for: OpenedFor,
        login: &ClientEnvironment,
    ) -> Result<Arc<LoadedSession>, NotOpened> {
        // What is kept waits for the setting too.
        if self.still_waits_for_hooks_setting(id, opened_for).await {
            return Err(NotUnattended::HooksUndecided.into());
        }
        // Taken whatever else comes of it: it holds its client's credentials.
        let kept = self.pull_requests.take_opening(id);
        let job = match self.jobs.session_job(id) {
            SessionJob::Last(job) => job,
            SessionJob::Busy(job) => return Err(writing(&job, id).into()),
            SessionJob::New => return Err(NotUnattended::NothingSaved.into()),
        };
        // Read again if it changed, so a hand edit that turned hooks off
        // counts.
        let settings = config_for_saved(&self.settings).await?;
        let saved = SavedOpening::of_job_under(&job, opened_for, settings.trust_project_hooks)?;
        let had = SavedOpening::of_job(&job, opened_for)?.project_trust;
        let with = match kept {
            Some(kept) => kept.holding(had, saved.project_trust),
            None => saved.open_with(login, job.grant.clone(), had)?,
        };
        let opened = self
            .reopen(
                open,
                id,
                &with,
                FirstTurn::Daemon,
                Some(saved.permission_mode),
            )
            .await?;
        Ok(opened)
    }

    /// Shows that session `id` could not be opened, as `error` says, on its
    /// job, and tells the session it reports to.
    fn show_not_opened(&self, id: &SessionId, error: &RpcError) {
        // The turn a restart interrupted still continues once the session
        // opens, and tells of its own end.
        if self.restart_resumes.waits(id) {
            return;
        }
        let SessionJob::Last(job) = self.jobs.session_job(id) else {
            return;
        };
        if !self.jobs.not_opened(&job.id, &error.message) {
            return;
        }
        match &job.reports_to {
            Some(starter @ Addressed::Here(_)) => {
                let loaded = self.loaded_at(starter);
                let inbox = loaded
                    .as_ref()
                    .and_then(|starter| starter.peer_wake.inbox());
                // One not loaded is told as it loads.
                if let (Some(inbox), Some(end)) = (inbox, self.jobs.untold_end(&job.id, starter)) {
                    self.tell_untold(inbox, starter, end);
                }
            }
            Some(Addressed::There(_)) => self.hand_over_end(&job.id),
            None => {}
        }
    }
}

#[cfg(test)]
#[path = "unattended_tests.rs"]
mod tests;
