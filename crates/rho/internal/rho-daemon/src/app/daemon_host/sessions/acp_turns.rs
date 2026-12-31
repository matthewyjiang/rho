//! Daemon sessions whose turns an agent on an external runtime (Claude
//! Code, Antigravity) runs over ACP ([`SessionEngine::AcpSession`], or
//! [`SessionEngine::AgentSession`] for an agent of rho's there). Each
//! turn is one run of the agent's process: the first starts the agent's own
//! session, which keeps the conversation, and each later one reopens it
//! (`session/resume` or `session/load`). Nothing runs between turns, so an
//! unload or a daemon restart needs nothing but what the turns saved.
//!
//! The session's file holds each prompt and reply, for listings, search and
//! reading. Its folder holds the agent's status, which names the agent's
//! session, and its attach journal, every turn's from its prompt, which the
//! session's feed replays as it reopens. A turn shows clients what its run
//! records, mapped as an external subagent run's is ([`run`]).
//!
//! The agent runs as it was bound, with its own tools, model and context:
//! Rho's tree, compaction, steering and hooks do not reach it (see
//! `engine.rs`). Its permission mode and model change from the next
//! turn on; the session's folder keeps them
//! (see `acp_turns/settings.rs`). A person who attends the session answers what
//! the agent asks them (see `acp_asks.rs`). The session serves the agent
//! tools of rho's, whose calls run in the session (see `rho_sessions::app::served_tools`), and
//! delivers the results of the work they start into its turns (see
//! `rho_sessions::app::served_tools::delivery`), and into the turns the daemon starts on its own
//! where the session's client takes them (see `acp_turns/daemon_turn.rs`).
//!
//! Its agent names no session, so rho's title agent names it from its first
//! message, as a session of rho's is named (see `session_runtime/title.rs`):
//! asked at the first prompt of a person's that the session saves while
//! loaded, on rho's model and the session's credentials, and never at a
//! turn the daemon starts. A failed turn does not ask again, as a session
//! of rho's does: what failed it was the agent, not rho's model.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use rho_protocol as wire;
use rho_sdk::{
    model::{Message, ModelIdentity},
    CancellationToken, SessionId,
};

use super::{
    acp_asks::AllowedForSession,
    engine_replay::publish_journal,
    feed::Feed,
    held_context::UnsentContext,
    last_turn,
    open::Opening,
    open_failed::ModeUnsupported,
    run_services::RunServices,
    turn::{DaemonView, Ran},
    LoadedSession,
};
use crate::app::daemon_host::{jobs::JobRecord, subagents::failure_kind, wire::state_event};
use rho_other_agents::{
    ambient::Ambient,
    cli_runtime::{CliPrompt, PromptKind},
    permission::PermissionMode,
    run_artifacts::{AttachmentReader, PromptRecord},
    subagent::{self, RunState, RunStatus, ATTACHMENT_FILE_NAME, RESULT_FILE_NAME},
};
use rho_sessions::app::served_tools::{ServedTo, ServedTools, ToolsSetup, TurnBackground};
use rho_sessions::{
    added_dirs::{saved_dirs, AddedDirs, METADATA_KEY},
    app::{
        agent_binding::ExternalAgent,
        prompt_content::{Prompt, PromptContext},
        session_options::available_auths,
        session_runtime::{first_user_message, stamp_origin, TitleJob, TitleState},
        subagent_pool::ChildObserver,
        title_agent::TitleRequest,
    },
    session::{
        tree::{MessageKey, ProjectedMessage},
        DeleteOptions, Session as StoredSession, SessionEngine, SessionOrigin, SessionProvenance,
    },
};

mod attendance;
mod children;
mod commands;
mod daemon_turn;
pub(super) mod handed_off;
mod heard;
mod run;
pub(super) mod settings;
pub(super) mod started;
mod unjournaled;
mod unsent;

pub(super) use attendance::{attendance, Opener, StartedAs};

use commands::AgentCommands;
use unsent::UnsentPrompt;

