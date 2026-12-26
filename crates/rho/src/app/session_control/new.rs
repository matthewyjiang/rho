//! `new`: opens a session, on this machine or a linked one, and starts its
//! first turn.
//!
//! On this machine the session records the calling session's job as its
//! parent. On another it has no parent there: it records the calling
//! session as the session that started it, by its address
//! ([`SessionNewQuery::started_by`]), and this machine records it as a
//! remote child of the calling session (`crate::app::mesh::children`), so
//! this machine's session list folds it under its starter while that
//! machine sleeps. A caller with no session, an outside agent holding an
//! MCP server token, starts it as this machine, via the token
//! ([`SessionNewQuery::started_by_machine`]), once that machine's rho takes
//! such a starter, and this machine records it as a remote child of the
//! token's holder. Its machine resolves its workspace and holds it to what
//! this machine may do there.

use std::{collections::BTreeSet, path::Path};

use rho_protocol::{
    methods::{ModelListMethod, SessionConfigure, SessionNewAnswered},
    ClientError, DaemonFeature, DaemonId, DaemonIdentity, ErrorCode, MachineStarter,
    ModelListParams, ModelRef, SessionAddress, SessionChange, SessionConfigureParams,
    SessionNewParams, SessionNewQuery, SessionSetup, SetupModel,
};

use super::{
    lead_folder::NewWorkspace,
    params::{NewParams, NewResult, WorktreeAsk},
    place_of, prompt_content,
    router::{MachineError, Reached, Routed, Sender, Target},
    Caller, ControlError, DaemonError, SessionControl,
};
use crate::agent::{session_agent_runtime, AgentRuntime};
use crate::app::{
    mesh::{
        children::{ChildStarter, RemoteChild},
        reach::MeshReach,
    },
    pull_requests::unix_ms,
    session_options::OfferedModels,
};
use crate::{
    caller_context::{ModeCap, Scope},
    permission::PermissionMode,
};

/// What a session started on another machine names as its starter there.
enum PeerStarter {
    /// The calling session, by its address.
    Session(SessionAddress),
    /// This machine, `this`, via the outside agent's holder that called,
    /// by its name.
    Machine { this: DaemonId, holder: String },
}

