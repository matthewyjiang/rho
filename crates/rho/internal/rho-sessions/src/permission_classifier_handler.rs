use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, RwLock},
};

use rho_sdk::{
    ApprovalConcurrency, ApprovalDecision, ApprovalFuture, ApprovalHandler, ApprovalRequest,
    ProviderRequestUsageRecording,
};

use crate::{
    config::Config,
    permission_classifier::{classify_capability_request, ClassifierVerdict, ClassifyRequest},
    permission_policy::{Away, SessionWriteLog, WriteAuthority},
};

/// Consecutive classifier denials before Auto escalates to a human (or cancels
/// headless). Lives next to the streak counter that enforces it.
pub(crate) const CONSECUTIVE_DENY_ESCALATION: u32 = 3;

/// Total classifier denials in one run before Auto escalates to a human (or
/// cancels headless). Like the consecutive limit, it stops a runaway loop: an
/// agent that keeps probing around denials never grinds on forever, even when
/// occasional allows break the streak.
pub(crate) const TOTAL_DENY_ESCALATION: u32 = 20;

/// What the model reads when a step would need a human who is away.
const NOBODY_THERE: &str = "nobody is there to approve this; do without it, or say in your last message what you could not do";

type ClassifyFuture = Pin<Box<dyn Future<Output = ClassifierVerdict> + Send>>;
pub(crate) type ClassifyFn =
    Arc<dyn Fn(ClassificationInput) -> ClassifyFuture + Send + Sync + 'static>;

pub(crate) struct ClassificationInput {
    pub(crate) config: Config,
    /// Shared so the handler gets the request back to escalate it when the
    /// verdict lands after the deny budget is spent.
    pub(crate) request: Arc<ApprovalRequest>,
    pub(crate) workspace_path: PathBuf,
    pub(crate) usage_recording: ProviderRequestUsageRecording,
    /// The credentials of the session whose requests are classified.
    pub(crate) credentials: Arc<dyn rho_providers::credentials::CredentialStore>,
    /// The variables that hold the secrets the session's commands have now.
    pub(crate) secret_names: Vec<crate::session_secrets::EnvName>,
}

/// Approval handler that classifies Auto-mode capability requests.
///
/// History and cancellation come from [`ApprovalRequest::context`]. The only
/// mutable run state is the deny budget, which [`Self::isolate`] resets so
/// concurrent workflow agents do not share it.
///
/// Requests arrive concurrently ([`ApprovalConcurrency::Concurrent`]), so
/// parallel tool calls are classified at once instead of queueing behind each
/// other's review. Verdicts settle into the budget in completion order, as if
/// the requests had run one after another in that order, and escalations to
/// the human go one at a time.
pub struct ClassifierApprovalHandler {
    config: RwLock<Config>,
    workspace_path: PathBuf,
    usage_recording: ProviderRequestUsageRecording,
    /// The session's credentials, which the classifier's models sign in with.
    credentials: Arc<dyn rho_providers::credentials::CredentialStore>,
    /// The session's secrets, whose names each classification reads.
    secrets: crate::session_environment::SecretsView,
    classifier: ClassifyFn,
    inner: Option<Arc<dyn ApprovalHandler>>,
    /// Whether the human behind `inner` is away, so none is asked.
    away: Away,
    session_writes: Option<SessionWriteLog>,
    budget: Mutex<DenyBudget>,
    /// Held while a request is escalated, so the human sees one prompt at a
    /// time and a waiter can see the budget that answer, or a denial while
    /// they are away, reset.
    escalation: tokio::sync::Mutex<()>,
}

/// Classifier denials counted toward escalating to a human (or cancelling
/// headless).
#[derive(Default)]
struct DenyBudget {
    consecutive: u32,
    total: u32,
}

impl DenyBudget {
    /// True once either limit is reached. Stays true until a human answers or,
    /// for a streak, [`Self::deny_away`], because [`Self::settle`] records
    /// nothing once spent.
    fn is_spent(&self) -> bool {
        self.consecutive >= CONSECUTIVE_DENY_ESCALATION || self.total >= TOTAL_DENY_ESCALATION
    }

    /// Records `verdict`, or returns false when the budget is already spent
    /// and the request that produced it must escalate instead.
    fn settle(&mut self, verdict: &ClassifierVerdict) -> bool {
        if self.is_spent() {
            return false;
        }
        match verdict {
            ClassifierVerdict::Allow => self.consecutive = 0,
            ClassifierVerdict::Deny { .. } => {
                self.consecutive += 1;
                self.total += 1;
            }
        }
        true
    }

    /// Records a denial given because the human is away, and returns the total.
    /// The streak starts anew, so other steps can go on; the total never does.
    fn deny_away(&mut self) -> u32 {
        self.consecutive = 0;
        self.total += 1;
        self.total
    }
}