/// Opens what runs the turns of the session `opening` names, which `agent`,
/// on an external runtime, runs, as `opener` opens it, and `started` as it
/// says, serving the agent the tools `tools` sets up: a new session's file
/// is written now. A mode the agent's runtime refuses, the one it was bound
/// in, the one a new session's client asked for in its place, or one the
/// session keeps, is refused here, not as each turn starts.
pub(super) fn open(
    opening: Opening,
    agent: ExternalAgent,
    (opener, started): (Opener, StartedAs),
    tools: ToolsSetup,
    services: RunServices<'_>,
) -> anyhow::Result<AcpTurns> {
    let agent = agent.attended_as(attendance(started, opener));
    let workspace = opening.cwd().to_path_buf();
    let fresh = matches!(opening, Opening::New { .. });
    let added_dirs = tools.added_dirs.clone();
    let mut turns = match opening {
        Opening::New {
            started_by,
            asked_mode,
            chosen_mode,
            ..
        } => {
            // Checked before the file is written, which names it; the
            // set-up keeps an asked or chosen one (`new.rs`).
            let mut agent = agent;
            let mode = asked_mode
                .or(chosen_mode)
                .unwrap_or(agent.permission_mode());
            if let Err(refused) = agent.set_permission_mode(mode) {
                return Err(ModeUnsupported::of(&agent, mode, &refused).into());
            }
            AcpTurns::create(
                SessionId::new(),
                workspace,
                agent,
                SessionProvenance {
                    origin: SessionOrigin::Daemon,
                    parent: None,
                    started_by: started_by.map(|session| session.to_string()),
                },
            )
        }
        Opening::Saved(file) => {
            let engine = file
                .engine()?
                .ok_or_else(|| anyhow::anyhow!("the session was saved by Rho's own loop"))?;
            AcpTurns::reopen(file, engine, agent)
        }
        Opening::Fork(_) => anyhow::bail!(
            "its agent, of another runtime, keeps the conversation, which Rho cannot fork"
        ),
    }?;
    if let Err(error) = turns.add_dirs(added_dirs) {
        // A new session whose open fails leaves nothing saved.
        if fresh {
            turns.discard();
        }
        return Err(error);
    }
    // Without one, the agent's own subagent tools stay off.
    turns.children = match turns.agent.starts_subagents() {
        true => tools.subagent_pool.child_observer(),
        false => None,
    };
    tools.environment.name_session(turns.id.as_str());
    let inboxes = || services.session_inboxes(&turns.id, turns.file.cwd());
    turns.tools = match tools.serve(
        &turns.id,
        turns.agent.agent(),
        ServedTo::Session {
            file: &turns.file,
            inboxes: &inboxes,
        },
    ) {
        Ok(tools) => tools,
        Err(error) => {
            if fresh {
                turns.discard();
            }
            return Err(error.into());
        }
    };
    Ok(turns)
}

/// A loaded session an agent on an external runtime runs.
pub(super) struct AcpTurns {
    id: SessionId,
    workspace: PathBuf,
    agent: ExternalAgent,
    file: Arc<StoredSession>,
    /// The directories the session added beside its workspace, which the
    /// agent gets each time its conversation opens.
    added_dirs: AddedDirs,
    /// The agent's status and attach journal.
    artifacts: PathBuf,
    /// The previous run may still be writing these files after its turn ended.
    writer: Option<tokio::sync::watch::Receiver<RunStatus>>,
    commands: AgentCommands,
    /// The conversation the file holds: each prompt, and each reply.
    history: Vec<Message>,
    model: ModelIdentity,
    /// The agent's own session, once a turn started one.
    agent_session: Option<String>,
    /// Whether a prompt of the session reached its agent, whose session
    /// then holds the runtime options it opened with: a run records the
    /// agent's session only once its first prompt is out.
    prompted: bool,
    allowed: AllowedForSession,
    /// The tools of rho's the session serves the agent, if any.
    tools: Option<ServedTools>,
    /// What hears of the children the agent starts on its own, as of the
    /// session's subagents (see the `children` module).
    children: Option<Arc<dyn ChildObserver>>,
    /// Whether the session asked rho's title agent to name it yet.
    title: TitleState,
    /// What a handoff that moved the session to the agent left it.
    handed_over: Option<handed_off::Seed>,
    /// What such a session showed through the handoff, which its opening
    /// feed takes.
    earlier: Vec<ProjectedMessage>,
}

