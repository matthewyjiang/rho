use std::{
    num::NonZeroUsize,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use pretty_assertions::assert_eq;
use proptest::prelude::*;
use tempfile::TempDir;

use super::{
    approval_channel, authorize, authorize_for_call, ApprovalAuditDecision, ApprovalAuditLog,
    ApprovalConcurrency, ApprovalDecision, ApprovalFuture, ApprovalHandler, ApprovalRequest,
    AuthorizationServices, CapabilityKind, CapabilityOperation, CapabilityRequest,
    CapabilitySource, DenyAllPolicy, DenyApprovals, NetworkTarget, PathScope, PolicyDecision,
    ProcessEnvironment, ProcessExecution, ProcessInvocation, ProcessOutputLimits,
    ScopedWorkspacePolicy, SessionApprovals, Workspace, WorkspacePathErrorKind, WorkspacePathState,
    WorkspacePolicy,
};
use crate::CancellationToken;

fn open_cancellation() -> CancellationToken {
    CancellationToken::new()
}

/// Bundles the collaborators an authorization needs, with hooks left out so
/// these tests exercise policy and approval composition on its own.
fn services(
    policy: &Arc<dyn WorkspacePolicy>,
    approvals: &Arc<dyn ApprovalHandler>,
    remembered: &Arc<SessionApprovals>,
    audit: &Arc<ApprovalAuditLog>,
) -> AuthorizationServices {
    AuthorizationServices::new(
        Arc::clone(policy),
        Arc::clone(approvals),
        Arc::clone(remembered),
        Arc::clone(audit),
        /* hooks */ Default::default(),
        /* scope */ Default::default(),
    )
}

fn source(name: &str) -> CapabilitySource {
    CapabilitySource::built_in_tool(name)
}

fn read_request(path: impl Into<PathBuf>) -> CapabilityRequest {
    CapabilityRequest::read_path(path, PathScope::PrimaryWorkspace, source("read_file"))
}

fn process_request(command: &str) -> CapabilityRequest {
    CapabilityRequest::process(
        ProcessExecution::new(
            "/workspace",
            ProcessInvocation::shell_from_path("bash", vec!["-lc".into()], command),
            ProcessEnvironment::InheritAll,
            ProcessOutputLimits::new(4096, Some(Duration::from_secs(30))),
        ),
        source("bash"),
    )
}

#[test]
fn workspace_defines_absolute_parent_missing_and_platform_path_behavior() {
    assert_eq!(
        Workspace::new("relative").unwrap_err().kind(),
        WorkspacePathErrorKind::RootNotAbsolute
    );
    let root = TempDir::new().unwrap();
    let workspace = Workspace::new(root.path()).unwrap();

    assert_eq!(
        workspace.resolve("src/lib.rs").unwrap(),
        workspace.root().join("src/lib.rs")
    );
    assert_eq!(
        workspace.resolve("../secret").unwrap_err().kind(),
        WorkspacePathErrorKind::ParentTraversal
    );
    assert_eq!(
        workspace
            .resolve(root.path().with_extension("outside"))
            .unwrap_err()
            .kind(),
        WorkspacePathErrorKind::OutsideGrantedRoots
    );
    assert_eq!(
        workspace.resolve_for_read("missing").unwrap_err().kind(),
        WorkspacePathErrorKind::Missing
    );
    let missing = workspace.resolve_for_write("new/child.txt").unwrap();
    assert_eq!(missing.state(), WorkspacePathState::MissingWriteTarget);
    assert_eq!(missing.scope(), &PathScope::PrimaryWorkspace);
    assert!(Workspace::new(root.path().join("missing")).is_err());

    #[cfg(unix)]
    assert_eq!(
        workspace
            .resolve(PathBuf::from("bad\0path"))
            .unwrap_err()
            .kind(),
        WorkspacePathErrorKind::InvalidPlatformPath
    );
}

proptest! {
    #[test]
    fn any_parent_component_is_rejected(
        prefix in prop::collection::vec("[a-zA-Z0-9_-]{1,12}", 0..5),
        suffix in prop::collection::vec("[a-zA-Z0-9_-]{1,12}", 0..5),
    ) {
        let root = TempDir::new().unwrap();
        let workspace = Workspace::new(root.path()).unwrap();
        let mut path = PathBuf::new();
        path.extend(prefix);
        path.push("..");
        path.extend(suffix);
        prop_assert_eq!(
            workspace.resolve(path).unwrap_err().kind(),
            WorkspacePathErrorKind::ParentTraversal
        );
    }
}

#[test]
fn unrestricted_file_access_resolves_reads_and_writes_outside_workspace() {
    let parent = TempDir::new().unwrap();
    let root = parent.path().join("workspace");
    let outside = parent.path().join("outside");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let existing = outside.join("existing.txt");
    std::fs::write(&existing, "outside").unwrap();
    let workspace = Workspace::new(&root)
        .unwrap()
        .with_unrestricted_file_access();

    let read = workspace
        .resolve_for_read("../outside/existing.txt")
        .unwrap();
    let write = workspace
        .resolve_for_write(outside.join("new.txt"))
        .unwrap();

    assert!(workspace.has_unrestricted_file_access());
    assert_eq!(read.scope(), &PathScope::UnrestrictedFilesystem);
    assert_eq!(write.scope(), &PathScope::UnrestrictedFilesystem);

    let request =
        CapabilityRequest::read_path(read.path(), read.scope().clone(), source("read_file"));
    assert!(matches!(
        ScopedWorkspacePolicy::new()
            .allow_read_paths()
            .evaluate(&request),
        PolicyDecision::Deny { .. }
    ));
    assert_eq!(
        ScopedWorkspacePolicy::new()
            .allow_read_paths()
            .allow_outside_workspace_paths()
            .evaluate(&request),
        PolicyDecision::Allow
    );
}

/// `path`, on a drive, as this machine's own share of that drive has it.
#[cfg(windows)]
fn shared(path: &std::path::Path) -> PathBuf {
    let path = std::fs::canonicalize(path).unwrap();
    let path = path.to_str().unwrap().trim_start_matches(r"\\?\");
    let (drive, rest) = path.split_once(':').unwrap();
    PathBuf::from(format!(r"\\localhost\{drive}${rest}"))
}

// Covers: a workspace without network paths taking one outside the project and
// its added folders, or refusing one inside. The share is Windows' own of this
// machine's drive, `C$`, which takes an administrator.
// Owner: workspace paths, on Windows.
#[cfg(windows)]
#[test]
fn network_paths_resolve_only_inside_the_workspace() {
    use std::path::Path;

    let project = TempDir::new().unwrap();
    let other = TempDir::new().unwrap();
    for dir in [&project, &other] {
        std::fs::write(dir.path().join("a.txt"), "a").unwrap();
    }
    let there = shared(other.path()).join("a.txt");
    let missing = shared(other.path()).join("missing.txt");
    let anywhere = |root: &Path| {
        Workspace::new(root)
            .unwrap()
            .with_unrestricted_file_access()
    };
    let local = anywhere(project.path());

    let resolved = local.resolve_for_read(&there).unwrap();
    let local = local.without_network_paths();
    let refused = Err(WorkspacePathErrorKind::OutsideGrantedRoots);
    for path in [&there, &missing] {
        for answer in [local.resolve_for_read(path), local.resolve_for_write(path)] {
            assert_eq!(answer.map_err(|error| error.kind()), refused, "{path:?}");
        }
    }
    // One authorized as it resolved, as through a mapped drive, stays so.
    local.revalidate(&resolved).unwrap();
    local.resolve_for_read(other.path().join("a.txt")).unwrap();

    let project = shared(project.path());
    let on_share = anywhere(&project)
        .with_granted_root(shared(other.path()))
        .unwrap()
        .without_network_paths();
    for path in [
        PathBuf::from("a.txt"),
        project.join("a.txt"),
        on_share.root().join("a.txt"),
        there,
    ] {
        on_share
            .resolve_for_read(&path)
            .unwrap_or_else(|error| panic!("{path:?}: {error}"));
    }
}

#[cfg(unix)]
#[test]
fn symlinks_require_deliberate_outside_root_grants_and_policy_grants() {
    use std::os::unix::fs::symlink;

    let root = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    std::fs::write(outside.path().join("secret"), "secret").unwrap();
    symlink(outside.path(), root.path().join("escape")).unwrap();

    let workspace = Workspace::new(root.path()).unwrap();
    assert_eq!(
        workspace
            .resolve_for_read("escape/secret")
            .unwrap_err()
            .kind(),
        WorkspacePathErrorKind::OutsideGrantedRoots
    );

    let workspace = workspace.with_granted_root(outside.path()).unwrap();
    let resolved = workspace.resolve_for_read("escape/secret").unwrap();
    assert_eq!(
        resolved.scope(),
        &PathScope::GrantedRoot {
            root: std::fs::canonicalize(outside.path()).unwrap(),
        }
    );
    let request = CapabilityRequest::read_path(
        resolved.path(),
        resolved.scope().clone(),
        source("read_file"),
    );
    assert!(matches!(
        ScopedWorkspacePolicy::new()
            .allow_read_paths()
            .evaluate(&request),
        PolicyDecision::Deny { .. }
    ));
    assert_eq!(
        ScopedWorkspacePolicy::new()
            .allow_read_paths()
            .allow_outside_workspace_paths()
            .evaluate(&request),
        PolicyDecision::Allow
    );
}

#[cfg(unix)]
#[test]
fn write_resolution_rejects_broken_symlinks_instead_of_authorizing_them() {
    use std::os::unix::fs::symlink;

    let root = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let missing_outside = outside.path().join("secret.txt");
    symlink(&missing_outside, root.path().join("out")).unwrap();

    let workspace = Workspace::new(root.path()).unwrap();
    assert_eq!(
        workspace.resolve_for_write("out").unwrap_err().kind(),
        WorkspacePathErrorKind::Missing
    );
}

#[cfg(unix)]
#[test]
fn write_resolution_canonicalizes_parent_and_detects_post_approval_change() {
    use std::os::unix::fs::symlink;

    let root = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    std::fs::create_dir(root.path().join("safe")).unwrap();
    let workspace = Workspace::new(root.path()).unwrap();
    let resolved = workspace.resolve_for_write("safe/new.txt").unwrap();
    std::fs::remove_dir(root.path().join("safe")).unwrap();
    symlink(outside.path(), root.path().join("safe")).unwrap();

    assert!(matches!(
        workspace.revalidate(&resolved).unwrap_err().kind(),
        WorkspacePathErrorKind::OutsideGrantedRoots
            | WorkspacePathErrorKind::ChangedAfterAuthorization
    ));
}

#[test]
fn capabilities_are_independent_and_network_urls_are_strict() {
    let policy = ScopedWorkspacePolicy::new()
        .allow_read_paths()
        .allow_skills()
        .allow_network_host("example.com");
    assert_eq!(
        policy.evaluate(&read_request("/workspace/file")),
        PolicyDecision::Allow
    );
    assert_eq!(
        policy.evaluate(&CapabilityRequest::skill("test", None, source("skill"))),
        PolicyDecision::Allow
    );
    for request in [
        CapabilityRequest::write_path(
            "/workspace/file",
            PathScope::PrimaryWorkspace,
            source("write"),
        ),
        process_request("cargo test"),
        CapabilityRequest::instruction_discovery(
            "/workspace/AGENTS.md",
            PathScope::PrimaryWorkspace,
            CapabilitySource::PromptConstruction,
        ),
    ] {
        assert!(matches!(
            policy.evaluate(&request),
            PolicyDecision::Deny { .. }
        ));
    }

    for url in ["https://example.com/path", "https://EXAMPLE.com./path"] {
        assert_eq!(
            policy.evaluate(&CapabilityRequest::network(
                NetworkTarget::Url(url.into()),
                source("fetch_content"),
            )),
            PolicyDecision::Allow
        );
    }
    for url in [
        "https://user:secret@example.com/path",
        "file:///etc/passwd",
        "https://example.com.evil.test/path",
        "not a url",
    ] {
        assert!(matches!(
            policy.evaluate(&CapabilityRequest::network(
                NetworkTarget::Url(url.into()),
                source("fetch_content"),
            )),
            PolicyDecision::Deny { .. }
        ));
    }
}

#[test]
fn default_policy_denies_every_capability_class() {
    let policy = DenyAllPolicy;
    let requests = [
        read_request("/workspace/file"),
        CapabilityRequest::write_path(
            "/workspace/file",
            PathScope::PrimaryWorkspace,
            source("write"),
        ),
        process_request("cargo test"),
        CapabilityRequest::network(NetworkTarget::ToolManaged, source("web_search")),
        CapabilityRequest::skill("test", None, source("skill")),
        CapabilityRequest::instruction_discovery(
            "/workspace/AGENTS.md",
            PathScope::PrimaryWorkspace,
            CapabilitySource::PromptConstruction,
        ),
    ];
    assert_eq!(
        requests.each_ref().map(|request| request.kind()),
        [
            CapabilityKind::Read,
            CapabilityKind::Write,
            CapabilityKind::Process,
            CapabilityKind::Network,
            CapabilityKind::Skill,
            CapabilityKind::InstructionDiscovery,
        ]
    );
    for request in requests {
        assert!(matches!(
            policy.evaluate(&request),
            PolicyDecision::Deny { .. }
        ));
    }
}

#[test]
fn structured_process_context_never_requires_shell_parsing() {
    let request = process_request("printf '%s' '$TOKEN; rm -rf -- /'");
    let CapabilityOperation::ExecuteProcess(execution) = request.operation() else {
        panic!("expected process operation");
    };
    assert_eq!(
        execution.working_directory(),
        std::path::Path::new("/workspace")
    );
    assert_eq!(
        execution.invocation().executable_path(),
        std::path::Path::new("bash")
    );
    assert_eq!(execution.invocation().arguments(), ["-lc"]);
    assert_eq!(
        execution.invocation().shell_command(),
        Some("printf '%s' '$TOKEN; rm -rf -- /'")
    );
    assert_eq!(execution.environment(), &ProcessEnvironment::InheritAll);
    assert_eq!(execution.output_limits().max_output_bytes(), 4096);
    assert!(!format!("{request:?}").contains("$TOKEN"));
}

#[derive(Debug)]
struct RecordingApproval {
    requests: Mutex<Vec<ApprovalRequest>>,
    decision: ApprovalDecision,
}

impl ApprovalHandler for RecordingApproval {
    fn request<'a>(&'a self, request: ApprovalRequest) -> ApprovalFuture<'a> {
        Box::pin(async move {
            self.requests
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(request);
            self.decision.clone()
        })
    }
}

