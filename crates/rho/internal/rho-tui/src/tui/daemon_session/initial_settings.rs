//! The settings a daemon session takes as the TUI opens it: a launch
//! flag's and those chosen before a new session's first prompt, which must
//! apply, and the ones carried from the session it replaces, after `/new`
//! or a daemon restart, which apply where the daemon takes them.

use crate::tui::daemon_failure::ask_on;
use rho_protocol::{
    methods::{SessionConfigure, SessionNew},
    ErrorCode, SessionChange, SessionConfigureParams, SessionId, SessionNewParams,
    SessionNewResponse, SessionOptions, SetupModel,
};

use crate::tui::daemon_failure::DaemonFailure;
use rho_daemon_link::daemon_client::Link;

/// Opens a new session with `params`, for one that runs on `model`, if that
/// was picked. The model `params` opens it on, such as the config's, may be
/// one no session can open on, as when its prompt file is broken, or there
/// may be none; that need not stop one on `model`, so the setup then names `model`, as `params`
/// afterwards says.
pub(super) async fn open_new(
    link: &Link,
    params: &mut SessionNewParams,
    model: Option<SetupModel>,
) -> Result<SessionNewResponse, DaemonFailure> {
    let error = match ask_on::<SessionNew>(link, params).await {
        Ok(created) => return Ok(created),
        Err(error) => error,
    };
    if !matches!(
        error.error_code(),
        Some(ErrorCode::SessionOpenFailed | ErrorCode::ModelRequired)
    ) || model.is_none()
        || model == params.setup.model
        || !link.applies_setup_models()
    {
        return Err(error);
    }
    tracing::warn!(target: "rho_coding_agent::tui::daemon_session::initial_settings",
        ?error,
        "could not open the session on its first model; opening it on the picked one"
    );
    params.setup.model = model;
    ask_on::<SessionNew>(link, params).await
}

/// How a session reports a change of model it takes as it opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ModelChange {
    /// As its setup, as a launch flag sets it up: nothing to report.
    Setup,
    /// As a switch the person made, which names the prompt file the
    /// session now runs on.
    Switch,
}

/// The changes that move a session from the options `from` to `to`, in
/// the order they apply: a model first, since it decides which
/// reasoning levels and fast mode the others may pick. The session
/// reports the model's change as `model` says.
pub(super) fn changes_between(
    from: &SessionOptions,
    to: &SessionOptions,
    model: ModelChange,
) -> Vec<SessionChange> {
    let mut changes = Vec::new();
    if from.model.current != to.model.current || from.model.auth != to.model.auth {
        changes.push(SessionChange::Model {
            model: to.model.current.clone(),
            auth: Some(to.model.auth.clone()),
            setup: model == ModelChange::Setup,
        });
    }
    if let Some(reasoning) = to.reasoning.as_ref().filter(|reasoning| {
        from.reasoning.as_ref().map(|from| from.current) != Some(reasoning.current)
    }) {
        changes.push(SessionChange::Reasoning {
            level: reasoning.current,
        });
    }
    let fast =
        |options: &SessionOptions| options.fast_mode.as_ref().is_some_and(|fast| fast.enabled);
    if fast(from) != fast(to) {
        changes.push(SessionChange::FastMode { enabled: fast(to) });
    }
    if from.permission_mode.current != to.permission_mode.current {
        changes.push(SessionChange::PermissionMode {
            mode: to.permission_mode.current,
        });
    }
    changes
}

/// A change the daemon refused, and why.
pub(super) struct Refused {
    pub(super) change: SessionChange,
    pub(super) error: DaemonFailure,
}

/// Applies `changes` to `session` in order, returning its options
/// after the last one that applied, or the first refusal.
pub(super) async fn configure_all(
    link: &Link,
    session: &SessionId,
    changes: Vec<SessionChange>,
) -> Result<Option<SessionOptions>, Box<Refused>> {
    let mut options = None;
    for change in changes {
        let params = SessionConfigureParams {
            session: session.clone(),
            change,
        };
        match ask_on::<SessionConfigure>(link, &params).await {
            Ok(response) => options = Some(response.options),
            Err(error) => {
                return Err(Box::new(Refused {
                    change: params.change,
                    error,
                }))
            }
        }
    }
    Ok(options)
}

/// Carries `changes` to `session`; one the daemon refuses keeps its
/// default. Returns the refused ones.
pub(super) async fn carry(
    link: &Link,
    session: &SessionId,
    changes: Vec<SessionChange>,
) -> Vec<Refused> {
    let mut kept_default = Vec::new();
    for change in changes {
        if let Err(refused) = configure_all(link, session, vec![change]).await {
            tracing::warn!(target: "rho_coding_agent::tui::daemon_session::initial_settings", error = ?refused.error, "could not carry a setting to the new daemon session");
            kept_default.push(*refused);
        }
    }
    kept_default
}
