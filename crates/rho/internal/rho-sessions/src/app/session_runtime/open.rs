//! Opening a session's runtime: a new session, a fork of a saved one, or a
//! saved one reopened.
//!
//! A new session writes no file until its first save (see `persist.rs`), so
//! a session nobody prompts leaves none. A reopened session runs as the
//! agent it was saved as, and its host may show its saved conversation to
//! its client before the first prompt. A workflow node's session is found
//! by [`NodeSession::find`] instead, which holds it to the node's agent, and
//! a finished subagent's by [`subagent_session`], which holds it to the
//! subagent's.

use std::path::Path;

use anyhow::Context as _;
use rho_sdk::{
    model::{ContentBlock, Message},
    SessionId, SessionOptions,
};

use super::{
    agent::loaded_agent,
    build::{bind_mcp_sources, build_session, session_config},
    credentials::SessionCredentials,
    ran_on, saved_model, OpenedSession, SessionBuild, SessionRuntime, SessionStorage, SessionTools,
};
use crate::{
    added_dirs::AddedDirs,
    agent::AgentCatalog,
    app::{agent_binding::BoundAgent, tools_prompt::ModelSettles},
    config::mcp::McpConfig,
    config::Config,
    credential_store::AppCredentialStore,
    session::{
        tree::{DisplayRowOrigin, DisplayRows, MessageKey},
        Session as StoredSession, SessionOrigin, SessionPersistence, SessionProvenance,
        SessionTarget,
    },
};
use rho_other_agents::permission::PermissionMode;

/// Where and how a host opens one session.
pub struct SessionOpening<'a> {
    /// How every build of the session is made.
    pub build: SessionBuild,
    /// The process config, before the host's MCP servers.
    pub process_config: &'a Config,
    /// The host's own MCP servers, overlaid on the process config whenever
    /// the session is built.
    pub host_mcp: McpConfig,
    /// The session's workspace.
    pub cwd: &'a Path,
    /// Launch `--add-dir` values plus the host's own roots.
    pub added_dirs: AddedDirs,
}

/// When the model of a session that restores `source`'s settings settles,
/// opened under `config`: at once when that is the model it restores.
fn restored_model_settles(source: &StoredSession, config: &Config) -> ModelSettles {
    let opens_on = config.conversation_model.as_ref();
    match (saved_model(source), opens_on) {
        (Some(saved), Some(opens_on))
            if (&saved.provider, &saved.model) != (&opens_on.provider, &opens_on.model) =>
        {
            ModelSettles::AfterOpen
        }
        _ => ModelSettles::AtOpen,
    }
}

/// What a workflow node's attempt finds under the session id it recorded.
pub enum NodeSession {
    /// Nothing is saved under the id: the attempt's agent never prompted.
    Unsaved,
    /// The saved session, whose conversation the attempt continues.
    Saved(StoredSession),
    /// The saved session ends in the agent's final reply, with this text:
    /// the process that ran the attempt died before it reported the reply.
    Answered(String),
}

impl NodeSession {
    /// Finds the session saved under exactly `id` in `cwd`'s workspace for a
    /// node bound to `agent`. The plan froze the node's agent, so the session
    /// must be `agent`'s root session, by id and fingerprint; any other fails
    /// rather than run as an agent the plan did not approve.
    pub(crate) fn find(cwd: &Path, id: &SessionId, agent: &BoundAgent) -> anyhow::Result<Self> {
        let Some((stored, history)) = StoredSession::open_exact_in_workspace(cwd, id.as_str())?
        else {
            return Ok(Self::Unsaved);
        };
        anyhow::ensure!(
            is_root_session_of(&stored, agent)?,
            "session '{id}' is not a session of workflow agent '{}' as the plan froze it; refusing to continue the node in it",
            agent.id(),
        );
        Ok(match final_reply(&history) {
            Some(reply) => Self::Answered(reply),
            None => Self::Saved(stored),
        })
    }
}

/// Whether `stored` is `agent`'s root session, saved as `agent` exactly as
/// it is bound, by id and fingerprint, which opens as that launch agent.
fn is_root_session_of(stored: &StoredSession, agent: &BoundAgent) -> anyhow::Result<bool> {
    Ok(
        match (
            stored.delegated_agent_id()?,
            stored.stored_agent_identity()?,
        ) {
            (None, Some(saved)) => {
                saved.id == agent.id().as_str()
                    && saved.fingerprint == agent.fingerprint().to_string()
            }
            (Some(_), _) | (None, None) => false,
        },
    )
}

