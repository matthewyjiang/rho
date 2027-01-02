//! `rho/session/configure`: one change to a session, applied between its
//! turns: a setting, through the session runtime's settings cores, the same
//! ACP's `session/set_mode` and `session/set_config_option` and the TUI's
//! controls use (#1670, #1667), or context added for the model's next turn.
//!
//! A change sent while a turn is under way, waiting for input included,
//! waits for the turn to end, then applies and answers, as the TUI and ACP
//! queue settings behind a turn (#1685). While messages wait too, a
//! setting outlives the daemon with them (see `queue/settings.rs`). A change and a prompt's turn each
//! join the queue on the session's runtime under the turn lock, so they
//! take it in the order they started under that lock. The daemon's stop
//! answers a change still queued `DaemonStopping`. A change applies even
//! when its client disconnects meanwhile: the protocol server runs every
//! request it read to completion.
//!
//! A permission mode change still waiting when an approved plan switches
//! the mode is dropped: the approval, at the end of the turn the change was
//! sent during, sets the mode the session ends in.
//!
//! `rho/session/rewind` takes the same queue, through [`Sessions::apply_change`],
//! so a rewind keeps that order too and answers with what it did.
//!
//! Only a loaded session takes a change: a client attaches first, which
//! loads it. Except for persistent reasoning, a setting stays with the file, so a
//! session the daemon unloads while idle reopens with it.
//!
//! Changes for future children bypass the turn queue (see `choices.rs`).

use std::{path::PathBuf, sync::Arc};

#[path = "configure_agent.rs"]
mod agent;
use agent::{agent_change, naming};

use rho_protocol::{
    self as wire, ErrorCode, RpcError, SessionConfigureParams, SessionConfigureResponse,
};
use rho_providers::{credentials::CredentialStore, model::catalog::ModelSelection};
use rho_sdk::{model::Message, ReasoningLevel};

use super::engine::Engine;
use super::{
    make_way::MakesWay,
    options::available_auths,
    queue::{self, SettingWaits},
    queued::Queued,
    reopen::parse_session,
    stopping, Held, LoadedSession, Sessions, TurnSlot,
};
use crate::app::daemon_host::runtimes;
use rho_other_agents::{
    agent_runtime::AgentRuntime, permission::PermissionMode, runtime_options::RuntimeOptions,
};
use rho_sessions::{
    app::{
        session_options::{reasoning_from_wire, resolve_model, AuthPick},
        session_runtime::{
            AddDirError, CurrentModel, RewoundConversation, SelectNodeError, SessionRuntime,
            SettingChangeError, StartedModel,
        },
        workspace_rewind::rewind_audit_text,
    },
    config::{AuthOrigin, Config},
    session::tree::NodeId,
};

/// A change this daemon knows how to apply.
enum Change {
    Model {
        model: wire::ModelRef,
        auth: Option<String>,
        setup: bool,
    },
    Reasoning(ReasoningLevel),
    FastMode {
        enabled: bool,
    },
    PersistentReasoning {
        enabled: bool,
    },
    PermissionMode(PermissionMode),
    Context {
        text: String,
        display: String,
    },
    AgentCatalog,
    AddDirectory(PathBuf),
    RemoveDirectory(PathBuf),
    ModelCatalog,
    SelectNode(NodeId),
    RewindWorkspace {
        checkpoint: NodeId,
        /// The node the requester's preview was planned at, which the
        /// conversation must still be at.
        // NEXT_MAJOR(rho-protocol): make tip required once SessionChange::RewindWorkspace is removed.
        tip: Option<NodeId>,
    },
    /// The options the runtime's agent opens the session with, every one.
    RuntimeOptions(RuntimeOptions),
}

