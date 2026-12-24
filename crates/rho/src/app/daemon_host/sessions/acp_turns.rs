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
//! records, mapped as an external subagent run's is ([`ExternalEvents`]).
//!
//! The agent runs as it was bound, with its own tools, model and context:
//! Rho's tree, compaction, steering, MCP servers and hooks do not reach it
//! (see `engine.rs`). Its permission mode and model change from the next
//! turn on; the session's folder keeps them
//! (see `acp_turns/settings.rs`). A person who attends the session answers what
//! the agent asks them (see `acp_asks.rs`). The session serves the agent
//! tools of rho's, whose calls run in the session (see `acp_tools.rs`), and
//! delivers the results of the work they start into its turns (see
//! `acp_background.rs`), and into the turns the daemon starts on its own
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
    model::{ContentBlock, ImageContent, Message, ModelIdentity},
    CancellationToken, SessionId,
};
use rho_tools::cancellation::RunCancellation;
use tokio::sync::mpsc;

use super::{
    acp_asks::{AllowedForSession, TurnAsks},
    acp_background, acp_instructions,
    acp_tools::{ServedTools, ToolsSetup, TurnBackground, TurnTools},
    engine_replay::publish_journal,
    feed::Feed,
    open::Opening,
    open_failed::ModeUnsupported,
    turn::{spawn_title, DaemonView, Ran},
    LoadedSession,
};
use crate::{
    acp_runtime::person::{Attendance, Heard, Person},
    added_dirs::{saved_dirs, AddedDirs, METADATA_KEY},
    app::{
        agent_binding::{CliRunInputs, ExternalAgent},
        daemon_host::{jobs::JobRecord, subagents::failure_kind, wire::state_event},
        prompt_content::Prompt,
        session_events::{runtime_model, ExternalEvents},
        session_runtime::{first_user_message, stamp_origin, TitleJob, TitleState},
        starter_report::StarterReport,
        subagent_pool::ChildObserver,
        title_agent::TitleRequest,
    },
    cli_runtime::{status_sink::RunObserver, CliPrompt},
    permission::PermissionMode,
    run_artifacts::{AttachmentEvent, AttachmentReader, JournalStart, PromptRecord},
    session::{
        tree::{MessageKey, ProjectedMessage, ShownSurface},
        Session as StoredSession, SessionEngine, SessionOrigin, SessionProvenance,
    },
    session_environment::Ambient,
    subagent::{self, RunState, RunStatus, ATTACHMENT_FILE_NAME, RESULT_FILE_NAME},
};

mod attendance;
mod children;
mod daemon_turn;
pub(super) mod handed_off;
pub(super) mod settings;
pub(super) mod started;
mod unsent;