impl ClassifierApprovalHandler {
    pub(crate) fn new(
        config: Config,
        workspace_path: PathBuf,
        usage_recording: ProviderRequestUsageRecording,
        credentials: Arc<dyn rho_providers::credentials::CredentialStore>,
        secrets: crate::session_environment::SecretsView,
        inner: Option<Arc<dyn ApprovalHandler>>,
        session_writes: Option<SessionWriteLog>,
    ) -> Self {
        Self {
            config: RwLock::new(config),
            workspace_path,
            usage_recording,
            credentials,
            secrets,
            classifier: default_classifier(),
            inner,
            away: Away::default(),
            session_writes,
            budget: Mutex::default(),
            escalation: tokio::sync::Mutex::default(),
        }
    }

    /// This, asking its human nothing while they are `away`.
    pub(crate) fn unless_away(mut self, away: Away) -> Self {
        self.away = away;
        self
    }

    /// Shared Auto classifier over an optional human escalator. `secrets`
    /// are the session's, whose names it tells the classifier.
    pub(crate) fn shared(
        config: Config,
        workspace_path: PathBuf,
        usage_recording: ProviderRequestUsageRecording,
        credentials: Arc<dyn rho_providers::credentials::CredentialStore>,
        secrets: crate::session_environment::SecretsView,
        human: Option<Arc<dyn ApprovalHandler>>,
        session_writes: Option<SessionWriteLog>,
    ) -> Arc<Self> {
        Arc::new(Self::new(
            config,
            workspace_path,
            usage_recording,
            credentials,
            secrets,
            human,
            session_writes,
        ))
    }