impl Sessions {
    /// Applies `params`' change to its loaded session, once the turn under
    /// way and the changes queued before it are done, and answers with the
    /// session's options.
    pub(in crate::app::daemon_host) async fn configure(
        &self,
        params: SessionConfigureParams,
    ) -> Result<SessionConfigureResponse, RpcError> {
        let setting = queue::setting(&params.change);
        if let Err(stopping) = self.refuse_when_stopping() {
            if let Some(setting) = &setting {
                self.leave_setting(&parse_session(&params.session)?, setting);
            }
            return Err(stopping);
        }
        if params.change.for_started_sessions() {
            return self.configure_children(params).await;
        }
        let waits = match setting {
            Some(setting) => {
                let id = parse_session(&params.session)?;
                Some(SettingWaits::of(self, id, setting))
            }
            None => None,
        };
        let applied = self.apply_wire_change(params, waits.as_ref()).await;
        if let Some(waits) = waits {
            waits.ended(applied.as_ref().err());
        }
        applied.map(|(options, _)| SessionConfigureResponse { options })
    }

    async fn apply_wire_change(
        &self,
        params: SessionConfigureParams,
        setting: Option<&SettingWaits<'_>>,
    ) -> Result<Changed, RpcError> {
        // A model change that waits on a `/compact`, which the turn under
        // way or last done must be.
        let after_compaction = matches!(
            params.change,
            wire::SessionChange::ModelAfterCompaction { .. }
        );
        let change = Change::parse(params.change)?;
        if let Change::AddDirectory(dir) = &change {
            self.keep_added_dirs(std::slice::from_ref(dir));
        }
        self.apply_change(&params.session, change, after_compaction, setting)
            .await
    }

    /// Rewinds `params`' loaded session's workspace as its preview showed,
    /// held to the preview's tip, once the turn under way and the changes
    /// queued before it are done, as a change is (`rho/session/rewind`).
    pub(in crate::app::daemon_host) async fn rewind(
        &self,
        params: wire::SessionRewindParams,
    ) -> Result<wire::SessionRewindResponse, RpcError> {
        self.refuse_when_stopping()?;
        let change = Change::RewindWorkspace {
            checkpoint: super::tree::node_from_wire(&params.checkpoint)?,
            tip: Some(super::tree::node_from_wire(&params.tip)?),
        };
        match self
            .apply_change(
                &params.session,
                change,
                /*after_compaction*/ false,
                /*setting*/ None,
            )
            .await?
        {
            (_, Some(rewound)) => Ok(rewound),
            // Only a mode change or one after a compaction is superseded.
            (_, None) => Err(RpcError::new(
                ErrorCode::InternalError,
                "the rewind was applied but said nothing",
            )),
        }
    }

    /// Tells every loaded session that delegates to read the agent
    /// definitions again, as `SessionChange::AgentCatalog` does, after a
    /// `rho/agents/file/*` change: each once its turn under way is done, so
    /// a busy session never holds up the request. A session whose model
    /// already knows the agents it would read records nothing.
    pub(in crate::app::daemon_host) fn agent_catalog_changed(self: &Arc<Self>) {
        let ids: Vec<wire::SessionId> = self
            .loaded()
            .iter()
            .filter(|(_, session)| session.require(wire::SessionCapability::Delegation).is_ok())
            .map(|(id, _)| crate::app::daemon_host::wire::session_to_wire(id.clone()))
            .collect();
        for id in ids {
            let sessions = Arc::clone(self);
            tokio::spawn(async move {
                if let Err(error) = sessions
                    .apply_change(
                        &id,
                        Change::AgentCatalog,
                        /*after_compaction*/ false,
                        /*setting*/ None,
                    )
                    .await
                {
                    tracing::debug!(target: "rho_coding_agent::app::daemon_host::sessions::configure", %error, session = %id.as_str(), "could not tell the session about the agent change");
                }
            });
        }
    }