pub(super) use attendance::{attendance, Opener, StartedAs};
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
    tools: ToolsSetup<'_>,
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
    turns.tools = tools.serve(&turns.id, &turns.file, &turns.agent);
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
    /// What the first run of the agent's conversation carries ahead of its
    /// prompt, for a session a handoff moved to it (see `handed_off.rs`):
    /// sent until a run starts that conversation.
    handoff_summary: Option<String>,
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
            model: model_of(&agent),
            id,
            workspace,
            agent,
            file: Arc::new(file),
            added_dirs: AddedDirs::default(),
            artifacts,
            history: Vec::new(),
            agent_session: None,
            prompted: false,
            allowed: AllowedForSession::default(),
            tools: None,
            children: None,
            title: TitleState::Unasked,
            handoff_summary: None,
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
                artifacts.directory(&crate::paths::rho_dir()?),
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
        let (history, handoff_summary, earlier) = match handed_off {
            Some(handed_off) => (
                handed_off.history,
                handed_off::summary_preamble(&handed_off.handoff),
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
            model: model_of(&agent),
            agent,
            file: Arc::new(file),
            added_dirs: AddedDirs::default(),
            artifacts,
            history,
            prompted: agent_session.is_some(),
            agent_session,
            allowed: AllowedForSession::default(),
            tools: None,
            children: None,
            title: TitleState::Unasked,
            handoff_summary,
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
        if let Err(error) = StoredSession::delete_exact(id.as_str()) {
            tracing::warn!(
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
    pub(super) fn runtime(&self) -> crate::agent::AgentRuntime {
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
    pub(super) async fn reapply_served_mode(&mut self, config: crate::config::Config) {
        if let Some(tools) = &mut self.tools {
            tools.reapply(self.agent.permission_mode(), config).await;
        }
    }

    /// The feed of the session, its turns recorded on `job`: what it
    /// showed before a handoff moved it to the agent, if one did, what the
    /// agent showed in the turns before, from its attach journal, then how
    /// the job's last turn ended, which a new session has none of.
    pub(super) fn opening_feed(&mut self, job: &JobRecord) -> Feed {
        let last = job.moved();
        let feed = Feed::new(
            (&last.state).into(),
            last.turn.clone(),
            StoredSession::title(&self.workspace, self.id.as_str()).unwrap_or_else(|error| {
                tracing::debug!(%error, "could not read the session's title");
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
                    publish_journal(&feed, &events);
                    self.restore_surfaces(&events);
                }
                Err(error) => tracing::warn!(
                    session = %self.id,
                    error = format!("{error:#}"),
                    "could not read the agent's journal; the session shows only its new turns"
                ),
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

    /// Has the served `ui` tool hold the surfaces a journal's `events`
    /// showed, so that it takes actions on them and updates to them.
    fn restore_surfaces(&self, events: &[AttachmentEvent]) {
        let Some(surfaces) = self.served().and_then(|tools| tools.set().surfaces()) else {
            return;
        };
        for event in events {
            let AttachmentEvent::ToolContent { key, content } = event else {
                continue;
            };
            for content in content {
                if let wire::ToolContent::Surface { surface, messages } = content {
                    surfaces.restore(&ShownSurface {
                        call: key.clone(),
                        surface: surface.clone(),
                        messages: messages.clone(),
                    });
                }
            }
        }
    }

    /// The key of every keyed row the session's file saved: those of the
    /// prompts Rho's loop ran before a handoff moved the session to the
    /// agent, whose own saves keep none.
    pub(super) fn saved_keys(&self) -> Vec<MessageKey> {
        self.file.saved_message_keys().unwrap_or_else(|error| {
            tracing::warn!(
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
    /// saves and shows it as sent.
    pub(super) async fn run_turn(
        &mut self,
        view: &mut DaemonView,
        prompt: Prompt,
        origin: Option<&wire::MessageOrigin>,
        environment: Ambient,
        cancel: &CancellationToken,
    ) -> Result<Ran, wire::TurnError> {
        let Prompt { person, context } = prompt;
        let saved = Message::User(person.blocks().to_vec().into());
        let sent = prompt_of(&context.clone().before(stamp_origin(person.clone(), origin)))?;
        // Clients see who wrote it elsewhere, not the line that tells the
        // agent.
        let record = match origin {
            Some(_) => {
                PromptRecord::ShownAs(prompt_of(&context.before(person))?.to_attachment_event())
            }
            None => PromptRecord::Shown,
        };
        if cancel.is_cancelled() {
            return Ok(Ran::Cancelled);
        }
        let asked = TurnPrompt {
            save: PromptSave::First(saved),
            sent,
            record,
        };
        // What the served tools' background work left rides ahead of it.
        let background = self.tools.as_mut().map(ServedTools::deliver_into_turn);
        self.run_asked(view, asked, background, environment, cancel)
            .await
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
        let TurnPrompt { save, sent, record } = asked;
        if let Err(error) = self.prepare(&save, &sent) {
            if let (Some(tools), Some(background)) = (&mut self.tools, background) {
                tools.put_back(background);
            }
            return Err(error);
        }
        // A person's prompt, saved: the session's name comes from its first.
        if matches!(save, PromptSave::First(_)) {
            if let Some(title) = self.request_title(&view.session).await {
                spawn_title(&view.session, title);
            }
        }
        let RunEnd { prompted, ended } = self
            .run(view, sent, record, background, environment, cancel)
            .await;
        // The agent's session holds the runtime options it opened with.
        if prompted {
            self.prompted = true;
            view.session.mark_turn_started();
        }
        // What the adapter said as the turn started it reaches clients.
        view.session.engine();
        // The daemon's own prompt, once the agent got it, as its results.
        if let (PromptSave::OnceSent(message), true) = (save, prompted) {
            if let Err(error) = self.save_messages(vec![message]) {
                tracing::warn!(
                    session = %self.id,
                    error = format!("{error:#}"),
                    "could not save the daemon's prompt to the session's file"
                );
            }
        }
        let (status, said, left_plan_for) = ended?;
        // The agent left plan mode as the person approved: so do its later
        // turns, and the session's clients see it.
        if let Some(mode) = left_plan_for {
            if let Err(error) = self.set_permission_mode(mode) {
                tracing::warn!(
                    session = %self.id,
                    error = format!("{error:#}"),
                    "could not keep the mode an approved plan moved the agent to"
                );
            }
            view.session.update_options(self.options());
        }
        if let Some(agent_session) = &status.runtime_session_id {
            self.agent_session = Some(agent_session.clone());
        }
        // Every reply the run gave, and every steer the agent took, in
        // order: a follow-up turn the run sent for background results adds
        // a reply after the first. The journal still holds them, which a
        // reopen shows.
        if let Err(error) = self.save_messages(said) {
            tracing::warn!(
                session = %self.id,
                error = format!("{error:#}"),
                "could not save the agent's replies to the session's file"
            );
        }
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
        Some(TitleJob::new(
            TitleRequest {
                config: (*config).clone(),
                config_path: session.settings.agent_path().to_path_buf(),
                cwd: self.workspace.clone(),
                added_dirs: self.added_dirs.clone(),
                environment: session.environment.clone(),
                session: self.id.clone(),
                input: crate::title::session_input(first),
            },
            self.file.id().to_owned(),
        ))
    }

    /// Readies the run of a turn whose prompt `save` says when to save and
    /// whose run sends `sent`: saves a person's prompt, notes the prompt the
    /// run has yet to send ([`UnsentPrompt`]), and writes the run's
    /// starting status. Nothing ran if it fails.
    fn prepare(&mut self, save: &PromptSave, sent: &CliPrompt) -> Result<(), wire::TurnError> {
        if let PromptSave::First(message) = save {
            self.save_messages(vec![message.clone()])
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

    /// Adds `messages` to the conversation, saved to the session's file;
    /// none saves nothing. A save the file did not take leaves them out of
    /// the history too, so the next save's revision still follows the
    /// file's.
    fn save_messages(&mut self, messages: Vec<Message>) -> anyhow::Result<()> {
        if messages.is_empty() {
            return Ok(());
        }
        let kept = self.history.len();
        self.history.extend(messages.iter().cloned());
        let saved = self
            .file
            .save_engine_history(&self.history, &messages, self.model.clone());
        if saved.is_err() {
            self.history.truncate(kept);
        }
        saved
    }

    /// Runs the agent once on `prompt`, which its journal records as
    /// `record` says, delivering `background` into the run, showing what it
    /// records and putting what it asks to the person who attends the
    /// session. Its starting status is written already (see
    /// [`Self::prepare`]).
    async fn run(
        &mut self,
        view: &mut DaemonView,
        prompt: CliPrompt,
        record: PromptRecord,
        background: Option<TurnBackground>,
        environment: Ambient,
        cancel: &CancellationToken,
    ) -> RunEnd {
        let output_file = self.artifacts.join(RESULT_FILE_NAME);
        // Each turn after the first continues the journal.
        let journal = match self.artifacts.join(ATTACHMENT_FILE_NAME).exists() {
            true => JournalStart::Continue,
            false => JournalStart::New,
        };
        let started = self.started();
        let (status_tx, status) = tokio::sync::watch::channel(started.clone());
        let cancellation = RunCancellation::new();
        let search_path = environment.path();
        let (news, mut heard) = mpsc::unbounded_channel();
        let observer: Box<dyn RunObserver> = Box::new(TurnObserver {
            news,
            mapped: ExternalEvents::default(),
            unsent: UnsentPrompt::in_folder(&self.artifacts),
            report: self.tools.as_ref().and_then(ServedTools::report).cloned(),
        });
        let inputs = CliRunInputs {
            prompt,
            output_file,
            cwd: self.workspace.clone(),
            cancellation: cancellation.clone(),
            status_tx: Some(status_tx),
            started_status: Some(started),
            environment,
        };
        let resume = self.agent_session.clone();
        // Only the run that starts the agent's conversation gets it.
        let handoff_summary = self.handoff_summary.clone().filter(|_| resume.is_none());
        let (person, mut heard_by_person) = match self.agent.attendance() {
            Attendance::Attended => {
                let (person, heard) = Person::channel();
                (Some(person), Some(heard))
            }
            Attendance::Unattended => (None, None),
        };
        let mut asks = TurnAsks::new(
            self.agent.agent().artifact_identity().runtime.as_str(),
            Arc::clone(&view.session.model_slot),
        );
        // What the served tools' background work left, and leaves while the
        // turn runs, reaches the agent.
        let (delivery, mailbox) = background.unzip();
        // A person's steer reaches the run through the same inbox.
        let mailbox = mailbox.unwrap_or_else(acp_background::TurnMailbox::steers_only);
        view.session.acp_steers.open(mailbox.messages());
        let guide = match &self.tools {
            Some(tools) => Some(tools.guide().await),
            None => None,
        };
        let mode = self.agent.permission_mode();
        let runtime_children = children::for_turn(self, mode);
        let mut served = match &mut self.tools {
            Some(tools) => Some(tools.turn(mode, search_path).await),
            None => None,
        };
        let agent_tools = served.as_ref().map(TurnTools::agent_tools);
        let mut left_plan_for = None;
        let agent = &self.agent;
        let artifacts = &self.artifacts;
        let added_dirs = self.added_dirs.as_slice().to_vec();
        let allowed = &mut self.allowed;
        let run = async move {
            let mut launch = agent.launch(inputs);
            let overrides = launch.overrides_mut();
            overrides.observer = Some(observer);
            overrides.resume = resume;
            overrides.added_dirs = added_dirs;
            overrides.journal = journal;
            overrides.prompt_record = record;
            overrides.person = person;
            overrides.agent_tools = agent_tools;
            overrides.runtime_children = runtime_children;
            overrides.background_work = crate::cli_runtime::BackgroundWork::Leave;
            // Only an agent of rho's has instructions that may name files.
            overrides.reread_after_compaction =
                agent.runtime().session_agent() != Some(agent.agent().id().as_str());
            let unkept = acp_instructions::instruct(&mut launch, artifacts, guide.as_ref());
            if let Some(summary) = handoff_summary {
                launch.overrides_mut().append_preamble(summary);
            }
            mailbox.install(&mut launch);
            launch.run().await.map(|()| unkept)
        };
        let run = acp_background::alongside(delivery, run);
        tokio::pin!(run);
        let mut of_run = Told::default();
        let mut cancelled = false;
        let ran = loop {
            tokio::select! {
                biased;
                () = cancel.cancelled(), if !cancelled => {
                    cancelled = true;
                    cancellation.cancel();
                }
                // Before asks: an ask names a tool call the run showed.
                Some(news) = heard.recv() => of_run.show(view, news),
                Some(told) = async { heard_by_person.as_mut()?.recv().await } => match told {
                    Heard::Asked(asked) => asks.put(&view.session, asked, allowed),
                    Heard::LeftPlan(mode) => left_plan_for = Some(mode),
                },
                Some(asked) = async { served.as_mut()?.next().await } => {
                    asks.put_served(&view.session, asked);
                }
                Some(answer) = asks.answer(&view.session) => {
                    // The calls of rho's tools the agent makes once it
                    // leaves plan mode run in the mode it leaves for.
                    if let Some(plan) = asks.answered(answer, allowed) {
                        if let Some(served) = served.as_mut() {
                            served.leave_plan(plan.mode()).await;
                        }
                        asks.tell(plan);
                    }
                }
                ran = &mut run => break ran,
            }
        };
        let (ran, held) = ran;
        // Answers that still wait for the turn's slot reach nobody.
        drop(asks);
        view.session.acp_steers.close();
        drop(served);
        if let Some(tools) = &mut self.tools {
            tools.keep_notices(held);
        }
        // What the run recorded as it ended, and a plan exit it told the
        // person of as it did; an ask still unread asks nobody now.
        while let Ok(news) = heard.try_recv() {
            of_run.show(view, news);
        }
        while let Some(Ok(told)) = heard_by_person.as_mut().map(|heard| heard.try_recv()) {
            match told {
                Heard::LeftPlan(mode) => left_plan_for = Some(mode),
                Heard::Asked(_) => {}
            }
        }
        let Told { said, prompted } = of_run;
        let ended = ran
            .map_err(|error| failed(format!("{error:#}")))
            .map(|unkept| {
                let status = status.borrow().clone();
                if let (RunState::Ok, Some(unkept)) = (&status.state, unkept) {
                    unkept.keep();
                }
                (status, said, left_plan_for)
            });
        RunEnd { prompted, ended }
    }
}

/// A turn's prompt: when the session's file saves it as the turn's user
/// message, what the agent is sent, and what the run's journal, which
/// clients see live and as it replays, records for it.
struct TurnPrompt {
    save: PromptSave,
    sent: CliPrompt,
    record: PromptRecord,
}

/// When the session's file saves a turn's prompt as its user message.
enum PromptSave {
    /// Before the run, whatever the run does: a person's prompt.
    First(Message),
    /// Once the run sent it: the daemon's own, which a run that never sent
    /// it, putting back what it carried, leaves unsaid.
    OnceSent(Message),
    /// Never: the file saved it with the turn a restart cut short before
    /// that turn's run sent it, which this turn resends (see `unsent`).
    Saved,
}

/// How a turn's run went.
struct RunEnd {
    /// Whether the run sent the agent its prompt.
    prompted: bool,
    /// Its final status, what was said in it after its prompt (its replies,
    /// one for each of its turns that gave one, and the steers the agent
    /// took), and the mode a plan the person approved moved it to; or why
    /// it failed to run.
    ended: Result<(RunStatus, Vec<Message>, Option<PermissionMode>), wire::TurnError>,
}

/// The user message a steer the agent took saves as, if `event` shows one:
/// its text and images, the only blocks a steer's content holds.
fn steered(event: &wire::SessionEvent) -> Option<Message> {
    let wire::SessionEvent::UserMessage {
        content,
        steer: Some(_),
        ..
    } = event
    else {
        return None;
    };
    let blocks: Vec<ContentBlock> = content
        .iter()
        .filter_map(|block| match block {
            wire::ContentBlock::Text { text } => Some(ContentBlock::Text(text.clone())),
            wire::ContentBlock::Image { mime_type, data } => {
                Some(ContentBlock::Image(ImageContent {
                    mime_type: mime_type.clone(),
                    data: data.clone(),
                }))
            }
            _ => None,
        })
        .collect();
    Some(Message::User(blocks.into()))
}

/// What a turn's run tells the turn as it records it.
enum TurnNews {
    Shown(Vec<wire::SessionEvent>),
    /// The run is about to send its prompt.
    Prompted,
    Replied(String),
}

/// What the turn heard of its run: what was said after its prompt, the
/// run's replies and the steers the agent took, in order, and whether it
/// sent its prompt.
#[derive(Default)]
struct Told {
    said: Vec<Message>,
    prompted: bool,
}

impl Told {
    /// Shows `news` to the turn's clients through `view`, noting each reply,
    /// each steer, and the prompt's going out.
    fn show(&mut self, view: &mut DaemonView, news: TurnNews) {
        match news {
            TurnNews::Shown(events) => {
                self.said.extend(events.iter().filter_map(steered));
                let prompt = events
                    .iter()
                    .any(|event| matches!(event, wire::SessionEvent::UserMessage { .. }));
                view.inserted(&events);
                view.session.feed.publish(events);
                // The run recorded its prompt: the turn began.
                if prompt {
                    view.began();
                }
            }
            TurnNews::Prompted => {
                self.prompted = true;
                // The run has met its adapter: its clients learn what it
                // takes, images and steers, for this turn already.
                view.session.engine();
                // A prompt the journal hides begins its turn as it goes out.
                view.began();
            }
            TurnNews::Replied(text) => self.said.push(Message::assistant_text(text)),
        }
    }
}

/// Hears one turn's run, on the run's own task, and tells the turn.
struct TurnObserver {
    news: mpsc::UnboundedSender<TurnNews>,
    mapped: ExternalEvents,
    /// Cleared as the run sends its prompt, on the run's task, so a daemon
    /// stopped right after still finds it cleared.
    unsent: UnsentPrompt,
    /// Where the turn makes its reports (see `app::starter_report`).
    report: Option<StarterReport>,
}

impl RunObserver for TurnObserver {
    fn recorded(&mut self, event: &AttachmentEvent) {
        let events = self.mapped.map(event);
        if !events.is_empty() {
            // The turn went away: nobody shows the run any more.
            let _ = self.news.send(TurnNews::Shown(events));
        }
    }

    fn prompting(&mut self) {
        self.unsent.sent();
        let _ = self.news.send(TurnNews::Prompted);
    }

    fn replied(&mut self, reply: &str) {
        if let Some(report) = &self.report {
            report.replied(reply);
        }
        let _ = self.news.send(TurnNews::Replied(reply.to_owned()));
    }

    fn ended(&mut self, reply: Option<&str>) {
        if let Some(reply) = reply {
            let _ = self.news.send(TurnNews::Replied(reply.to_owned()));
        }
    }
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

/// The model the session's file records its turns on.
fn model_of(agent: &ExternalAgent) -> ModelIdentity {
    let identity = agent.agent().artifact_identity();
    ModelIdentity::new(
        identity.provider.clone(),
        identity.runtime.as_str(),
        runtime_model(identity.model.as_deref()),
    )
}