#[tokio::test]
async fn remembered_approval_matches_only_the_exact_session_request() {
    let policy: Arc<dyn WorkspacePolicy> = Arc::new(
        ScopedWorkspacePolicy::new()
            .allow_processes()
            .require_process_approval(),
    );
    let approvals = Arc::new(RecordingApproval {
        requests: Mutex::new(Vec::new()),
        decision: ApprovalDecision::AllowForSession,
    });
    let erased: Arc<dyn ApprovalHandler> = approvals.clone();
    let remembered = Arc::new(SessionApprovals::default());
    let audit = Arc::new(ApprovalAuditLog::default());
    let request = process_request("cargo test");
    let call_id = crate::ToolCallId::from_string("approval-call").unwrap();

    let first = authorize_for_call(
        &services(&policy, &erased, &remembered, &audit),
        request.clone(),
        Some(&call_id),
        open_cancellation(),
    )
    .await
    .unwrap();
    let repeated = authorize(&services(&policy, &erased, &remembered, &audit), request)
        .await
        .unwrap();
    authorize(
        &services(&policy, &erased, &remembered, &audit),
        process_request("cargo test --all"),
    )
    .await
    .unwrap();
    // The same command, for something the first approval didn't say.
    authorize(
        &services(&policy, &erased, &remembered, &audit),
        process_request("cargo test").with_purpose("Every hour"),
    )
    .await
    .unwrap();
    authorize(
        &services(&policy, &erased, &remembered, &audit),
        process_request("cargo test").with_legacy_hook_source(source("old_shell")),
    )
    .await
    .unwrap();

    assert_eq!(first, super::AuthorizationOutcome::AllowedForSession);
    assert_eq!(
        approvals
            .requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())[0]
            .tool_call_id(),
        Some(&call_id)
    );
    assert_eq!(
        repeated,
        super::AuthorizationOutcome::AllowedByRememberedApproval
    );
    let reasons: Vec<_> = approvals
        .requests
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .map(|request| request.reason().to_owned())
        .collect();
    let policy_reason = &reasons[0];
    assert_eq!(
        reasons,
        [
            policy_reason.clone(),
            policy_reason.clone(),
            format!("Every hour ({policy_reason})"),
            policy_reason.clone(),
        ]
    );
    assert_eq!(
        audit
            .snapshot()
            .into_iter()
            .map(|record| record.decision())
            .collect::<Vec<_>>(),
        vec![
            ApprovalAuditDecision::AllowedForSession,
            ApprovalAuditDecision::AllowedByRememberedApproval,
            ApprovalAuditDecision::AllowedForSession,
            ApprovalAuditDecision::AllowedForSession,
            ApprovalAuditDecision::AllowedForSession,
        ]
    );
}