    /// Applies `change` to session `id`, once the turn under way and the
    /// changes queued before it are done, and answers with the session's
    /// options and, for a rewind, what it did. A `setting` waits with the
    /// session's queue from here on, until it ended.
    async fn apply_change(
        &self,
        id: &wire::SessionId,
        change: Change,
        after_compaction: bool,
        setting: Option<&SettingWaits<'_>>,
    ) -> Result<Changed, RpcError> {
        let not_loaded = || {
            RpcError::new(
                ErrorCode::SessionNotLoaded,
                "the daemon has not loaded the session; attach to it first",
            )
        };
        let session = self.loaded_session(id).await?.ok_or_else(not_loaded)?;
        // Refused here, typed, rather than behind the turn under way. A
        // change after a `/compact` belongs to rho's compaction too.
        if after_compaction {
            session.require(wire::SessionCapability::Compact)?;
        }
        change.refuse_unable(&session)?;
        // One after a `/compact` may never apply.
        if let (false, Some(model)) = (after_compaction, change.switch(session.runtime)) {
            self.can_ever_switch(&session, runtimes::model_runtime(model))?;
        }
        #[cfg(test)]
        drop(self.hold_changes.read().await);
        let counted = {
            // `None` once the idle unload took the session after the lookup.
            let mut turn = session.enter().ok_or_else(not_loaded)?;
            if let Some(setting) = setting {
                setting.join(&session.queue)?;
            }
            Counted::under(&session, &mut turn, change, after_compaction)
        };
        super::line::took_place(id);
        self.apply_counted(&session, counted?).await
    }

    /// Applies `counted`'s change to `session`, once what queued before it
    /// is done.
    pub(super) async fn apply_counted(
        &self,
        session: &Arc<LoadedSession>,
        counted: Counted,
    ) -> Result<Changed, RpcError> {
        // Dropped after what the change holds, which the turn that goes on
        // needs.
        let mut makes_way = MakesWay::of(self, session);
        let Counted {
            change,
            switch,
            held,
            queued,
            at: counted,
        } = counted;
        // Behind the turn under way and the changes queued before this one.
        // The stop first: a turn that outlives the stop's drain must not
        // keep this request, and so the daemon, from exiting.
        // A change after a `/compact` needs that turn to compact, so it waits
        // the turn out.
        let hurries = switch.as_ref().filter(|_| !counted.after_compaction);
        let mut runtime = tokio::select! {
            biased;
            () = self.stopping.cancelled() => return Err(stopping()),
            runtime = queued.acquire() => runtime,
            refused = makes_way.ends_retry_waits(hurries) => return Err(refused),
        };
        // Answered for the reopened session, unless superseded, which the
        // session, still where it was, answers below.
        if let (Some(_), Change::Model { model, auth, .. }) = (&switch, &change) {
            if !counted.superseded(&session.turn(), &change) {
                return self
                    .switch_runtime(session, runtime, held, (model, auth.as_deref()))
                    .await
                    .map(|options| (options, None));
            }
        }
        // Only the daemon's stop takes the runtime of a session in use.
        let Some(runtime) = runtime.as_mut() else {
            return Err(stopping());
        };
        let runtime = match runtime {
            Engine::Rho(runtime) => runtime,
            Engine::Acp(turns) => {
                let changed = agent_change(session, turns, change).await;
                drop(held);
                return changed.map(|options| (options, None));
            }
        };
        // Read under the runtime's lock, which a credential write's refresh
        // waits for (see `Sessions::models_changed`): a refresh queued
        // before this ran first, and one queued after runs once this is
        // done, so the options this publishes are never older than one.
        let auths = available_auths(runtime.credentials()).await;
        let superseded = counted.superseded(&session.turn(), &change);
        let applied = if superseded {
            Ok(Applied::Superseded)
        } else {
            match change {
                Change::PermissionMode(mode) => session
                    .set_mode(runtime, mode)
                    .await
                    .map(|()| Applied::Setting { notice: None })
                    .map_err(setting_error),
                // Hands the conversation off when it is under way, so a
                // setup change sent late cannot skip the handoff either.
                Change::Model { model, auth, setup } => {
                    handoff::switch_model(
                        session,
                        runtime,
                        handoff::ModelChange {
                            model: &model,
                            auth: auth.as_deref(),
                            setup,
                        },
                        &session.config(),
                        &auths,
                    )
                    .await
                }
                _ => change.apply(runtime, &session.config(), &auths).await,
            }
        };
        let mut rewound = None;
        let applied = match applied {
            // The session keeps a setting with its file from its first
            // change on.
            Ok(Applied::Setting { notice }) => {
                session
                    .feed
                    .publish(notice.map(|text| wire::SessionEvent::Notice { text }));
                runtime.keep_settings().map_err(|error| {
                    RpcError::new(
                        ErrorCode::InternalError,
                        format!("could not save the session's settings: {error:#}"),
                    )
                })
            }
            // What it saved joins the transcript a reset replays; no turn's
            // end would move it there before the next prompt. The turn
            // before it stops replaying its end, as when a turn follows.
            Ok(Applied::Rows { notice }) => {
                // Told live first; a later reset replays the saved rows.
                session
                    .feed
                    .publish(notice.map(|text| wire::SessionEvent::Notice { text }));
                super::turn::save_transcript(session, runtime);
                Ok(())
            }
            // Every client replays the conversation as it now stands.
            Ok(Applied::Restarted) => {
                super::turn::restart_transcript(session, runtime).await;
                Ok(())
            }
            // A rewind that moved the conversation restarts the transcript
            // as a node selection does, before the notice, so the clients
            // it detached replay it; one that kept it saved rows, which
            // join the transcript after the notice is told live.
            Ok(Applied::Rewound {
                moved,
                notice,
                response,
            }) => {
                // Its files changed, wherever the conversation is.
                session.feed.outdate_suggestion();
                if moved {
                    super::turn::restart_transcript(session, runtime).await;
                }
                session
                    .feed
                    .publish(Some(wire::SessionEvent::Notice { text: notice }));
                if !moved {
                    super::turn::save_transcript(session, runtime);
                }
                rewound = Some(*response);
                Ok(())
            }
            Ok(Applied::SharedOptions) => {
                // Each session's, once its runtime is free; this one's
                // also follow below.
                self.models_changed().await;
                Ok(())
            }
            // Saved by the runtime, apart from the session's settings.
            Ok(Applied::Transient | Applied::Superseded) => Ok(()),
            Err(error) => Err(error),
        };
        // Even after a failure: a model switch can fail partway, after it
        // changed what the session reports.
        let options = session.refresh_options(runtime, &auths);
        drop(held);
        applied.map(|()| (options, rewound))
    }
}