/// The session a finished subagent run saved under `id` in `cwd`'s
/// workspace, for a follow-up of that run to continue: it must be a
/// subagent's session and `agent`'s root session (see
/// [`is_root_session_of`]).
pub fn subagent_session(
    cwd: &Path,
    id: &SessionId,
    agent: &BoundAgent,
) -> anyhow::Result<StoredSession> {
    // A person's turns in it, in the daemon, hold it alone (see the lease).
    let opened = StoredSession::open_exact_in_workspace(cwd, id.as_str())
        .with_context(|| format!("could not reopen subagent session '{id}' to follow it up"))?;
    let Some((stored, _history)) = opened else {
        anyhow::bail!("subagent session '{id}' is no longer saved");
    };
    anyhow::ensure!(
        stored.origin()? == Some(SessionOrigin::Subagent) && is_root_session_of(&stored, agent)?,
        "session '{id}' is not a session of subagent '{}' as it was launched; refusing to follow it up",
        agent.id(),
    );
    Ok(stored)
}

/// The text of the agent's final reply when `history` ends in one: a
/// completed assistant message that calls no tools.
fn final_reply(history: &[Message]) -> Option<String> {
    let mut reply = String::new();
    for block in history.last()?.completed_assistant_content()? {
        match block {
            ContentBlock::Text(text) => reply.push_str(text),
            ContentBlock::Image(_) => {}
            ContentBlock::ToolCall(_) => return None,
        }
    }
    Some(reply)
}

/// A saved session's conversation, which its host may show its client,
/// such as when it reopens the session.
pub struct SavedHistory<'a> {
    stored: &'a StoredSession,
    cwd: &'a Path,
    tools: SessionTools<'a>,
}

impl<'a> SavedHistory<'a> {
    /// The rows a transcript shows, along the session's active branch.
    pub fn display_rows(&self) -> anyhow::Result<Vec<crate::session::tree::ProjectedMessage>> {
        self.stored.active_display_history()
    }

    /// After a failed open, the suffix can be the whole branch. Read it before
    /// touching live surfaces: another read error must not discard queued actions.
    pub fn replay_suffix(&self, after: Option<&DisplayRowOrigin>) -> anyhow::Result<DisplayRows> {
        crate::session::TreeReader::of(self.stored).feed_rows(after)
    }

    pub fn replay_groups(
        &self,
    ) -> anyhow::Result<impl Iterator<Item = anyhow::Result<DisplayRows>>> {
        Ok(crate::session::TreeReader::of(self.stored)
            .feed_plan(/*after*/ None)?
            .unwrap_or_default()
            .groups())
    }

    /// The key of every keyed row the session saved, on every branch.
    pub fn message_keys(&self) -> anyhow::Result<Vec<MessageKey>> {
        self.stored.saved_message_keys()
    }

    /// The workspace the session was opened in, which the rows' paths are
    /// shown relative to.
    pub fn cwd(&self) -> &'a Path {
        self.cwd
    }

    /// The session's tools, which describe the calls the rows show.
    pub fn tools(&self) -> SessionTools<'a> {
        self.tools
    }
}

impl SessionRuntime {
    /// Opens a new session `id` as the build's launch agent, which session
    /// `started_by` started through session control, if one did. Its file
    /// is created by its first save, unless `persistence` says it is never
    /// written, and records `started_by` (see
    /// `SessionProvenance::started_by`). `model_settles` says whether the
    /// host may switch its model before its first turn.
    pub async fn open_new(
        opening: SessionOpening<'_>,
        id: SessionId,
        persistence: SessionPersistence,
        started_by: Option<SessionId>,
        model_settles: ModelSettles,
    ) -> anyhow::Result<Self> {
        if matches!(opening.build.run.role, super::SessionRole::Daemon)
            && opening.process_config.permission_mode == PermissionMode::Auto
        {
            super::approval_policy::require_classifier_model(opening.process_config)?;
        }
        let provenance = SessionProvenance {
            started_by: started_by.map(|session| session.to_string()),
            ..opening.build.run.role.provenance()
        };
        Self::open_fresh(
            opening,
            id.clone(),
            persistence,
            provenance,
            model_settles,
            |_| Ok(session_options_for_id(id)),
        )
        .await
    }