// Covers: a gate filtering only on the old name must still block before approval.
// Owner: SDK authorization.
#[tokio::test]
async fn a_legacy_only_gate_gets_both_views_of_one_request() {
    use crate::hooks::{
        HookDecision, HookGateFuture, HookWiring, PreToolUseGate, PreToolUseRequest,
    };

    struct Gate;
    impl PreToolUseGate for Gate {
        fn applies_to_tool(&self, name: &str) -> bool {
            name == "read"
        }

        fn evaluate(&self, request: PreToolUseRequest) -> HookGateFuture<'_> {
            let legacy = request.legacy_envelope().unwrap();
            assert_eq!(legacy.event_id(), request.envelope().event_id());
            assert_eq!(legacy.payload().tool_name(), Some("read"));
            assert_eq!(request.envelope().payload().tool_name(), Some("read_file"));
            Box::pin(std::future::ready(HookDecision::deny("blocked")))
        }
    }

    let services = AuthorizationServices::new(
        Arc::new(ScopedWorkspacePolicy::new().allow_read_paths()),
        Arc::new(DenyApprovals),
        Arc::default(),
        Arc::default(),
        HookWiring::new(
            /*observer*/ None,
            Some(Arc::new(Gate)),
            Default::default(),
            Default::default(),
        ),
        Default::default(),
    );
    let request = read_request("file");
    authorize(&services, request.clone()).await.unwrap();
    let error = authorize(&services, request.with_legacy_hook_source(source("read")))
        .await
        .unwrap_err();
    assert_eq!(error.kind(), super::AuthorizationDenialKind::Hook);
}