/// What a change left: the session's options and, for a rewind, what it did.
type Changed = (wire::SessionOptions, Option<wire::SessionRewindResponse>);

/// A change with its place on its session's runtime, behind the turn under
/// way and the changes before it.
pub(super) struct Counted {
    change: Change,
    /// The model of another runtime it moves the session to, whose agent
    /// reopens it.
    switch: Option<wire::ModelRef>,
    held: Held,
    queued: Queued<Option<Engine>>,
    at: CountedAt,
}

impl Counted {
    /// `change`, one an earlier daemon left, on `session`, which nothing
    /// else reaches yet.
    pub(super) fn join(
        session: &Arc<LoadedSession>,
        change: wire::SessionChange,
    ) -> Result<Self, RpcError> {
        let change = Change::parse(change)?;
        change.refuse_unable(session)?;
        let mut turn = session.turn();
        Self::under(session, &mut turn, change, /*after_compaction*/ false)
    }

    /// Queued on the runtime under `turn`, the turn lock a prompt starts its
    /// turn under, as the change counts: a turn started before this runs
    /// first, even one not holding the runtime yet, and a prompt that sees
    /// the count starts a turn that queues behind it.
    fn under(
        session: &Arc<LoadedSession>,
        turn: &mut TurnSlot,
        change: Change,
        after_compaction: bool,
    ) -> Result<Self, RpcError> {
        let switch = change.switch(session.runtime).cloned();
        let held = match switch {
            Some(_) => Held::switch(session, turn)?,
            None => Held::change(session, turn)?,
        };
        Ok(Self {
            change,
            switch,
            held,
            queued: Queued::join(&session.engine),
            at: CountedAt::of(turn, after_compaction),
        })
    }
}