    /// Opens new session `id` as a fork of `parent`, as the build's launch
    /// agent, which the host bound as the agent `parent` was saved as: with
    /// `parent`'s conversation as last saved, its prompt cache key, and the
    /// settings its file keeps, what the sessions it starts open with
    /// included. `parent` may still be working in the same
    /// workspace, so the fork then opens supervised, or stays in plan mode,
    /// which edits nothing either and keeps `parent`'s tools. It keeps its
    /// settings with its own file, so a reopen keeps that mode. That file is
    /// created by its first save, unless `persistence` says it is never
    /// written, and records `parent` as the session that started it.
    pub async fn open_fork(
        opening: SessionOpening<'_>,
        id: SessionId,
        parent: &StoredSession,
        persistence: SessionPersistence,
    ) -> anyhow::Result<Self> {
        require_rho_turns(parent)?;
        let mut process_config = opening.process_config.clone();
        ran_on::keep(
            &mut process_config,
            parent,
            opening.build.host.environment.credentials(),
        )
        .await?;
        let process_config = &process_config;
        let opening = SessionOpening {
            process_config,
            ..opening
        };
        let provenance = SessionProvenance {
            origin: SessionOrigin::Fork,
            parent: Some(SessionTarget::new(parent.id(), parent.cwd())),
            started_by: None,
        };
        let mut runtime = Self::open_fresh(
            opening,
            id.clone(),
            persistence,
            provenance,
            restored_model_settles(parent, process_config),
            |provider| {
                let key = prompt_cache_key(parent.id());
                let conversation = parent.snapshot_for_fork(provider.identity(), key, id)?;
                Ok(SessionOptions::from_snapshot(conversation))
            },
        )
        .await?;
        runtime.built.tools.inherit_seen_files(parent);
        let restored = Box::pin(runtime.restore_settings_of(parent, process_config)).await;
        let mut runtime = runtime.settled_on_its_model(restored).await?;
        if runtime.permission_mode() != PermissionMode::Plan {
            runtime
                .set_permission_mode(PermissionMode::Supervised, process_config)
                .await
                .map_err(|error| anyhow::anyhow!("could not open the fork supervised: {error}"))?;
        }
        runtime.keep_settings()?;
        Ok(runtime)
    }

    /// Opens new session `id` as the build's launch agent, recording
    /// `provenance`, with the options `session_options` gives for its
    /// provider: the body of [`Self::open_new`] and [`Self::open_fork`].
    async fn open_fresh(
        opening: SessionOpening<'_>,
        id: SessionId,
        persistence: SessionPersistence,
        provenance: SessionProvenance,
        model_settles: ModelSettles,
        session_options: impl FnOnce(
            std::sync::Arc<dyn rho_sdk::provider::ModelProvider>,
        ) -> anyhow::Result<SessionOptions>,
    ) -> anyhow::Result<Self> {
        let SessionOpening {
            build,
            process_config,
            host_mcp,
            cwd,
            added_dirs,
        } = opening;
        let config = session_config(process_config, &host_mcp);
        let agent = build.launch.agent.clone();
        let read = AppCredentialStore::generation();
        let (built, permission) = build_session(
            &build,
            &agent,
            &config,
            cwd,
            &added_dirs,
            model_settles,
            session_options,
        )
        .await?;
        bind_mcp_sources(&built, &build, &host_mcp, cwd);
        let credentials = SessionCredentials::opened(read, built.provider_credentials);
        let storage = match persistence {
            SessionPersistence::Saved => SessionStorage::deferred(
                cwd.to_path_buf(),
                id.to_string(),
                agent.saved(),
                provenance,
            ),
            SessionPersistence::Ephemeral => SessionStorage::ephemeral(cwd.to_path_buf()),
        };
        let chosen = config.require_conversation_model()?;
        let (auth, auth_origin) = (chosen.auth.clone(), chosen.auth_origin);
        Ok(Self::new(OpenedSession {
            build,
            built,
            storage,
            agent,
            auth,
            auth_origin,
            host_mcp,
            added_dirs,
            permission,
            credentials,
            providers: config.providers,
        }))
    }