#[tokio::test]
async fn approval_receiver_skips_requests_cancelled_before_host_delivery() {
    let (handler, mut receiver) = approval_channel(NonZeroUsize::new(1).unwrap());
    let stale = tokio::spawn({
        let handler = handler.clone();
        async move {
            handler
                .request(ApprovalRequest::new(
                    process_request("stale"),
                    "approval required",
                ))
                .await
        }
    });
    handler.wait_until_full().await;
    stale.abort();
    assert!(stale.await.unwrap_err().is_cancelled());

    let live = tokio::spawn({
        let handler = handler.clone();
        async move {
            handler
                .request(ApprovalRequest::new(
                    process_request("live"),
                    "approval required",
                ))
                .await
        }
    });
    let mut pending = receiver.recv().await.unwrap();
    assert_eq!(pending.request().capability(), &process_request("live"));
    pending.respond(ApprovalDecision::AllowOnce).unwrap();
    assert_eq!(live.await.unwrap(), ApprovalDecision::AllowOnce);
}

#[tokio::test]
async fn approval_channel_handles_drop_and_exactly_once_response() {
    let (handler, mut receiver) = approval_channel(NonZeroUsize::new(1).unwrap());
    let request = ApprovalRequest::new(process_request("cargo test"), "approval required");
    let waiting = tokio::spawn({
        let handler = handler.clone();
        let request = request.clone();
        async move { handler.request(request).await }
    });
    let mut pending = receiver.recv().await.unwrap();
    assert!(pending.respond(ApprovalDecision::AllowOnce).is_ok());
    assert_eq!(
        pending.respond(ApprovalDecision::AllowOnce),
        Err(ApprovalDecision::AllowOnce)
    );
    assert_eq!(waiting.await.unwrap(), ApprovalDecision::AllowOnce);

    let waiting = tokio::spawn(async move { handler.request(request).await });
    drop(receiver.recv().await.unwrap());
    assert!(matches!(
        waiting.await.unwrap(),
        ApprovalDecision::Deny { reason } if reason.contains("dropped")
    ));
}

