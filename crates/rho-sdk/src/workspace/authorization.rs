//! Capability authorization: policy, hooks, then host approval.
//!
//! This module is the composition root for one authorize call. Approval
//! handlers, remembered decisions, and audit records live in [`super::approval`];
//! hooks supply only a deny-only gate. Keeping that wiring here stops
//! `approval.rs` from owning the whole pipeline.

use std::{
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::hooks::{HookDecision, HookPolicyOutcome, HookTool, HookWiring, PreToolUseRequest};

use super::{
    approval::{
        ApprovalAuditDecision, ApprovalAuditLog, ApprovalConcurrency, ApprovalContext,
        ApprovalDecision, ApprovalHandler, ApprovalRequest, AuthorizationDenialKind,
        AuthorizationError, AuthorizationOutcome, DenyApprovals, SessionApprovals,
    },
    CapabilityRequest, PolicyDecision, WorkspacePolicy,
};

/// Lazily reads the conversation available to approval handlers for this run.
pub(crate) type LiveHistorySource = Arc<dyn Fn() -> Vec<crate::model::Message> + Send + Sync>;

/// Where one authorization happened, for hook envelope identity.
#[derive(Clone, Default)]
pub(crate) struct AuthorizationScope {
    pub(crate) session_id: crate::SessionId,
    pub(crate) run_id: Option<crate::RunId>,
    pub(crate) workspace_root: Option<PathBuf>,
    pub(crate) live_history: Option<LiveHistorySource>,
}

impl fmt::Debug for AuthorizationScope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AuthorizationScope")
            .field("session_id", &self.session_id)
            .field("run_id", &self.run_id)
            .field("workspace_root", &self.workspace_root)
            .field("live_history", &self.live_history.is_some())
            .finish()
    }
}

impl AuthorizationScope {
    fn workspace_root(&self) -> Option<&Path> {
        self.workspace_root.as_deref()
    }
}

/// Everything one tool invocation needs to authorize a capability.
///
/// Bundled so the authorization call site names one collaborator instead of six
/// positional handles, and so adding the hook gate did not widen every caller.
#[derive(Clone)]
pub(crate) struct AuthorizationServices {
    policy: Arc<dyn WorkspacePolicy>,
    approvals: Arc<dyn ApprovalHandler>,
    remembered: Arc<SessionApprovals>,
    audit: Arc<ApprovalAuditLog>,
    hooks: HookWiring,
    scope: AuthorizationScope,
    /// The runtime's tool text filter, which every call run with these
    /// services passes its progress and result through before hooks, events,
    /// or history see them. Child tool hosts inherit it with the rest.
    text_filter: Option<crate::tool::text_filter::TextFilter>,
}

impl AuthorizationServices {
    pub(crate) fn hooks(&self) -> &HookWiring {
        &self.hooks
    }

    pub(crate) fn new(
        policy: Arc<dyn WorkspacePolicy>,
        approvals: Arc<dyn ApprovalHandler>,
        remembered: Arc<SessionApprovals>,
        audit: Arc<ApprovalAuditLog>,
        hooks: HookWiring,
        scope: AuthorizationScope,
    ) -> Self {
        Self {
            policy,
            approvals,
            remembered,
            audit,
            hooks,
            scope,
            text_filter: None,
        }
    }

    /// These services with the runtime's tool text filter, if it has one.
    pub(crate) fn with_text_filter(
        mut self,
        text_filter: Option<crate::tool::text_filter::TextFilter>,
    ) -> Self {
        self.text_filter = text_filter;
        self
    }

    pub(crate) fn text_filter(&self) -> Option<&crate::tool::text_filter::TextFilter> {
        self.text_filter.as_ref()
    }

    /// Denies every capability and consults no hook. Used by hosts that build a
    /// bare [`ToolContext`](crate::tool::ToolContext).
    pub(crate) fn denied() -> Self {
        Self::new(
            Arc::new(super::DenyAllPolicy),
            Arc::new(DenyApprovals),
            Arc::default(),
            Arc::default(),
            HookWiring::default(),
            AuthorizationScope::default(),
        )
    }

    pub(crate) fn audit(&self) -> &Arc<ApprovalAuditLog> {
        &self.audit
    }

    pub(crate) fn approval_session(&self) -> super::ApprovalSession {
        super::ApprovalSession::from_parts(
            Arc::clone(&self.approvals),
            Arc::clone(&self.remembered),
            Arc::clone(&self.audit),
        )
    }