impl SessionControl {
    /// Opens a session in `workspace` on `target`, making a lead's own
    /// folder first, and starts its first turn. The folder goes again if
    /// the session does not open.
    pub(super) async fn new_session(
        &self,
        caller: &Caller,
        params: NewParams,
        target: Target,
        workspace: NewWorkspace,
    ) -> Result<NewResult, ControlError> {
        // What it may do there: its folders on that machine, there.
        let caller = &*caller.on(&target);
        let content = prompt_content(&params.prompt)?;
        // Refused before anything opens: such a session runs the agent's
        // own model.
        if params.model.is_some()
            && params
                .runtime
                .is_some_and(|runtime| runtime != AgentRuntime::Rho)
        {
            return Err(ControlError::Invalid(
                "model is rho's only: a session on another runtime runs its agent's own model"
                    .to_owned(),
            ));
        }
        if !params.options.is_empty()
            && params
                .runtime
                .is_none_or(|runtime| runtime == AgentRuntime::Rho)
        {
            return Err(ControlError::Invalid(
                "options are for a session on another runtime than rho's: name its runtime"
                    .to_owned(),
            ));
        }
        if params.worktree == WorktreeAsk::Repos(Vec::new()) {
            return Err(ControlError::Invalid(
                "`worktree` names no repository: name some, or use true or false".to_owned(),
            ));
        }
        let _admitted = self.admit(caller, None).await?;
        let reached = self.reached(&target)?;
        for (feature, opens) in needed(&params) {
            requires(&reached, feature, &opens).await?;
        }
        let started_by = self.started_by(caller, &reached)?;
        let environment = reached.environment_for(caller);
        // A daemon that opens a session on its setup's model opens it on
        // the one named, so it opens even on a machine with no
        // conversation model set up; an earlier daemon's session switches
        // to it once open. A linked machine's daemon is later than that.
        let setup_models = match &reached {
            Reached::Local(daemon) => daemon.link().await?.applies_setup_models(),
            Reached::Peer { .. } => true,
        };
        let (model, switch_to) = match (&params.model, setup_models) {
            (None, _) => (None, None),
            (Some(wanted), true) => {
                let listed = reached
                    .read::<ModelListMethod>(&ModelListParams {
                        environment: environment.clone(),
                    })
                    .await?;
                // One no list names, such as an off-catalog conversation
                // model, is the daemon's to take or refuse.
                let model = choose_model(&OfferedModels::listed(&listed.models), wanted).or_else(
                    |refused| {
                        wanted
                            .split_once('/')
                            .map(|(provider, model)| ModelRef {
                                provider: provider.to_owned(),
                                model: model.to_owned(),
                            })
                            .ok_or(refused)
                    },
                )?;
                (Some(SetupModel::new(model)), None)
            }
            (Some(wanted), false) => (None, Some(wanted)),
        };
        let folder = workspace.ready().await?;
        let workspace = folder.path().to_path_buf();
        let own = caller.child_context();
        let chosen = match (&reached, &started_by) {
            (Reached::Peer { reach, .. }, Some(PeerStarter::Session(starter))) => reach
                .child_modes
                .chosen(&starter.session)
                .await
                .map_err(ControlError::Invalid)?,
            (Reached::Peer { .. }, Some(PeerStarter::Machine { .. }) | None)
            | (Reached::Local(_), _) => None,
        };
        let grant = own.narrowed_to(&Scope {
            max_mode: chosen.map(ModeCap),
            ..Scope::FULL
        });
        // Only a choice stricter than the caller's own cap may be why the
        // open fails.
        let own_cap = own
            .scope
            .max_mode
            .map_or(PermissionMode::Bypass, |cap| cap.0);
        let limited_to = chosen.filter(|mode| !ModeCap(*mode).allows(own_cap));
        let mut query = SessionNewQuery::new(
            SessionNewParams {
                cwd: workspace.clone(),
                environment,
                agent: params.agent,
                setup: SessionSetup {
                    model,
                    ..SessionSetup::default()
                },
                // A job of this machine's; another machine's session names
                // its starter by address instead.
                parent: match &reached {
                    Reached::Local(_) => caller.session.clone(),
                    Reached::Peer { .. } => None,
                },
                grant: Some(grant.into()),
                worktree: params.worktree.wanted(),
            },
            params.runtime.map(Into::into),
        )
        .runtime_options(params.options);
        query.worktree_repos = params.worktree.repos().to_vec();
        match &started_by {
            Some(PeerStarter::Session(session)) => query = query.started_by(session.clone()),
            Some(PeerStarter::Machine { this, holder }) => {
                query = query
                    .started_by_machine(MachineStarter::new(this.clone(), Some(holder.clone())));
            }
            None => {}
        }
        let answer = match reached
            .request_unbounded::<SessionNewAnswered>(&query, "opened the session")
            .await
        {
            Ok(answer) => answer,
            Err(mut error) => {
                folder.discard_unopened(&error).await;
                if let Some(mode) = limited_to {
                    name_choice(&mut error, mode);
                }
                return Err(error);
            }
        };
        let opened = answer.response;
        // Before the first turn, so nothing runs in a checkout the caller
        // asked to keep out of.
        crate::worktree::require(params.worktree.wanted(), opened.worktree.as_ref())
            .map_err(|error| ControlError::Invalid(error.to_string()))?;
        if let Some(wanted) = switch_to {
            let model = choose_model(&OfferedModels::new(&opened.options.model), wanted)?;
            reached
                .request::<SessionConfigure>(&SessionConfigureParams {
                    session: opened.session.clone(),
                    change: SessionChange::Model {
                        model,
                        auth: None,
                        setup: true,
                    },
                })
                .await?;
        }
        let at = Routed {
            target: reached.target(),
            session: opened.session,
        };
        // Recorded before its first turn, which the calling session's
        // conversation hops count as one it started.
        self.record_child(&at, &workspace, started_by.as_ref())
            .await;
        self.start_turn(caller, &at, &reached, content).await?;
        Ok(NewResult {
            session: at.shown(),
            workspace,
            worktree: opened.worktree,
            worktrees: answer.worktrees,
        })
    }