#[tokio::test]
async fn no_approval_handler_returns_typed_host_denial() {
    let policy: Arc<dyn WorkspacePolicy> = Arc::new(
        ScopedWorkspacePolicy::new()
            .allow_processes()
            .require_process_approval(),
    );
    let approvals: Arc<dyn ApprovalHandler> = Arc::new(DenyApprovals);
    let error = authorize(
        &services(&policy, &approvals, &Arc::default(), &Arc::default()),
        process_request("cargo test"),
    )
    .await
    .unwrap_err();
    assert_eq!(error.kind(), super::AuthorizationDenialKind::Host);
    assert_eq!(error.capability(), CapabilityKind::Process);
}

#[derive(Debug)]
struct HoldingApproval {
    prompts: Mutex<u32>,
    release: tokio::sync::Notify,
    concurrency: ApprovalConcurrency,
}

impl HoldingApproval {
    fn new(concurrency: ApprovalConcurrency) -> Arc<Self> {
        Arc::new(Self {
            prompts: Mutex::new(0),
            release: tokio::sync::Notify::new(),
            concurrency,
        })
    }
}

impl ApprovalHandler for HoldingApproval {
    fn request<'a>(&'a self, _request: ApprovalRequest) -> ApprovalFuture<'a> {
        Box::pin(async move {
            {
                let mut prompts = self
                    .prompts
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                *prompts += 1;
            }
            // Park until the test releases this prompt so concurrent callers can
            // hit the session gate or the remembered fast path while it is open.
            self.release.notified().await;
            ApprovalDecision::AllowForSession
        })
    }

    fn concurrency(&self) -> ApprovalConcurrency {
        self.concurrency
    }
}