    pub(crate) fn session_id(&self) -> &crate::SessionId {
        &self.scope.session_id
    }

    /// Root host calls get an identity; nested calls retain the active run.
    pub(crate) fn for_call(&self) -> Self {
        let mut services = self.clone();
        services.scope.run_id.get_or_insert_with(crate::RunId::new);
        services
    }

    pub(crate) fn after_tool_use(
        &self,
        tool_name: &str,
        call_id: &crate::ToolCallId,
        result: &Result<crate::tool::ToolOutput, crate::tool::ToolError>,
        elapsed: std::time::Duration,
        capability: Option<&CapabilityRequest>,
    ) {
        let outcome = match result {
            Ok(output) => crate::hooks::ToolOutcomeRef::Completed(output),
            Err(error) => crate::hooks::ToolOutcomeRef::Failed(error.kind(), error.message()),
        };
        self.hooks.observe_after_tool_use(
            crate::hooks::HookToolIdentity {
                session_id: Some(self.session_id()),
                run_id: self.scope.run_id.as_ref(),
                workspace_root: self.scope.workspace_root(),
                tool_name,
                call_id,
            },
            outcome,
            Some(elapsed.as_millis() as u64),
            capability,
        );
    }

    fn approval_context(&self, cancellation: crate::CancellationToken) -> ApprovalContext {
        // Supervised and other context-blind handlers must not pay for a
        // conversation copy on every prompt.
        let history = if self.approvals.reads_live_history() {
            self.scope
                .live_history
                .as_ref()
                .map_or_else(Vec::new, |source| source())
        } else {
            Vec::new()
        };
        ApprovalContext::new(self.session_id().clone(), cancellation, history)
    }
}