/// What a session's turn lock read as a change was counted on it, which
/// decides whether the change is dropped once its turn comes.
struct CountedAt {
    plan_switches: u64,
    prompt: u64,
    /// Whether the change follows a `/compact`.
    after_compaction: bool,
}

impl CountedAt {
    fn of(turn: &TurnSlot, after_compaction: bool) -> Self {
        Self {
            plan_switches: turn.plan_switches,
            prompt: turn.prompts,
            after_compaction,
        }
    }

    /// Whether `change` is dropped, `turn` read once the session's runtime
    /// is free for it: a mode change an approved plan's switch overtook, or
    /// a change after a `/compact` that turn did not compact.
    fn superseded(&self, turn: &TurnSlot, change: &Change) -> bool {
        match change {
            Change::PermissionMode(_) => turn.plan_switches != self.plan_switches,
            _ if self.after_compaction => turn.compacted_prompt != Some(self.prompt),
            _ => false,
        }
    }
}

/// What applying a change left to do.
enum Applied {
    /// A setting changed, which the session now keeps, with a notice to
    /// tell the session's clients now.
    Setting { notice: Option<String> },
    /// Rows may have been saved, which the transcript takes, with a notice
    /// to tell the session's clients now.
    Rows { notice: Option<String> },
    /// The conversation moved to another node of the session's tree.
    Restarted,
    /// A rewind put back files, and `moved` the conversation or saved rows,
    /// as `response` says, with a notice telling the session's clients
    /// what became of each file.
    Rewound {
        moved: bool,
        notice: String,
        response: Box<wire::SessionRewindResponse>,
    },
    /// What every loaded session's options show was read again.
    SharedOptions,
    /// Only the loaded session changed; publish without saving settings.
    Transient,
    /// Nothing: a plan approved after the change was sent set the
    /// permission mode it asked for, or the `/compact` a model change
    /// waited on did not reduce the conversation.
    Superseded,
}

impl Change {
    /// Refuses the change, typed, on a session that can never take it.
    fn refuse_unable(&self, session: &LoadedSession) -> Result<(), RpcError> {
        session
            .require(self.capability(session.runtime))
            .map_err(|refused| match self {
                Self::RuntimeOptions(options) => naming(options, refused),
                _ => refused,
            })
    }

    /// The model that moves a session `engine` runs to another runtime.
    fn switch(&self, engine: AgentRuntime) -> Option<&wire::ModelRef> {
        match self {
            Self::Model { model, .. } => {
                (runtimes::model_runtime(model) != engine).then_some(model)
            }
            Self::Reasoning(_)
            | Self::FastMode { .. }
            | Self::PersistentReasoning { .. }
            | Self::ModelCatalog
            | Self::PermissionMode(_)
            | Self::AgentCatalog
            | Self::Context { .. }
            | Self::AddDirectory(_)
            | Self::RemoveDirectory(_)
            | Self::SelectNode(_)
            | Self::RewindWorkspace { .. }
            | Self::RuntimeOptions(_) => None,
        }
    }

    /// What a session `engine` runs must be able to do to take the change:
    /// a model of another runtime is a switch of runtime.
    fn capability(&self, engine: AgentRuntime) -> wire::SessionCapability {
        use wire::SessionCapability as Needs;
        match self {
            Self::Model { .. } if self.switch(engine).is_some() => Needs::SwitchRuntime,
            Self::Model { .. } => Needs::SwitchModel,
            Self::Reasoning(_)
            | Self::FastMode { .. }
            | Self::PersistentReasoning { .. }
            | Self::ModelCatalog => Needs::ModelSettings,
            Self::PermissionMode(_) => Needs::PermissionMode,
            Self::AgentCatalog => Needs::Delegation,
            Self::Context { .. } => Needs::AddContext,
            Self::AddDirectory(_) | Self::RemoveDirectory(_) => Needs::AddDirectory,
            Self::SelectNode(_) => Needs::Fork,
            Self::RewindWorkspace { .. } => Needs::Rewind,
            Self::RuntimeOptions(_) => Needs::RuntimeOptions,
        }
    }