    /// Opens `stored` as the agent it was saved as and keeping the origin its
    /// file records, with the settings its file keeps (see
    /// [`Self::restore_settings`]). Its host may then show its
    /// [`Self::saved_history`].
    pub async fn open_saved(
        opening: SessionOpening<'_>,
        stored: StoredSession,
    ) -> anyhow::Result<Self> {
        require_rho_turns(&stored)?;
        let SessionOpening {
            build,
            process_config,
            host_mcp,
            cwd,
            added_dirs,
        } = opening;
        let (agent, mut config) = loaded_agent(
            &build.launch.agent,
            &stored,
            session_config(process_config, &host_mcp),
            || {
                Ok(AgentCatalog::discover(
                    cwd,
                    build.host.environment.project_trust(),
                )?)
            },
            build.host.environment.credentials().as_ref(),
        )?;
        ran_on::keep(&mut config, &stored, build.host.environment.credentials()).await?;
        let read = AppCredentialStore::generation();
        let (built, permission) = build_session(
            &build,
            &agent,
            &config,
            cwd,
            &added_dirs,
            restored_model_settles(&stored, &config),
            |provider| {
                let snapshot = stored
                    .snapshot_for_resume(provider.identity(), prompt_cache_key(stored.id()))?;
                Ok(SessionOptions::from_snapshot(snapshot))
            },
        )
        .await?;
        bind_mcp_sources(&built, &build, &host_mcp, cwd);
        let credentials = SessionCredentials::opened(read, built.provider_credentials);
        let saved = built.session.snapshot();
        let chosen = config.require_conversation_model()?;
        let (auth, auth_origin) = (chosen.auth.clone(), chosen.auth_origin);
        let mut runtime = Self::new(OpenedSession {
            build,
            built,
            storage: SessionStorage::saved(stored),
            agent,
            // The restored child may use a different auth family than
            // the process.
            auth,
            auth_origin,
            host_mcp,
            added_dirs,
            permission,
            credentials,
            providers: config.providers,
        });
        // In every host, since every host's saves keep a record once the
        // file has one: a host that skipped this would overwrite it with
        // the config's settings.
        let restored = Box::pin(runtime.restore_settings(process_config)).await;
        let mut runtime = runtime.settled_on_its_model(restored).await?;
        // Compared on the model it settled on, not the config's it opened on.
        if runtime.built.prompt_template.is_some() {
            runtime.notice_with_next_turn(crate::app::model_prompt_metadata::change_notice(
                &saved,
                runtime.built.prompt.loaded.as_ref(),
            ));
        }
        Ok(runtime)
    }

    /// Why the session can't run on its model: that model's prompt file is
    /// broken. Only a session opened with [`ModelSettles::AfterOpen`] can
    /// have such a problem, until its host switches it to another model.
    pub fn check_model_prompt(&self) -> anyhow::Result<()> {
        match &self.built.prompt.refused {
            Some(problem) => Err(problem.clone().into()),
            None => Ok(()),
        }
    }

    /// The opened session, once it has `restored` the settings its file
    /// keeps, or, shut down, why it can't run: the prompt file of the model
    /// it runs on, or was to be restored to, is broken.
    async fn settled_on_its_model(self, restored: anyhow::Result<()>) -> anyhow::Result<Self> {
        match restored.and_then(|()| self.check_model_prompt()) {
            Ok(()) => Ok(self),
            Err(error) => {
                self.shutdown().await;
                Err(error)
            }
        }
    }

    /// The session's saved conversation, or `None` while nothing is saved:
    /// a new session before its first save.
    pub fn saved_history(&self) -> Option<SavedHistory<'_>> {
        Some(SavedHistory {
            stored: self.storage.file()?,
            cwd: &self.permission.workspace_root,
            tools: self.tools(),
        })
    }

    /// Whether the session's history holds a conversation. The SDK stores
    /// its initial system prompt and context in history; those alone are
    /// not one. A session opened new holds none, nor does one reopened from
    /// a file whose first prompt an older rho saved only as shown.
    pub(crate) fn has_conversation(&self) -> bool {
        self.built
            .session
            .history()
            .iter()
            .any(|message| match message {
                Message::System(_) | Message::ModelContext(_) | Message::ReasoningShift(_) => false,
                Message::User(_)
                | Message::Assistant(_)
                | Message::EnrichedAssistant(_)
                | Message::AbortedAssistant(_)
                | Message::ToolResult(_)
                | Message::CompactionSummary(_)
                | Message::BoundaryInput(_) => true,
            })
    }
}

pub(super) fn prompt_cache_key(id: &str) -> String {
    rho_providers::providers::openai::prompt_cache_key_from_session_id(id)
        .unwrap_or_else(|| format!("rho:{id}"))
}

/// New session options with a stable prompt-cache key derived from the id.
pub(super) fn session_options_for_id(id: SessionId) -> SessionOptions {
    let key = prompt_cache_key(id.as_str());
    SessionOptions::new().id(id).prompt_cache_key(key)
}

/// Refuses to run on Rho's loop the turns of `stored`, a saved session,
/// when the latest handoff on its active branch moved them to another
/// runtime: they run where that handoff moved them, never back on Rho
/// from what the header names.
fn require_rho_turns(stored: &StoredSession) -> anyhow::Result<()> {
    let runtime = match stored.handed_off_runtime()? {
        None | Some(rho_protocol::AgentRuntime::Rho) => return Ok(()),
        Some(runtime) => rho_other_agents::agent_runtime::AgentRuntime::try_from(runtime),
    };
    match runtime {
        Ok(runtime) => anyhow::bail!(
            "session {} was handed off to {}, which this rho does not run it on",
            stored.id(),
            runtime.display_name()
        ),
        Err(_) => anyhow::bail!(
            "session {} was handed off to a runtime this rho does not know",
            stored.id()
        ),
    }
}