fn prompt_count(approvals: &HoldingApproval) -> u32 {
    *approvals
        .prompts
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

async fn wait_until_prompts(approvals: &HoldingApproval, count: u32) {
    while prompt_count(approvals) < count {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn concurrent_identical_requests_prompt_the_host_once() {
    let policy: Arc<dyn WorkspacePolicy> = Arc::new(
        ScopedWorkspacePolicy::new()
            .allow_processes()
            .require_process_approval(),
    );
    let approvals = HoldingApproval::new(ApprovalConcurrency::Serial);
    let erased: Arc<dyn ApprovalHandler> = approvals.clone();
    let remembered = Arc::new(SessionApprovals::default());
    let audit = Arc::new(ApprovalAuditLog::default());
    let request = process_request("cargo test");
    let services = services(&policy, &erased, &remembered, &audit);

    let (first, second, ()) = tokio::join!(
        authorize_for_call(&services, request.clone(), None, open_cancellation()),
        authorize_for_call(&services, request.clone(), None, open_cancellation()),
        async {
            wait_until_prompts(&approvals, 1).await;
            // First caller is parked in the host prompt and holds the session
            // gate; release so the waiter can re-check remembered approvals.
            approvals.release.notify_one();
        },
    );

    let outcomes = [first.unwrap(), second.unwrap()];
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| { **outcome == super::AuthorizationOutcome::AllowedForSession })
            .count(),
        1
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| {
                **outcome == super::AuthorizationOutcome::AllowedByRememberedApproval
            })
            .count(),
        1
    );
    assert_eq!(prompt_count(&approvals), 1);
}

