//! `new`: opens a session, on this machine or a linked one, and starts its
//! first turn.
//!
//! On this machine the session records the calling session's job as its
//! parent. On another it has no parent there: it records the calling
//! session as the session that started it, by its address
//! ([`SessionNewQuery::started_by`]), and this machine records it as a
//! remote child of the calling session (`crate::app::mesh::children`), so
//! this machine's session list folds it under its starter while that
//! machine sleeps. Its machine resolves its workspace and holds it to what
//! this machine may do there.

use std::path::PathBuf;

use rho_protocol::{
    methods::{ModelListMethod, SessionConfigure, SessionNewQueried},
    ClientEnvironment, ModelListParams, ModelRef, SessionAddress, SessionChange,
    SessionConfigureParams, SessionNewParams, SessionNewQuery, SessionSetup, SetupModel,
};

use super::{
    params::{self, NewParams, NewResult},
    place_of, prompt_content,
    router::{Reached, Routed, Target},
    Caller, ControlError, SessionControl,
};
use crate::app::{
    mesh::{children::RemoteChild, reach::MeshReach},
    pull_requests::unix_ms,
    session_options::OfferedModels,
};

impl SessionControl {
    /// Opens a session in `workspace`, the params' canonical, on `target`,
    /// and starts its first turn.
    pub(super) async fn new_session(
        &self,
        caller: &Caller,
        params: NewParams,
        target: Target,
        workspace: PathBuf,
    ) -> Result<NewResult, ControlError> {
        let content = prompt_content(&params.prompt)?;
        // Refused before anything opens: such a session runs the agent's
        // own model.
        if params.model.is_some()
            && params
                .runtime
                .is_some_and(|runtime| runtime != params::Runtime::Rho)
        {
            return Err(ControlError::Invalid(
                "model is rho's only: a session on another runtime runs its agent's own model"
                    .to_owned(),
            ));
        }
        let _admitted = self.admit(caller, None).await?;
        let reached = self.reached(caller, &target)?;
        let started_by = self.started_by(caller, &reached)?;
        // Another machine's daemon gives its sessions its own environment.
        let environment = match &reached {
            Reached::Local(_) => Self::child_environment(caller),
            Reached::Peer { .. } => ClientEnvironment::default(),
        };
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
                    .request::<ModelListMethod>(&ModelListParams {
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
                grant: Some(caller.child_context().into()),
                worktree: params.worktree,
            },
            params.runtime.map(Into::into),
        );
        if let Some(started_by) = &started_by {
            query = query.started_by(started_by.clone());
        }
        let opened = reached
            .request_unbounded::<SessionNewQueried>(&query)
            .await?;
        // Before the first turn, so nothing runs in a checkout the caller
        // asked to keep out of.
        crate::worktree::require(params.worktree, opened.worktree.as_ref())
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
        self.record_child(caller, &at, &workspace).await;
        self.start_turn(caller, &at, &reached, content).await?;
        Ok(NewResult {
            session: at.shown(),
            workspace,
            worktree: opened.worktree,
        })
    }

    /// The calling session, as a session it starts on another machine
    /// names its starter; `None` for one on this machine. A caller outside
    /// any session starts nothing on another machine.
    fn started_by(
        &self,
        caller: &Caller,
        reached: &Reached<'_>,
    ) -> Result<Option<SessionAddress>, ControlError> {
        let Reached::Peer { machine, .. } = reached else {
            return Ok(None);
        };
        let (Some(reach), Some(session)) = (MeshReach::get(), &caller.session) else {
            return Err(ControlError::Invalid(format!(
                "only a session starts sessions on {}",
                machine.name
            )));
        };
        Ok(Some(SessionAddress::new(
            reach.this.identity().id,
            session.clone(),
        )))
    }

    /// Records the session `at` names, on another machine, which `caller`'s
    /// session just opened in `cwd` there, as a remote child of it. One it
    /// cannot place is left out of this machine's list, not the call.
    async fn record_child(&self, caller: &Caller, at: &Routed, cwd: &std::path::Path) {
        let (Some(reach), Some(address), Target::Peer(machine), Some(parent)) =
            (MeshReach::get(), at.address(), &at.target, &caller.session)
        else {
            return;
        };
        let local = Reached::Local(self.daemon_for(caller.daemon));
        let parent_workspace = match place_of(&local, parent).await {
            Ok(place) => place.workspace,
            Err(error) => {
                tracing::warn!(%error, %parent, "could not place the session that started a session on another machine; listing it without that session");
                return;
            }
        };
        reach.children.started(RemoteChild {
            address,
            machine: machine.name.clone(),
            parent: parent.clone(),
            parent_workspace,
            cwd: cwd.to_path_buf(),
            title: None,
            state: None,
            updated_at: unix_ms() / 1000,
        });
    }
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