impl AcpTurns {
    /// A new session `id` in `workspace`, from `provenance`, run by `agent`,
    /// with its file written now.
    pub(super) fn create(
        id: SessionId,
        workspace: PathBuf,
        agent: ExternalAgent,
        provenance: SessionProvenance,
    ) -> anyhow::Result<Self> {
        let (file, artifacts) = StoredSession::create_on_agent(
            &workspace,
            id.as_str(),
            agent.agent().saved(),
            agent.runtime(),
            provenance,
            agent.permission_mode().into(),
        )?;
        Ok(Self {
            model: settings::model_of(&agent),
            id,
            workspace,
            agent,
            file: Arc::new(file),
            added_dirs: AddedDirs::default(),
            commands: AgentCommands::in_folder(&artifacts),
            artifacts,
            writer: None,
            history: Vec::new(),
            agent_session: None,
            prompted: false,
            allowed: AllowedForSession::default(),
            tools: None,
            children: None,
            title: TitleState::Unasked,
            handed_over: None,
            earlier: Vec::new(),
        })
    }

    /// Saved session `file`, which `engine` runs, reopened to run more
    /// turns as `agent`, in the settings the session keeps: its
    /// conversation, and the agent's session its last turn left.
    pub(super) fn reopen(
        file: StoredSession,
        engine: SessionEngine,
        mut agent: ExternalAgent,
    ) -> anyhow::Result<Self> {
        let (artifacts, engine_mode) = match engine {
            SessionEngine::AcpSession {
                artifacts,
                permission_mode,
            }
            // `agent` is bound to the runtime it names (`open.rs`).
            | SessionEngine::AgentSession {
                artifacts,
                permission_mode,
                ..
            } => (
                artifacts.directory(&rho_other_agents::paths::rho_dir()?),
                permission_mode,
            ),
            SessionEngine::Acp { .. } | SessionEngine::Unknown => {
                anyhow::bail!("the session is not one an agent runs turn by turn")
            }
        };
        let agent_session = subagent::read_status(&artifacts.join(RESULT_FILE_NAME))
            .and_then(|status| status.runtime_session_id);
        // One a handoff moved from Rho's loop runs in the mode its engine
        // names until its folder keeps another, never in whatever the agent
        // was bound in.
        let handed_off = file.handed_off()?;
        let handed_off_mode = handed_off
            .as_ref()
            .map(|_| PermissionMode::try_from(engine_mode))
            .transpose()
            .map_err(|_| anyhow::anyhow!("the session runs in a mode this rho does not know"))?;
        settings::restore(&mut agent, &artifacts, handed_off_mode)?;
        let (history, handed_over, earlier) = match handed_off {
            Some(handed_off) => (
                handed_off.history,
                Some(handed_off::Seed::of(
                    &handed_off.handoff,
                    &handed_off.earlier,
                )),
                handed_off.earlier,
            ),
            None => (
                file.active_display_history()?
                    .into_iter()
                    .map(|row| row.message)
                    .collect(),
                None,
                Vec::new(),
            ),
        };
        Ok(Self {
            id: SessionId::from_string(file.id())?,
            workspace: file.cwd().to_path_buf(),
            model: settings::model_of(&agent),
            agent,
            file: Arc::new(file),
            added_dirs: AddedDirs::default(),
            commands: AgentCommands::in_folder(&artifacts),
            artifacts,
            writer: None,
            history,
            prompted: agent_session.is_some(),
            agent_session,
            allowed: AllowedForSession::default(),
            tools: None,
            children: None,
            title: TitleState::Unasked,
            handed_over,
            earlier,
        })
    }

    /// Runs the session with `added`, the directories it opens with. Those
    /// its file does not name yet are saved now: every later save keeps what
    /// the file last named, and the session may close before its next turn.
    fn add_dirs(&mut self, added: AddedDirs) -> anyhow::Result<()> {
        let saved = saved_dirs(self.file.session_metadata(METADATA_KEY)?.as_deref());
        if added.as_slice().iter().any(|dir| !saved.contains(dir)) {
            self.file
                .save_engine_dirs(&added, &self.history, self.model.clone())?;
        }
        self.added_dirs = added;
        Ok(())
    }