    /// What a session the caller starts on another machine names as its
    /// starter: the calling session, or this machine via the caller's
    /// holder; `None` for one on this machine. A caller with neither starts
    /// nothing on another machine.
    fn started_by(
        &self,
        caller: &Caller,
        reached: &Reached<'_>,
    ) -> Result<Option<PeerStarter>, ControlError> {
        match (reached.sender(caller), reached) {
            (Sender::There(address), _) => Ok(Some(PeerStarter::Session(address))),
            (
                Sender::Machine { holder },
                Reached::Peer {
                    machine,
                    link,
                    reach,
                },
            ) => {
                takes_machine_starters(machine, link.client.daemon_features())?;
                Ok(Some(PeerStarter::Machine {
                    this: reach.this.identity().id,
                    holder,
                }))
            }
            (Sender::Here(_), _) => Ok(None),
            (Sender::Nobody, Reached::Peer { machine, .. }) => Err(MachineError::NoStarter {
                machine: machine.name.clone(),
            }
            .into()),
            // `Machine` is only ever a peer's; the arm keeps the match whole.
            (Sender::Nobody | Sender::Machine { .. }, Reached::Local(_)) => Ok(None),
        }
    }

    /// Records the session `at` names, on another machine, which
    /// `started_by` just opened in `cwd` there, as a remote child of the
    /// calling session, or of the holder whose call started it. One whose
    /// calling session it cannot place is left out of this machine's list,
    /// not the call.
    async fn record_child(
        &self,
        at: &Routed,
        cwd: &std::path::Path,
        started_by: Option<&PeerStarter>,
    ) {
        let (Some(reach), Some(address), Target::Peer(machine), Some(started_by)) =
            (MeshReach::get(), at.address(), &at.target, started_by)
        else {
            return;
        };
        let starter = match started_by {
            PeerStarter::Session(SessionAddress {
                session: parent, ..
            }) => {
                let local = Reached::Local(&self.daemon);
                match place_of(&local, parent).await {
                    Ok(place) => ChildStarter::Session {
                        parent: parent.clone(),
                        parent_workspace: place.workspace,
                    },
                    Err(error) => {
                        tracing::warn!(%error, %parent, "could not place the session that started a session on another machine; listing it without that session");
                        return;
                    }
                }
            }
            PeerStarter::Machine { holder, .. } => ChildStarter::Holder {
                holder: holder.clone(),
            },
        };
        reach.children.started(RemoteChild {
            address,
            machine: machine.name.clone(),
            starter,
            cwd: cwd.to_path_buf(),
            title: None,
            state: None,
            updated_at: unix_ms() / 1000,
            job: None,
            detached_since: None,
        });
    }
}

/// Adds the mode chosen for child sessions to a failed open. The other
/// machine only knows its own limits, and its reason stays as it gave it: the
/// choice may not be the cause.
fn name_choice(error: &mut ControlError, mode: PermissionMode) {
    let ControlError::Daemon(DaemonError::Request(ClientError::Rpc { error, .. })) = error else {
        return;
    };
    if error.error_code() == Some(ErrorCode::SessionOpenFailed) {
        error.message = format!(
            "{} (the mode chosen for this session's child sessions is {})",
            error.message,
            mode.as_str()
        );
    }
}