    fn parse(change: wire::SessionChange) -> Result<Self, RpcError> {
        match change {
            wire::SessionChange::Model { model, auth, setup } => {
                Ok(Self::Model { model, auth, setup })
            }
            wire::SessionChange::ModelAfterCompaction { model, auth } => Ok(Self::Model {
                model,
                auth,
                setup: false,
            }),
            wire::SessionChange::Reasoning { level } => reasoning_from_wire(level)
                .map(Self::Reasoning)
                .ok_or_else(|| invalid("unknown reasoning level")),
            wire::SessionChange::FastMode { enabled } => Ok(Self::FastMode { enabled }),
            wire::SessionChange::PersistentReasoning { enabled } => {
                Ok(Self::PersistentReasoning { enabled })
            }
            wire::SessionChange::PermissionMode { mode } => {
                parse_permission_mode(mode).map(Self::PermissionMode)
            }
            wire::SessionChange::Context { text, .. } if text.trim().is_empty() => {
                Err(invalid("context to add must not be empty"))
            }
            wire::SessionChange::Context { text, display } => Ok(Self::Context { text, display }),
            wire::SessionChange::AgentCatalog => Ok(Self::AgentCatalog),
            wire::SessionChange::AddDirectory { path } if !path.is_absolute() => {
                Err(invalid("the directory to add must be an absolute path"))
            }
            wire::SessionChange::AddDirectory { path } => Ok(Self::AddDirectory(path)),
            wire::SessionChange::RemoveDirectory { path } if !path.is_absolute() => {
                Err(invalid("the directory to remove must be an absolute path"))
            }
            wire::SessionChange::RemoveDirectory { path } => Ok(Self::RemoveDirectory(path)),
            wire::SessionChange::ModelCatalog => Ok(Self::ModelCatalog),
            wire::SessionChange::SelectNode { node } => NodeId::from_string(node.as_str())
                .map(Self::SelectNode)
                .map_err(|error| invalid(format!("{error:#}"))),
            wire::SessionChange::RewindWorkspace { checkpoint } => NodeId::from_string(checkpoint)
                .map(|checkpoint| Self::RewindWorkspace {
                    checkpoint,
                    tip: None,
                })
                .map_err(|error| invalid(format!("{error:#}"))),
            wire::SessionChange::RuntimeOptions { options } => {
                Ok(Self::RuntimeOptions(options.into()))
            }
            // A change of a later protocol minor fails to decode before it
            // gets here; the arm keeps the match open to new variants.
            _ => Err(invalid("unknown change")),
        }
    }

