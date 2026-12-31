//! Child settings don't touch the engine. Validate before taking the
//! transaction lock, then read, edit and save the entire choice once.

use rho_protocol::{self as wire, ErrorCode, RpcError, SessionChange};

use super::{
    super::{
        configure::{parse_permission_mode, setting_error, started_model},
        inspect::not_loaded,
        options::available_auths,
        store::store_failed,
        Held,
    },
    LoadedSession, Sessions,
};
use rho_other_agents::{agent_runtime::AgentRuntime, permission::PermissionMode};
use rho_sessions::app::{
    session_options::reasoning_from_wire,
    session_runtime::{config_in_mode, ChildChoice, ChoiceWrite, StartedModel},
};

enum Edit {
    Mode(Option<PermissionMode>),
    Runtime(AgentRuntime, Option<StartedModel>),
    Reasoning(Option<rho_sdk::ReasoningLevel>),
    Inherit,
}

fn invalid(message: impl Into<String>) -> RpcError {
    RpcError::new(ErrorCode::InvalidParams, message)
}

impl Edit {
    async fn parse(session: &LoadedSession, change: SessionChange) -> Result<Self, RpcError> {
        let (runtime, model) = match change {
            SessionChange::StartedSessionPermissionMode { mode } => {
                let mode = mode.map(parse_permission_mode).transpose()?;
                if let Some(mode) = mode {
                    let config = session.config_for_permission_change().await;
                    config_in_mode(&config, mode, session.environment.credentials().as_ref())
                        .map_err(setting_error)?;
                }
                return Ok(Self::Mode(mode));
            }
            SessionChange::StartedSessionReasoning { level } => {
                return Ok(Self::Reasoning(
                    level
                        .map(|level| {
                            reasoning_from_wire(level)
                                .ok_or_else(|| invalid("unknown reasoning level"))
                        })
                        .transpose()?,
                ))
            }
            SessionChange::StartedSessionModel { model } => (AgentRuntime::Rho, model),
            SessionChange::StartedSessionRuntime { runtime, model } => (
                AgentRuntime::try_from(runtime).map_err(|_| invalid("unknown runtime"))?,
                model,
            ),
            _ => return Err(invalid("not a child setting")),
        };
        let auths = available_auths(session.environment.credentials()).await;
        let current = (session.runtime == AgentRuntime::Rho).then(|| {
            let model = session.feed.options().model;
            rho_sessions::app::session_runtime::CurrentModel {
                provider: model.current.provider,
                model: model.current.model,
                auth: model.auth,
            }
        });
        Ok(Self::Runtime(
            runtime,
            started_model(runtime, model, current.as_ref(), &auths)?,
        ))
    }

    fn apply(self, sessions: &Sessions, session: &LoadedSession) -> Result<ChildChoice, RpcError> {
        let unreadable = |error: anyhow::Error| invalid(format!("{error:#}"));
        if matches!(self, Self::Inherit) {
            let missing = || invalid("this session has no local starter");
            let starter = session.choice.starter().cloned().ok_or_else(missing)?;
            let choice = sessions
                .resolve(starter, /*cwd*/ None)
                .map_err(unreadable)?
                .ok_or_else(missing)?;
            return Ok(ChildChoice::Following(
                choice.readable().map_err(unreadable)?.clone(),
            ));
        }
        let current = sessions
            .resolve(session.id.clone(), /*cwd*/ None)
            .map_err(unreadable)?
            .ok_or_else(not_loaded)?;
        if current.source != session.id {
            current.readable().map_err(unreadable)?;
        }
        let next = match self {
            Self::Mode(mode) => current.value.with_permission_mode(mode),
            Self::Runtime(runtime, model) => current
                .value
                .with_runtime(runtime, model)
                .map_err(setting_error)?,
            Self::Reasoning(level) => current.value.with_reasoning(level).map_err(setting_error)?,
            Self::Inherit => unreachable!(),
        };
        Ok(ChildChoice::Own(next))
    }
}

impl Sessions {
    pub(in crate::app::daemon_host) async fn inherit_started_sessions(
        &self,
        params: wire::SessionStartedInheritParams,
    ) -> Result<wire::SessionStartedInheritResponse, RpcError> {
        self.refuse_when_stopping()?;
        self.edit_children(&params.session, /*change*/ None).await?;
        Ok(wire::SessionStartedInheritResponse {})
    }

    pub(in crate::app::daemon_host::sessions) async fn configure_children(
        &self,
        params: wire::SessionConfigureParams,
    ) -> Result<wire::SessionConfigureResponse, RpcError> {
        let options = self
            .edit_children(&params.session, Some(params.change))
            .await?;
        Ok(wire::SessionConfigureResponse { options })
    }

    async fn edit_children(
        &self,
        id: &wire::SessionId,
        change: Option<SessionChange>,
    ) -> Result<wire::SessionOptions, RpcError> {
        let session = self.loaded_session(id).await?.ok_or_else(not_loaded)?;
        session.require(wire::SessionCapability::Delegation)?;
        let _held = {
            let mut turn = session.enter().ok_or_else(not_loaded)?;
            Held::change(&session, &mut turn)?
        };
        let edit = match change {
            Some(change) => Edit::parse(&session, change).await?,
            None => Edit::Inherit,
        };
        let _change = self.choices.changes.lock().await;
        let sessions = self.myself.upgrade().expect("daemon sessions");
        tokio::task::spawn_blocking(move || {
            let next = edit.apply(&sessions, &session)?;
            session
                .choice
                .save(next, ChoiceWrite::Edit)
                .map_err(|error| store_failed("save child settings", &error))?;
            sessions.publish_choices();
            Ok(session.feed.options())
        })
        .await
        .map_err(|error| store_failed("change child settings", &error.into()))?
    }
}