/// The agent `params` name to run on Claude Code, when it is no runtime's
/// own: one of rho's, or one the daemon refuses by its definition.
/// The other runtimes run only their own agent, however new the daemon,
/// which refuses any other itself.
fn rhos_agent_on_claude_code(params: &NewParams) -> Option<&str> {
    match params.runtime? {
        AgentRuntime::ClaudeCli => params
            .agent
            .as_deref()
            .filter(|agent| session_agent_runtime(agent).is_none()),
        AgentRuntime::Rho
        | AgentRuntime::Antigravity
        | AgentRuntime::Devin
        | AgentRuntime::Kiro => None,
    }
}

/// What a daemon must name to open the session `params` asks for, each with
/// what it does for it: an earlier one would ignore or misread the choice.
fn needed(params: &NewParams) -> Vec<(DaemonFeature, String)> {
    let mut needed = Vec::new();
    if !params.options.is_empty() {
        let opens = "open a session with runtime options";
        needed.push((DaemonFeature::RuntimeOptions, opens.to_owned()));
    }
    if !params.worktree.repos().is_empty() {
        let opens = "add a worktree of the repositories a folder holds";
        needed.push((DaemonFeature::RepoWorktrees, opens.to_owned()));
    }
    let named = params.worktree.repos().iter();
    if named.map(Path::new).any(Path::is_absolute) {
        let opens = "add a worktree of a repository named by its path";
        needed.push((DaemonFeature::RepoWorktreesByPath, opens.to_owned()));
    }
    if let Some(agent) = rhos_agent_on_claude_code(params) {
        let opens = format!("run agent {agent:?} on Claude Code");
        needed.push((DaemonFeature::AgentRuntimes, opens));
    }
    needed
}

/// Refuses what `opens` says unless `reached`'s daemon names `feature`: an
/// earlier one would refuse it in other words, or open the session without
/// it.
pub(super) async fn requires(
    reached: &Reached<'_>,
    feature: DaemonFeature,
    opens: &str,
) -> Result<(), ControlError> {
    let (named, machine) = match reached {
        Reached::Local(daemon) => (daemon.link().await?.names(feature), "this machine"),
        Reached::Peer { machine, link, .. } => (
            link.client.daemon_features().contains(&feature),
            machine.name.as_str(),
        ),
    };
    if named {
        return Ok(());
    }
    Err(update_first(machine, opens))
}

/// The refusal of what `opens` says, which the rho on `machine` predates.
pub(super) fn update_first(machine: &str, opens: &str) -> ControlError {
    ControlError::Invalid(format!("update rho on {machine} to {opens}"))
}

/// Refuses a session this machine itself starts on `machine`, whose daemon
/// named `features` in its hello, unless its rho takes such a starter: an
/// earlier one would open the session as started by nobody.
fn takes_machine_starters(
    machine: &DaemonIdentity,
    features: &BTreeSet<DaemonFeature>,
) -> Result<(), ControlError> {
    if features.contains(&DaemonFeature::MachineStarter) {
        return Ok(());
    }
    Err(update_first(
        &machine.name,
        "start sessions there from outside a session",
    ))
}

/// The model `wanted` names among `offered`, the models the session's
/// credentials reach: as `provider/model`, or as a model id only one
/// provider offers.
pub(super) fn choose_model(
    offered: &OfferedModels<'_>,
    wanted: &str,
) -> Result<ModelRef, ControlError> {
    if let Some(choice) = offered.by_reference(wanted) {
        return Ok(choice.model.clone());
    }
    let by_id: Vec<_> = offered
        .available()
        .iter()
        .filter(|choice| offered.answers(choice, wanted))
        .collect();
    match by_id.as_slice() {
        [choice] => Ok(choice.model.clone()),
        _ => {
            let offered: Vec<String> = offered
                .available()
                .iter()
                .map(|choice| format!("{}/{}", choice.model.provider, choice.model.model))
                .collect();
            Err(ControlError::Invalid(format!(
                "model {wanted:?} does not name one model the session offers; name it as provider/model, one of: {}",
                offered.join(", ")
            )))
        }
    }
}

#[cfg(test)]
#[path = "new_tests.rs"]
mod tests;
