//! Who answers a session's approval requests: its host, or nobody.
//!
//! A host that can ask a person (ACP) answers them as the turn's
//! [`super::SessionEvent::ApprovalRequested`] and, leaving plan mode,
//! [`super::SessionEvent::PlanApprovalRequested`]. A headless host (`rho
//! run`, workflow nodes) has nobody to ask, so its session
//! decides alone, as automation always has: Auto's classifier decides with
//! no human to escalate to, other modes answer through what a workflow or
//! parent passed down or deny, and the session gets no plan exit. Neither
//! request then ever reaches the host.

use std::{num::NonZeroUsize, sync::Arc};

use rho_sdk::{ApprovalHandler, ApprovalSession};

use crate::{
    app::session_assembly::{ApprovalInputs, SessionApproval},
    config::Config,
    permission_classifier_handler::ClassifierApprovalHandler,
    permission_policy::{remember_allowed_workspace_writes, Away},
};
use rho_other_agents::permission::PermissionMode;

/// Who answers a session's approval requests. Kept with the session's
/// build, so a permission mode change wires the new mode the same way.
#[derive(Clone)]
pub enum ApprovalPolicy {
    /// The host answers every request a person would. Auto's classifier
    /// escalates to it, unless that person is away.
    Host(Away),
    /// A delegated run asks through its parent, but cannot leave plan mode.
    Parent(Away),
    /// Nobody answers: no request reaches the host.
    Unattended(UnattendedApprovals),
}

/// What answers an unattended session's requests besides itself.
#[derive(Clone)]
pub enum UnattendedApprovals {
    /// Nothing: Auto runs its own classifier, and other modes deny every
    /// request.
    Alone,
    /// A workflow run's approval session answers outside Auto. Auto still
    /// runs its own classifier.
    Inherited(ApprovalSession),
    /// A parent's classifier template decides in Auto, isolated onto this
    /// session's write grants so its deny streak stays this session's.
    /// Other modes deny every request.
    ClassifierTemplate(Arc<ClassifierApprovalHandler>),
}

impl ApprovalPolicy {
    /// The approval wiring of one runtime build in `inputs.config`'s mode,
    /// or of the tools a daemon session serves an agent on another runtime
    /// (`app::served_tools`).
    pub fn wire(&self, inputs: ApprovalInputs) -> SessionApproval {
        match self {
            Self::Host(away) | Self::Parent(away) => host_approval(inputs, away.clone()),
            // Without a receiver the turn has no approval to show; without
            // a session the SDK denies every request.
            Self::Unattended(approvals) => SessionApproval {
                session: approvals.session(inputs),
                receiver: None,
            },
        }
    }

    /// Whether the session may offer `exit_plan_mode`, whose approval only
    /// a host can answer.
    pub(super) fn offers_plan_exit(&self) -> bool {
        match self {
            Self::Host(_) => true,
            Self::Parent(_) | Self::Unattended(_) => false,
        }
    }
}

impl UnattendedApprovals {
    fn session(&self, inputs: ApprovalInputs) -> Option<ApprovalSession> {
        match inputs.config.permission_mode {
            PermissionMode::Auto => Some(ApprovalSession::from_shared(self.classifier(inputs))),
            PermissionMode::Supervised
            | PermissionMode::AllowEdits
            | PermissionMode::Bypass
            | PermissionMode::Plan => match self {
                Self::Inherited(session) => Some(session.clone()),
                Self::Alone | Self::ClassifierTemplate(_) => None,
            },
        }
    }

    /// Auto's classifier for one build: the parent's template isolated
    /// onto this session's write grants and secrets, else a fresh one with
    /// no human to escalate to.
    fn classifier(&self, inputs: ApprovalInputs) -> Arc<ClassifierApprovalHandler> {
        match self {
            Self::ClassifierTemplate(template) => {
                template.isolate_for_run(inputs.session_writes, inputs.secrets)
            }
            Self::Alone | Self::Inherited(_) => ClassifierApprovalHandler::shared(
                inputs.config,
                inputs.workspace_root,
                inputs.usage_recording,
                inputs.credentials,
                inputs.secrets,
                /*human*/ None,
                Some(inputs.session_writes),
            ),
        }
    }
}

/// Fails when `config`'s mode is Auto and the classifier it needs cannot
/// run: no permission-classifier model, or an invalid screen. Every
/// session build checks it, since an unattended Auto session has nobody to
/// fall back to, and an attended one should not start half-wired.
pub fn ensure_auto_classifier_model(
    config: &Config,
    credentials: &dyn rho_providers::credentials::CredentialStore,
) -> anyhow::Result<()> {
    if config.permission_mode != PermissionMode::Auto {
        return Ok(());
    }
    require_classifier_model(config)?;
    crate::permission_classifier::check_screen_config(config, credentials)
}

pub(super) fn require_classifier_model(config: &Config) -> anyhow::Result<()> {
    if !crate::permission_classifier::model_configured(config) {
        anyhow::bail!(
            "permission mode auto requires a configured permission-classifier model; set one with /agents or in config.toml [internal_agents.permission-classifier], or change the default permission mode"
        );
    }
    Ok(())
}

fn host_approval(inputs: ApprovalInputs, away: Away) -> SessionApproval {
    let channel = || {
        let capacity = NonZeroUsize::new(16).expect("approval channel capacity is non-zero");
        rho_sdk::approval_channel(capacity)
    };
    let (handler, receiver): (Arc<dyn ApprovalHandler>, _) = match inputs.config.permission_mode {
        PermissionMode::Auto => {
            let (human_handler, receiver) = channel();
            // The classifier records both its own allows and human escalations
            // in this session's log, never the parent template's.
            let classifier = ClassifierApprovalHandler::new(
                inputs.config,
                inputs.workspace_root,
                inputs.usage_recording,
                inputs.credentials,
                inputs.secrets,
                Some(Arc::new(human_handler)),
                Some(inputs.session_writes),
            );
            (Arc::new(classifier.unless_away(away)), receiver)
        }
        PermissionMode::AllowEdits => {
            let (handler, receiver) = channel();
            let handler = remember_allowed_workspace_writes(
                Arc::new(handler),
                inputs.session_writes,
                crate::permission_policy::WriteAuthority::Human,
            );
            (handler, receiver)
        }
        PermissionMode::Supervised | PermissionMode::Bypass => {
            let (handler, receiver) = channel();
            (Arc::new(handler), receiver)
        }
        PermissionMode::Plan => {
            return SessionApproval {
                session: None,
                receiver: None,
            };
        }
    };
    SessionApproval {
        session: Some(ApprovalSession::from_shared(handler)),
        receiver: Some(receiver),
    }
}

#[cfg(test)]
#[path = "approval_policy_tests.rs"]
mod tests;