    async fn apply(
        self,
        runtime: &mut SessionRuntime,
        config: &Config,
        auths: &[String],
    ) -> Result<Applied, RpcError> {
        let applied = match self {
            Self::Context { text, display } => {
                return runtime
                    .append_context(
                        text,
                        Message::user_text(display),
                        /*display_key*/ None,
                        [],
                    )
                    .map(|_| Applied::Rows { notice: None })
                    .map_err(|error| {
                        RpcError::new(
                            ErrorCode::InternalError,
                            format!("could not save the context: {error:#}"),
                        )
                    });
            }
            Self::AgentCatalog => {
                return runtime
                    .sync_agent_catalog()
                    .map(|notice| Applied::Rows {
                        notice: notice.map(str::to_owned),
                    })
                    .map_err(|error| {
                        RpcError::new(
                            ErrorCode::InternalError,
                            format!("could not read the agent definitions: {error:#}"),
                        )
                    })
            }
            Self::AddDirectory(path) => {
                // Canonical, as the session compares the roots it has.
                let dir =
                    rho_sessions::added_dirs::resolve(&path, runtime.cwd(), /*home*/ None)
                        .map_err(|error| invalid(format!("{error:#}")))?;
                let notice = format!("added directory {}", rho_other_agents::paths::display(&dir));
                return match runtime.add_dir(dir, config).await {
                    Ok(()) => Ok(Applied::Rows {
                        notice: Some(notice),
                    }),
                    Err(error @ AddDirError::Covered { .. }) => Err(invalid(error.to_string())),
                    Err(AddDirError::Change(error)) => Err(setting_error(error)),
                };
            }
            Self::RemoveDirectory(path) => {
                return match runtime.remove_dir(&path, config).await {
                    Ok(dir) => Ok(Applied::Rows {
                        notice: Some(format!(
                            "removed directory {}",
                            rho_other_agents::paths::display(&dir)
                        )),
                    }),
                    Err(error) => Err(setting_error(error)),
                };
            }
            Self::ModelCatalog => {
                // Names this process resolved, or failed to, before the
                // client rewrote the catalogs.
                rho_providers::model::forget_model_display_names();
                return Ok(Applied::SharedOptions);
            }
            Self::SelectNode(node) => {
                return match runtime.select_node(&node, config).await {
                    Ok(()) => Ok(Applied::Restarted),
                    Err(SelectNodeError::Change(error)) => Err(setting_error(error)),
                    Err(
                        error @ (SelectNodeError::Unsaved
                        | SelectNodeError::UnknownNode(_)
                        | SelectNodeError::OtherRuntime(_)),
                    ) => Err(invalid(error.to_string())),
                };
            }
            Self::RewindWorkspace { checkpoint, tip } => {
                let rewind = runtime
                    .rewind_workspace(&checkpoint, tip.as_ref(), config)
                    .await
                    .map_err(|error| super::tree::rewind_error(error, "rewind the workspace"))?;
                let audit = |restored| rewind_audit_text(&rewind.audit, runtime.cwd(), restored);
                let moved = matches!(rewind.conversation, RewoundConversation::Moved { .. });
                let notice = match &rewind.conversation {
                    RewoundConversation::Moved { .. } => audit(true),
                    RewoundConversation::Stayed => audit(false),
                    // The files changed all the same, which every client
                    // must learn, then why the conversation stayed.
                    RewoundConversation::MoveFailed(error) => format!(
                        "{}\ncould not restore the conversation: {error}",
                        audit(false)
                    ),
                };
                return Ok(Applied::Rewound {
                    moved,
                    notice,
                    response: Box::new(super::tree::rewind_to_wire(rewind)),
                });
            }
            // The capability table refuses it on rho's loop before it queues.
            Self::RuntimeOptions(_) => {
                return Err(invalid("rho's own loop takes no runtime options"));
            }
            // A new session's setup switch, before its first turn, so it has
            // no history to hand off; `apply_change` hands a loaded
            // session's switch to `handoff::switch_model`.
            Self::Model { model, auth, setup } => {
                let (selection, origin) =
                    model_selection(runtime, &model, auth.as_deref(), config, auths)?;
                let switch = runtime
                    .prepare_model_switch(&selection, origin, config)
                    .await
                    .map_err(setting_error)?;
                return handoff::install(runtime, switch, setup);
            }
            Self::Reasoning(level) => runtime.set_reasoning_level(level, config),
            Self::FastMode { enabled } => runtime.set_fast_mode(enabled),
            Self::PersistentReasoning { enabled } => {
                runtime
                    .set_persistent_reasoning(enabled)
                    .map_err(setting_error)?;
                return Ok(Applied::Transient);
            }
            Self::PermissionMode(mode) => runtime.reapply_permission_mode(mode, config).await,
        };
        applied
            .map(|()| Applied::Setting { notice: None })
            .map_err(setting_error)
    }
}