impl fmt::Debug for AuthorizationServices {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AuthorizationServices")
            .field("policy", &self.policy)
            .field("approvals", &self.approvals)
            .field("hooks", &self.hooks)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
pub(crate) async fn authorize(
    services: &AuthorizationServices,
    request: CapabilityRequest,
) -> Result<AuthorizationOutcome, AuthorizationError> {
    authorize_for_call(services, request, None, crate::CancellationToken::new()).await
}

/// Resolves one capability request through policy, hooks, and host approval.
///
/// Order is fixed and observable: host policy decides first, a trusted deny-only
/// hook may then narrow an `Allow` or `RequireApproval` to a denial, and only
/// after that does the host get prompted. A hook therefore never sees a request
/// policy already denied, and a denial never reaches an approval prompt.
pub(crate) async fn authorize_for_call(
    services: &AuthorizationServices,
    request: CapabilityRequest,
    tool_call_id: Option<&crate::ToolCallId>,
    cancellation: crate::CancellationToken,
) -> Result<AuthorizationOutcome, AuthorizationError> {
    let capability = request.kind();
    let audit = &services.audit;

    let policy = services.policy.evaluate(&request);
    let policy = match (&policy, request.command_restriction()) {
        (PolicyDecision::Deny { .. }, _) | (_, None) => policy,
        (_, Some(crate::CommandRestriction::Stop(reason))) => PolicyDecision::Deny {
            reason: reason.clone(),
        },
        (PolicyDecision::Allow, Some(crate::CommandRestriction::Ask { .. })) => {
            PolicyDecision::RequireApproval {
                reason: String::new(),
            }
        }
        (PolicyDecision::RequireApproval { .. }, Some(crate::CommandRestriction::Ask { .. })) => {
            policy
        }
    };
    match policy {
        PolicyDecision::Deny { reason } => {
            audit.record(capability, ApprovalAuditDecision::DeniedByPolicy);
            Err(AuthorizationError::denied(
                AuthorizationDenialKind::Policy,
                capability,
                reason,
            ))
        }
        PolicyDecision::Allow => {
            deny_if_hooked(services, &request, HookPolicyOutcome::Allow, tool_call_id).await?;
            Ok(AuthorizationOutcome::AllowedByPolicy)
        }
        PolicyDecision::RequireApproval { reason } => {
            deny_if_hooked(
                services,
                &request,
                HookPolicyOutcome::RequireApproval,
                tool_call_id,
            )
            .await?;
            prompt_for_approval(
                services,
                request,
                capability,
                reason,
                tool_call_id,
                cancellation,
            )
            .await
        }
    }
}

async fn deny_if_hooked(
    services: &AuthorizationServices,
    request: &CapabilityRequest,
    policy: HookPolicyOutcome,
    tool_call_id: Option<&crate::ToolCallId>,
) -> Result<(), AuthorizationError> {
    match consult_pre_tool_gate(services, request, policy, tool_call_id).await {
        HookDecision::Continue => Ok(()),
        HookDecision::Deny { reason } => {
            services
                .audit
                .record(request.kind(), ApprovalAuditDecision::DeniedByHook);
            Err(AuthorizationError::denied(
                AuthorizationDenialKind::Hook,
                request.kind(),
                reason,
            ))
        }
    }
}

async fn prompt_for_approval(
    services: &AuthorizationServices,
    request: CapabilityRequest,
    capability: super::CapabilityKind,
    reason: String,
    tool_call_id: Option<&crate::ToolCallId>,
    cancellation: crate::CancellationToken,
) -> Result<AuthorizationOutcome, AuthorizationError> {
    let remembered = &services.remembered;
    let audit = &services.audit;

    if remembered.contains(&request) {
        audit.record(
            capability,
            ApprovalAuditDecision::AllowedByRememberedApproval,
        );
        return Ok(AuthorizationOutcome::AllowedByRememberedApproval);
    }

    // A serial handler gets only the miss path serialized, so a concurrent
    // identical waiter observes AllowForSession recorded by the first
    // prompt. Remembered hits above stay concurrent. AllowOnce/Deny still
    // re-prompt after the holder finishes because nothing is remembered for
    // them. A concurrent handler orders its own prompts.
    let _gate = match services.approvals.concurrency() {
        ApprovalConcurrency::Serial => {
            let gate = remembered.approval_gate().lock().await;
            if remembered.contains(&request) {
                audit.record(
                    capability,
                    ApprovalAuditDecision::AllowedByRememberedApproval,
                );
                return Ok(AuthorizationOutcome::AllowedByRememberedApproval);
            }
            Some(gate)
        }
        ApprovalConcurrency::Concurrent => None,
    };
    let reason = match request.purpose() {
        None => reason,
        Some(purpose) if reason.is_empty() => purpose.to_owned(),
        Some(purpose) => format!("{purpose} ({reason})"),
    };
    let reason = match request.command_restriction() {
        Some(crate::CommandRestriction::Ask { reason: guard, .. }) if !reason.is_empty() => {
            format!("{guard}\n{reason}")
        }
        Some(crate::CommandRestriction::Ask { reason: guard, .. }) => guard.clone(),
        _ => reason,
    };
    let approval_request = ApprovalRequest::new(request.clone(), reason)
        .with_tool_call_id(tool_call_id.cloned())
        .with_context(services.approval_context(cancellation));
    match services.approvals.request(approval_request).await {
        ApprovalDecision::AllowOnce => {
            audit.record(capability, ApprovalAuditDecision::AllowedOnce);
            Ok(AuthorizationOutcome::AllowedOnce)
        }
        ApprovalDecision::AllowForSession => {
            remembered.remember(request);
            audit.record(capability, ApprovalAuditDecision::AllowedForSession);
            Ok(AuthorizationOutcome::AllowedForSession)
        }
        ApprovalDecision::Deny { reason } => {
            audit.record(capability, ApprovalAuditDecision::DeniedByHost);
            Err(AuthorizationError::denied(
                AuthorizationDenialKind::Host,
                capability,
                reason,
            ))
        }
    }
}

/// Builds a `before_tool_use` envelope only when the installed gate may care.
async fn consult_pre_tool_gate(
    services: &AuthorizationServices,
    request: &CapabilityRequest,
    policy: HookPolicyOutcome,
    tool_call_id: Option<&crate::ToolCallId>,
) -> HookDecision {
    let hooks = &services.hooks;
    let Some(gate) = hooks.gate() else {
        return HookDecision::Continue;
    };

    let applies = |source| gate.applies_to_tool(HookTool::source_name(source));
    if !applies(request.source()) && !request.legacy_hook_source().is_some_and(applies) {
        return HookDecision::Continue;
    }

    let scope = &services.scope;
    let builder = hooks.builder(
        Some(services.session_id()),
        scope.run_id.as_ref(),
        scope.workspace_root(),
    );
    let tool_call_id = tool_call_id.map(|id| id.as_str());
    let legacy = request.legacy_hook_source().map(|source| {
        builder
            .clone()
            .finish_before_tool_use(request, source, tool_call_id, policy)
    });
    hooks
        .evaluate_pre_tool_use(PreToolUseRequest::new(
            builder.finish_before_tool_use(request, request.source(), tool_call_id, policy),
            legacy,
            policy,
        ))
        .await
}