    /// The directories the session added beside its workspace.
    pub(super) fn added_dirs(&self) -> &AddedDirs {
        &self.added_dirs
    }

    /// Deletes the session, its file and the agent's artifacts, as for a
    /// new session whose open was refused.
    pub(super) fn discard(self) {
        let id = self.id.clone();
        // Its lease goes with it, so the delete takes the file.
        drop(self);
        if let Err(error) = StoredSession::delete_exact(id.as_str(), DeleteOptions::default()) {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::acp_turns",
                session = %id,
                error = format!("{error:#}"),
                "could not delete a session whose open was refused"
            );
        }
    }

    pub(super) fn session_id(&self) -> &SessionId {
        &self.id
    }

    /// The session's file.
    pub(super) fn file(&self) -> &Arc<StoredSession> {
        &self.file
    }

    /// The tools of rho's the session serves the agent, if any.
    pub(super) fn served(&self) -> Option<&ServedTools> {
        self.tools.as_ref()
    }

    /// [`Self::served`], to change them.
    pub(super) fn served_mut(&mut self) -> Option<&mut ServedTools> {
        self.tools.as_mut()
    }

    /// Stops what the tools the session serves the agent started.
    pub(super) async fn shutdown(self) {
        if let Some(tools) = self.tools {
            tools.shutdown().await;
        }
    }

    pub(super) fn workspace(&self) -> &Path {
        &self.workspace
    }

    pub(super) fn agent_id(&self) -> &str {
        self.agent.agent().id().as_str()
    }

    /// The runtime the agent runs on.
    pub(super) fn runtime(&self) -> rho_other_agents::agent_runtime::AgentRuntime {
        self.agent.runtime()
    }

    /// Whether a turn of the session started its agent's work, which
    /// opened the agent's session on its runtime options: its prompt
    /// reached the agent. A turn that failed before then, as on an option
    /// the agent does not offer, leaves them to change; so does a handoff,
    /// whose agent opens its own session at its first turn.
    pub(super) fn turn_started(&self) -> bool {
        self.prompted
    }

    /// Rewires the tools the session serves its agent for its mode, with
    /// the classifier models of `config`, as a client set the mode (see
    /// [`ServedTools::reapply`]).
    pub(super) async fn reapply_served_mode(&mut self, config: rho_sessions::config::Config) {
        if let Some(tools) = &mut self.tools {
            tools.reapply(self.agent.permission_mode(), config).await;
        }
    }

    /// The feed of the session, its turns recorded on `job`: what it
    /// showed before a handoff moved it to the agent, if one did, what the
    /// agent showed in the turns before, from its attach journal, then how
    /// the job's last turn ended, which a new session has none of. The
    /// checklist and the surfaces the journal shows go to the served `todo`
    /// and `ui` tools too.
    pub(super) fn opening_feed(&mut self, job: &JobRecord) -> Feed {
        let last = job.moved();
        let feed = Feed::new(
            (&last.state).into(),
            last.turn.clone(),
            StoredSession::title(&self.workspace, self.id.as_str()).unwrap_or_else(|error| {
                tracing::debug!(target: "rho_coding_agent::app::daemon_host::sessions::acp_turns", %error, "could not read the session's title");
                None
            }),
            self.options(),
            self.agent_id().to_owned(),
        );
        feed.seed_runtime_options(self.runtime_options().clone().into());
        let earlier = std::mem::take(&mut self.earlier);
        handed_off::publish_earlier(&feed, &earlier, &self.workspace);
        let journal = self.artifacts.join(ATTACHMENT_FILE_NAME);
        if journal.exists() {
            match AttachmentReader::new(journal).read_new() {
                Ok(events) => {
                    publish_journal(&feed, &events, last_turn::of_job(job).as_ref());
                    if let Some(tools) = self.served() {
                        tools.restore(&events);
                    }
                }
                Err(error) => {
                    tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::acp_turns",
                        session = %self.id,
                        error = format!("{error:#}"),
                        "could not read the agent's journal; the session shows only its new turns"
                    )
                }
            }
        }
        if let (Some(outcome), Some(turn)) = (job.outcome.clone(), last.turn.clone()) {
            feed.publish([
                wire::SessionEvent::TurnEnded { turn, outcome },
                state_event(&last),
            ]);
        }
        feed
    }

    /// The key of every keyed row the session's file saved.
    pub(super) fn saved_keys(&self) -> Vec<MessageKey> {
        self.file.saved_message_keys().unwrap_or_else(|error| {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::acp_turns",
                session = %self.id,
                error = format!("{error:#}"),
                "could not read the session's saved message keys; a prompt sent again with the key of a saved message starts a turn"
            );
            Vec::new()
        })
    }

    /// Runs `prompt`'s turn, which `view` shows, as one run of the agent,
    /// in `environment`, until it ends or `cancel` stops it. The agent reads
    /// who wrote the prompt, `origin`, when the person did not; the session
    /// saves and shows it as sent. A command of the agent's goes alone: the
    /// prompt's context, and whatever else the agent is owed, waits for the
    /// next message.
    pub(super) async fn run_turn(
        &mut self,
        view: &mut DaemonView,
        prompt: Prompt,
        key: Option<MessageKey>,
        origin: Option<&wire::MessageOrigin>,
        environment: Ambient,
        cancel: &CancellationToken,
    ) -> Result<Ran, wire::TurnError> {
        let Prompt { person, context } = prompt;
        let saved = Message::User(person.blocks().to_vec().into());
        // Back to the session, for its next prompt, unless the run sends it.
        let context = UnsentContext::take_kept(&view.session, &self.artifacts, context);
        let stamped = stamp_origin(person.clone(), origin);
        let kind = self.kind_of(&prompt_of(&stamped)?);
        let ahead = match kind {
            PromptKind::Message => context.held(),
            PromptKind::Command => PromptContext::default(),
        };
        let sent = prompt_of(&ahead.before(stamped))?;
        // Clients see who wrote it elsewhere, not the line that tells the
        // agent.
        let record = match origin {
            Some(_) => {
                PromptRecord::ShownAs(prompt_of(&ahead.before(person))?.to_attachment_event())
            }
            None => PromptRecord::Shown,
        };
        // One it owes is saved first; the run then starts no agent.
        if (cancel.is_cancelled() && !view.owes_prompt()) || !view.may_save_prompt() {
            return Ok(Ran::Cancelled);
        }
        let asked = TurnPrompt {
            save: PromptSave::First(saved, key),
            sent,
            kind,
            context: match kind {
                PromptKind::Message => Some(context),
                // Kept before the run, which the daemon may not outlive.
                PromptKind::Command => {
                    drop(context);
                    None
                }
            },
            record,
        };
        // What the served tools' background work left rides ahead of it.
        let background = self
            .tools
            .as_mut()
            .map(|tools| tools.deliver_into_turn(kind));
        self.run_asked(view, asked, background, environment, cancel)
            .await
    }

    /// How the agent reads `prompt`. The one that starts its conversation is
    /// a message, whatever it says: it carries what the agent must have from
    /// the start, such as a handoff's summary.
    fn kind_of(&self, prompt: &CliPrompt) -> PromptKind {
        match self.agent_session {
            Some(_) => self.commands.kind_of(prompt),
            None => PromptKind::Message,
        }
    }

    /// Runs `asked`'s turn, which `view` shows, as one run of the agent, in
    /// `environment`, delivering `background` into it, until it ends or
    /// `cancel` stops it, saving its prompt as `asked` says. A turn that
    /// could not start its run, as one whose prompt the file did not take,
    /// runs nothing, and puts `background`'s results back.
    async fn run_asked(
        &mut self,
        view: &mut DaemonView,
        asked: TurnPrompt,
        background: Option<TurnBackground>,
        environment: Ambient,
        cancel: &CancellationToken,
    ) -> Result<Ran, wire::TurnError> {
        let TurnPrompt {
            save,
            sent,
            kind,
            context,
            record,
        } = asked;
        let saved = self.history.len();
        if let Err(error) = self.prepare(&save, &sent) {
            if self.history.len() > saved {
                // In the conversation, so no later turn runs it again.
                view.began();
            }
            if let (Some(tools), Some(background)) = (&mut self.tools, background) {
                tools.put_back(background);
            }
            return Err(error);
        }
        // A person's prompt, saved: the session's name comes from its first.
        if matches!(save, PromptSave::First(..)) && !cancel.is_cancelled() {
            if let Some(title) = self.request_title(&view.session).await {
                view.name_session(title);
            }
        }
        // Only the run that starts the agent's conversation gets it.
        let ahead = (self.handed_over.as_ref())
            .filter(|_| self.agent_session.is_none())
            .and_then(|seed| seed.ahead_of(&sent));
        let run = self
            .run(
                view,
                (sent, kind, ahead),
                record,
                background,
                environment,
                cancel,
            )
            .await;
        // The agent's session holds the runtime options it opened with.
        if run.prompted {
            if let Some(context) = context {
                context.send();
            }
            self.prompted = true;
            view.session.mark_turn_started();
        }
        // What the adapter said as the turn started it reaches clients.
        view.session.engine();
        // The daemon's own prompt, once the agent got it, as its results.
        if let (PromptSave::OnceSent(message), true) = (save, run.prompted) {
            if let Err(error) =
                self.save_messages(vec![message], /*first_key*/ None, Vec::new())
            {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::acp_turns",
                    session = %self.id,
                    error = format!("{error:#}"),
                    "could not save the daemon's prompt to the session's file"
                );
            }
        }
        // However its run ended.
        if let Some(mode) = run.left_plan_for {
            self.keep_left_plan_for(mode, &view.session);
        }
        // A run that failed got the ends it was told of all the same.
        let (status, said) = match run.ended {
            Ok(ended) => ended,
            Err(error) => {
                self.save_said(Vec::new());
                return Err(error);
            }
        };
        if let Some(agent_session) = &status.runtime_session_id {
            self.agent_session = Some(agent_session.clone());
        }
        // Every reply the run gave, and every steer the agent took, in
        // order: a follow-up turn the run sent for background results adds
        // a reply after the first. The journal still holds them, which a
        // reopen shows.
        self.save_said(said);
        match status.state {
            // A run's status keeps its answer, not why the agent stopped.
            RunState::Ok => Ok(Ran::Completed(wire::TurnOutcome::Answered {
                text: status.result.unwrap_or_default(),
                stop: wire::AnswerStop::EndTurn,
            })),
            RunState::Error => Err(wire::TurnError {
                kind: failure_kind(status.failure),
                message: status
                    .error
                    .unwrap_or_else(|| "the agent's run failed".to_owned()),
            }),
            // A cancel reached it, or the run returned before it ended.
            RunState::Stopped | RunState::Queued | RunState::Starting | RunState::Running => {
                Ok(Ran::Cancelled)
            }
        }
    }

    /// The job that names `session`, when it has yet to ask for one while
    /// loaded, from the first message it saved, on the global config as it
    /// is now, whose model is rho's. The job costs no model call once the
    /// session has a title.
    async fn request_title(&mut self, session: &LoadedSession) -> Option<TitleJob> {
        if !self.title.ask() {
            return None;
        }
        let first = first_user_message(&self.history)?;
        // Fails only before any config loaded, when no session opens.
        let config = session.settings.agent_config().await.ok()?;
        let mut config = (*config).clone();
        if let Some(chosen) = &mut config.conversation_model {
            chosen.settle_inferred_auth(&available_auths(session.environment.credentials()).await);
        }
        Some(TitleJob::new(
            TitleRequest {
                session_host: crate::tools::sessions::host(crate::usage::ledger(cfg!(test))),
                config,
                config_path: session.settings.agent_path().to_path_buf(),
                cwd: self.workspace.clone(),
                added_dirs: self.added_dirs.clone(),
                environment: session.environment.clone(),
                session: self.id.clone(),
                input: rho_sessions::title::session_input(first),
            },
            self.file.id().to_owned(),
        ))
    }

    /// Readies the run of a turn whose prompt `save` says when to save and
    /// whose run sends `sent`: saves a person's prompt, notes the prompt the
    /// run has yet to send ([`UnsentPrompt`]), and writes the run's
    /// starting status. Nothing ran if it fails.
    fn prepare(&mut self, save: &PromptSave, sent: &CliPrompt) -> Result<(), wire::TurnError> {
        if let PromptSave::First(message, key) = save {
            self.save_messages(vec![message.clone()], key.clone(), Vec::new())
                .map_err(|error| failed(format!("could not save the prompt: {error:#}")))?;
        }
        subagent::ensure_private_directory(&self.artifacts)
            .map_err(|error| failed(format!("could not make the agent's folder: {error}")))?;
        UnsentPrompt::in_folder(&self.artifacts).track(save, sent);
        subagent::initialize_status(&self.artifacts.join(RESULT_FILE_NAME), &self.started())
            .map_err(|error| failed(format!("could not write the agent's status: {error}")))
    }

    /// The status a turn's run starts from. It keeps the agent's session
    /// id, which a reopen reads from the status: a turn that ends before it
    /// resumed the session must not forget it.
    fn started(&self) -> RunStatus {
        RunStatus {
            runtime_session_id: self.agent_session.clone(),
            ..self.agent.agent().artifact_identity().starting_status()
        }
    }

    /// Saves what the agent `said` in a turn that ended, and which background
    /// processes it heard the end of by then.
    fn save_said(&mut self, said: Vec<Message>) {
        // Shared, so the save may change the rest of the session.
        let tools = self.tools.take();
        let saved = match &tools {
            Some(tools) => {
                tools.save_heard(|heard| self.save_messages(said, /*first_key*/ None, heard))
            }
            None => self.save_messages(said, /*first_key*/ None, Vec::new()),
        };
        self.tools = tools;
        if let Err(error) = saved {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::acp_turns",
                session = %self.id,
                error = format!("{error:#}"),
                "could not save the agent's replies to the session's file"
            );
        }
    }

    /// Adds `messages` to the conversation, saved to the session's file, the
    /// first under `first_key` if it has one, with the background processes
    /// the agent `heard` the end of;
    /// none of either saves nothing. A save the file did not take leaves them out of
    /// the history too, so the next save's revision still follows the
    /// file's.
    fn save_messages(
        &mut self,
        messages: Vec<Message>,
        first_key: Option<MessageKey>,
        heard: Vec<String>,
    ) -> anyhow::Result<()> {
        if messages.is_empty() && heard.is_empty() {
            return Ok(());
        }
        let kept = self.history.len();
        self.history.extend(messages.iter().cloned());
        let model = self.model.clone();
        let saved =
            self.file
                .save_engine_history(&self.history, &messages, first_key, model, heard);
        if saved.is_err() {
            self.history.truncate(kept);
        }
        saved
    }
}