/// `model` as a choice for the sessions a session starts on `on`: on rho's
/// loop resolved as a switch from `current`, the session's own model there,
/// with an auth in `auths`, and on another runtime one its list carries.
pub(super) fn started_model(
    on: AgentRuntime,
    model: Option<wire::ModelRef>,
    current: Option<&CurrentModel>,
    auths: &[String],
) -> Result<Option<StartedModel>, RpcError> {
    let Some(model) = model else {
        return Ok(None);
    };
    match on {
        AgentRuntime::Rho => {
            let auth = AuthPick::AnyOf(auths);
            let selection = resolve_model(&model.provider, &model.model, current, auth)
                .map_err(|refused| invalid(refused.to_string()))?;
            Ok(Some(StartedModel {
                provider: selection.provider,
                model: selection.model,
            }))
        }
        AgentRuntime::ClaudeCli
        | AgentRuntime::Antigravity
        | AgentRuntime::Devin
        | AgentRuntime::Kiro => {
            runtimes::check_listed_model(on, &model).map_err(invalid)?;
            Ok(Some(model.into()))
        }
    }
}

/// The selection `model` names for `runtime`'s session, on `auth` when the
/// change names one, else the one `config` names for a provider it moves to,
/// else with an auth in `auths`; and whether someone chose that auth.
fn model_selection(
    runtime: &SessionRuntime,
    model: &wire::ModelRef,
    auth: Option<&str>,
    config: &Config,
    auths: &[String],
) -> Result<(ModelSelection, AuthOrigin), RpcError> {
    let current = runtime.current_model();
    let auth = AuthPick::for_switch(auth, &model.provider, Some(&current), config, auths);
    resolve_model(&model.provider, &model.model, Some(&current), auth)
        .map(|selection| (selection, auth.origin()))
        .map_err(|refused| invalid(refused.to_string()))
}

/// The error a refused change answers; the session keeps its old setting.
pub(super) fn setting_error(error: SettingChangeError) -> RpcError {
    match error {
        SettingChangeError::Unsupported(message) => invalid(message),
        // No turn runs while the change holds the runtime.
        SettingChangeError::Busy => RpcError::new(
            ErrorCode::InternalError,
            "could not change the session's settings: a turn ran while the change held the session's runtime, a daemon bug",
        ),
        SettingChangeError::Apply(error) => RpcError::new(
            ErrorCode::InternalError,
            format!("could not change the session's settings: {error:#}"),
        ),
    }
}

/// `mode`, a mode a client sent, as this rho reads it; one it does not know
/// is `InvalidParams`.
pub(super) fn parse_permission_mode(
    mode: wire::PermissionMode,
) -> Result<PermissionMode, RpcError> {
    PermissionMode::try_from(mode).map_err(|_| invalid("unknown permission mode"))
}

/// The selection `model` names for a session no runtime of rho's loop runs,
/// on `auth` when the change names one, else the one `config` names for its
/// provider, else with one of the auths `credentials` can use; and whether
/// someone chose that auth. The model `config` names needs no catalog that
/// lists it, as when a new session opens on it.
pub(super) async fn selection_for(
    model: &wire::ModelRef,
    auth: Option<&str>,
    config: &Config,
    credentials: Arc<dyn CredentialStore>,
) -> Result<(ModelSelection, AuthOrigin), RpcError> {
    let auths = available_auths(credentials).await;
    let auth = AuthPick::for_switch(auth, &model.provider, /*current*/ None, config, &auths);
    let configured = config
        .conversation_model
        .as_ref()
        .filter(|chosen| (&chosen.provider, &chosen.model) == (&model.provider, &model.model))
        .map(CurrentModel::from);
    resolve_model(&model.provider, &model.model, configured.as_ref(), auth)
        .map(|selection| (selection, auth.origin()))
        .map_err(|refused| invalid(refused.to_string()))
}

fn invalid(message: impl Into<String>) -> RpcError {
    RpcError::new(ErrorCode::InvalidParams, message)
}

#[path = "configure_handoff.rs"]
mod handoff;

#[path = "configure_new_session.rs"]
mod new_session;
pub(super) use new_session::{
    check_agent_model, set_up_new_session, set_up_started_agent_session, AgentModel, NewModel,
};

#[cfg(test)]
#[path = "configure_tests.rs"]
mod tests;