#[tokio::test]
async fn remembered_approval_stays_concurrent_while_unrelated_prompt_is_held() {
    let policy: Arc<dyn WorkspacePolicy> = Arc::new(
        ScopedWorkspacePolicy::new()
            .allow_processes()
            .require_process_approval(),
    );
    let approvals = HoldingApproval::new(ApprovalConcurrency::Serial);
    let erased: Arc<dyn ApprovalHandler> = approvals.clone();
    let remembered = Arc::new(SessionApprovals::default());
    let audit = Arc::new(ApprovalAuditLog::default());
    let approved = process_request("cargo test");
    let unrelated = process_request("cargo clippy");
    let services = services(&policy, &erased, &remembered, &audit);

    let (seeded, ()) = tokio::join!(
        authorize_for_call(&services, approved.clone(), None, open_cancellation()),
        async {
            wait_until_prompts(&approvals, 1).await;
            approvals.release.notify_one();
        },
    );
    assert_eq!(
        seeded.unwrap(),
        super::AuthorizationOutcome::AllowedForSession
    );
    assert_eq!(prompt_count(&approvals), 1);

    // If the remembered hit took the session gate, this join would deadlock:
    // the unrelated miss holds the gate while parked on the prompt, and the
    // release only runs after the remembered hit completes.
    let (held, remembered_hit) = tokio::join!(
        authorize_for_call(&services, unrelated, None, open_cancellation()),
        async {
            wait_until_prompts(&approvals, 2).await;
            let remembered_hit =
                authorize_for_call(&services, approved, None, open_cancellation()).await;
            approvals.release.notify_one();
            remembered_hit
        },
    );

    assert_eq!(
        remembered_hit.unwrap(),
        super::AuthorizationOutcome::AllowedByRememberedApproval
    );
    assert_eq!(
        held.unwrap(),
        super::AuthorizationOutcome::AllowedForSession
    );
    assert_eq!(prompt_count(&approvals), 2);
}

#[tokio::test]
async fn distinct_approval_misses_both_prompt_under_the_session_gate() {
    let policy: Arc<dyn WorkspacePolicy> = Arc::new(
        ScopedWorkspacePolicy::new()
            .allow_processes()
            .require_process_approval(),
    );
    let approvals = HoldingApproval::new(ApprovalConcurrency::Serial);
    let erased: Arc<dyn ApprovalHandler> = approvals.clone();
    let remembered = Arc::new(SessionApprovals::default());
    let audit = Arc::new(ApprovalAuditLog::default());
    let services = services(&policy, &erased, &remembered, &audit);

    let (first, second, ()) = tokio::join!(
        authorize_for_call(
            &services,
            process_request("cargo test"),
            None,
            open_cancellation()
        ),
        authorize_for_call(
            &services,
            process_request("cargo clippy"),
            None,
            open_cancellation()
        ),
        async {
            wait_until_prompts(&approvals, 1).await;
            // Distinct misses still each prompt; the session gate only orders
            // them. Release the first so the second can enter the miss path.
            approvals.release.notify_one();
            wait_until_prompts(&approvals, 2).await;
            approvals.release.notify_one();
        },
    );

    assert_eq!(
        first.unwrap(),
        super::AuthorizationOutcome::AllowedForSession
    );
    assert_eq!(
        second.unwrap(),
        super::AuthorizationOutcome::AllowedForSession
    );
    assert_eq!(prompt_count(&approvals), 2);
}

// Covers: a concurrent handler (such as an automated classifier) gets every
// miss at once instead of queueing each behind the previous answer.
// Owner: sdk authorization
#[tokio::test]
async fn concurrent_handler_receives_distinct_misses_without_the_session_gate() {
    let policy: Arc<dyn WorkspacePolicy> = Arc::new(
        ScopedWorkspacePolicy::new()
            .allow_processes()
            .require_process_approval(),
    );
    let approvals = HoldingApproval::new(ApprovalConcurrency::Concurrent);
    let erased: Arc<dyn ApprovalHandler> = approvals.clone();
    let remembered = Arc::new(SessionApprovals::default());
    let audit = Arc::new(ApprovalAuditLog::default());
    let services = services(&policy, &erased, &remembered, &audit);

    let (first, second, ()) = tokio::join!(
        authorize_for_call(
            &services,
            process_request("cargo test"),
            None,
            open_cancellation()
        ),
        authorize_for_call(
            &services,
            process_request("cargo clippy"),
            None,
            open_cancellation()
        ),
        async {
            // Under the session gate the second miss never reaches the
            // handler while the first is parked, so this bound fails.
            tokio::time::timeout(Duration::from_secs(5), wait_until_prompts(&approvals, 2))
                .await
                .expect("both misses reach the handler before either is answered");
            approvals.release.notify_waiters();
        },
    );

    assert_eq!(
        [first.unwrap(), second.unwrap()],
        [
            super::AuthorizationOutcome::AllowedForSession,
            super::AuthorizationOutcome::AllowedForSession,
        ]
    );
}