/// A turn's prompt: when the session's file saves it as the turn's user
/// message, what the agent is sent, and what the run's journal, which
/// clients see live and as it replays, records for it.
struct TurnPrompt {
    save: PromptSave,
    sent: CliPrompt,
    /// How the agent reads it.
    kind: PromptKind,
    /// The clients' context it carries, which the session holds until the
    /// run sends it.
    context: Option<UnsentContext>,
    record: PromptRecord,
}

/// When the session's file saves a turn's prompt as its user message.
enum PromptSave {
    /// Before the run, whatever the run does: a person's prompt, under the
    /// key that says which it was.
    First(Message, Option<MessageKey>),
    /// Once the run sent it: the daemon's own, which a run that never sent
    /// it, putting back what it carried, leaves unsaid.
    OnceSent(Message),
    /// Never: the file saved it with the turn a restart cut short before
    /// that turn's run sent it, which this turn resends (see `unsent`).
    Saved,
}

/// Converts `input` into the text and image blocks an external runtime takes.
fn prompt_of(input: &rho_sdk::UserInput) -> Result<CliPrompt, wire::TurnError> {
    CliPrompt::from_user_input(input).map_err(|message| failed(message.to_owned()))
}

fn failed(message: String) -> wire::TurnError {
    wire::TurnError {
        kind: wire::TurnErrorKind::Other,
        message,
    }
}