    #[cfg(test)]
    pub(crate) fn for_tests(
        classifier: ClassifyFn,
        inner: Option<Arc<dyn ApprovalHandler>>,
    ) -> Self {
        Self {
            config: RwLock::new(Config::default()),
            workspace_path: PathBuf::from("/workspace"),
            usage_recording: ProviderRequestUsageRecording::default(),
            credentials: Arc::new(crate::credential_store::AppCredentialStore),
            secrets: Default::default(),
            classifier,
            inner,
            away: Away::default(),
            session_writes: None,
            budget: Mutex::default(),
            escalation: tokio::sync::Mutex::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_secrets(mut self, secrets: crate::session_environment::SecretsView) -> Self {
        self.secrets = secrets;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_session_writes(mut self, session_writes: SessionWriteLog) -> Self {
        self.session_writes = Some(session_writes);
        self
    }

    /// Clones classifier config for an isolated agent/command run.
    ///
    /// The deny counters reset so concurrent workflow nodes cannot escalate each
    /// other. History and cancellation stay request-scoped via
    /// [`ApprovalRequest::context`]. Remembered writes stay on this handler's
    /// log; distinct runs should use [`Self::isolate_for_run`] so they record
    /// into the log their workspace policy consults.
    pub(crate) fn isolate(self: &Arc<Self>) -> Arc<Self> {
        self.clone_with_reset_streak(self.session_writes.clone(), self.secrets.clone())
    }

    /// Isolates a template onto a distinct run's write log and secrets.
    ///
    /// The deny streak still resets. Classifier allows and human escalations
    /// record into `session_writes` instead of the template's log, which is
    /// often absent or owned by a different session, and classifications
    /// name the run's `secrets`, not the template's.
    pub(crate) fn isolate_for_run(
        self: &Arc<Self>,
        session_writes: SessionWriteLog,
        secrets: crate::session_environment::SecretsView,
    ) -> Arc<Self> {
        self.clone_with_reset_streak(Some(session_writes), secrets)
    }

    fn clone_with_reset_streak(
        self: &Arc<Self>,
        session_writes: Option<SessionWriteLog>,
        secrets: crate::session_environment::SecretsView,
    ) -> Arc<Self> {
        let config = self
            .config
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        Arc::new(Self {
            config: RwLock::new(config),
            workspace_path: self.workspace_path.clone(),
            usage_recording: self.usage_recording.clone(),
            credentials: Arc::clone(&self.credentials),
            secrets,
            classifier: Arc::clone(&self.classifier),
            inner: self.inner.clone(),
            away: self.away.clone(),
            session_writes,
            budget: Mutex::default(),
            escalation: tokio::sync::Mutex::default(),
        })
    }

    fn input_for(&self, request: Arc<ApprovalRequest>) -> ClassificationInput {
        let config = self
            .config
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        ClassificationInput {
            config,
            request,
            workspace_path: self.workspace_path.clone(),
            usage_recording: self.usage_recording.clone(),
            credentials: Arc::clone(&self.credentials),
            secret_names: self.secrets.names(),
        }
    }

    fn budget(&self) -> MutexGuard<'_, DenyBudget> {
        self.budget
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Escalates `request` if the budget is still spent once it is this
    /// request's turn to escalate.
    async fn escalate_while_spent(&self, request: ApprovalRequest) -> Escalation {
        let _escalation = self.escalation.lock().await;
        if !self.budget().is_spent() {
            return Escalation::BudgetReset(Box::new(request));
        }
        if self.away.is_now() {
            let denied = self.budget().deny_away();
            // Once the total is spent all is denied. The run gets a streak's
            // length of such denials to finish by itself.
            if denied >= TOTAL_DENY_ESCALATION + CONSECUTIVE_DENY_ESCALATION {
                request.context().cancellation().cancel();
            }
            let reason = if denied < TOTAL_DENY_ESCALATION {
                NOBODY_THERE.to_owned()
            } else {
                format!("nobody is there to approve this, and after {TOTAL_DENY_ESCALATION} denied steps no other that needs approval can run; write your last message now and say what you could not do")
            };
            return Escalation::Decided(ApprovalDecision::Deny { reason });
        }
        let decision = self.escalate_or_deny_headless(request).await;
        if self.inner.is_some() {
            *self.budget() = DenyBudget::default();
        }
        Escalation::Decided(decision)
    }

    /// The decision for a verdict the budget recorded.
    fn decide(&self, verdict: ClassifierVerdict, request: &ApprovalRequest) -> ApprovalDecision {
        match verdict {
            ClassifierVerdict::Allow => {
                if let Some(writes) = &self.session_writes {
                    writes.remember(request.capability(), WriteAuthority::Classifier);
                }
                ApprovalDecision::AllowOnce
            }
            ClassifierVerdict::Deny { reason } => ApprovalDecision::Deny {
                reason: deny_and_continue_reason(reason),
            },
        }
    }

    async fn escalate_or_deny_headless(&self, request: ApprovalRequest) -> ApprovalDecision {
        let Some(inner) = &self.inner else {
            request.context().cancellation().cancel();
            return ApprovalDecision::Deny {
                reason: format!(
                    "permission classifier denied {CONSECUTIVE_DENY_ESCALATION} consecutive or {TOTAL_DENY_ESCALATION} total requests and no human approval handler is available"
                ),
            };
        };
        let capability = request.capability().clone();
        let decision = inner.request(request).await;
        if matches!(
            decision,
            ApprovalDecision::AllowOnce | ApprovalDecision::AllowForSession
        ) {
            if let Some(writes) = &self.session_writes {
                writes.remember(&capability, WriteAuthority::Human);
            }
        }
        decision
    }
}

/// What [`ClassifierApprovalHandler::escalate_while_spent`] did.
enum Escalation {
    Decided(ApprovalDecision),
    /// A human answer, or a denial while they are away, reset the budget while
    /// the request waited its turn, so it goes back to classification. Boxed
    /// because a request is far larger than a decision, and this path is rare.
    BudgetReset(Box<ApprovalRequest>),
}

impl ApprovalHandler for ClassifierApprovalHandler {
    fn request<'a>(&'a self, request: ApprovalRequest) -> ApprovalFuture<'a> {
        Box::pin(async move {
            if request.capability().command_restriction().is_some() {
                if let Some(human) = &self.inner {
                    if !self.away.is_now() {
                        return human.request(request).await;
                    }
                }
                return rho_sdk::DenyApprovals.request(request).await;
            }
            let mut request = request;
            // A request that arrives after the budget is spent skips the
            // classifier.
            if self.budget().is_spent() {
                match self.escalate_while_spent(request).await {
                    Escalation::Decided(decision) => return decision,
                    Escalation::BudgetReset(returned) => request = *returned,
                }
            }

            let shared = Arc::new(request);
            let verdict = (self.classifier)(self.input_for(Arc::clone(&shared))).await;
            let mut request = Arc::try_unwrap(shared).unwrap_or_else(|shared| (*shared).clone());
            // A verdict that lands after concurrent denials spent the budget
            // escalates like a request that arrives after them, so a late
            // allow cannot reset a streak that was already due.
            loop {
                if self.budget().settle(&verdict) {
                    return self.decide(verdict, &request);
                }
                match self.escalate_while_spent(request).await {
                    Escalation::Decided(decision) => return decision,
                    Escalation::BudgetReset(returned) => request = *returned,
                }
            }
        })
    }

    fn reads_live_history(&self) -> bool {
        true
    }

    fn concurrency(&self) -> ApprovalConcurrency {
        ApprovalConcurrency::Concurrent
    }
}

fn default_classifier() -> ClassifyFn {
    Arc::new(|input: ClassificationInput| {
        Box::pin(async move {
            let context = input.request.context();
            classify_capability_request(
                &input.config,
                input.credentials,
                ClassifyRequest {
                    history: context.history(),
                    pending: &input.request,
                    cancellation: context.cancellation().clone(),
                    session_id: context.session_id(),
                    workspace_path: &input.workspace_path,
                    usage_recording: input.usage_recording,
                    secret_names: &input.secret_names,
                },
            )
            .await
        })
    })
}

fn deny_and_continue_reason(reason: impl std::fmt::Display) -> String {
    format!(
        "permission classifier denied this request: {reason}; find a safer path; do not route around this block"
    )
}

#[cfg(test)]
#[path = "permission_classifier_handler_tests.rs"]
mod tests;
