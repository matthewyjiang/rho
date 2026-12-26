#[cfg(unix)]
use std::path::PathBuf;
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
};

use pretty_assertions::assert_eq;
use rho_sdk::{
    model::{ContentBlock, ModelIdentity, ModelResponse, ToolCall},
    provider::{ScriptedProvider, ScriptedTurn},
    tool::ToolErrorKind,
    CapabilityOperation, CapabilityRequest, ExecutableSelection, NetworkTarget, PathScope,
    PolicyDecision, Rho, RunEvent, ScopedWorkspacePolicy, SessionOptions, ToolCompletion,
    UserInput, Workspace, WorkspacePolicy,
};
use serde_json::json;

use super::*;

#[derive(Clone)]
struct RecordingPolicy {
    inner: ScopedWorkspacePolicy,
    requests: Arc<Mutex<Vec<CapabilityRequest>>>,
}

impl RecordingPolicy {
    fn new(inner: ScopedWorkspacePolicy) -> Self {
        Self {
            inner,
            requests: Arc::default(),
        }
    }

    fn requests(&self) -> Vec<CapabilityRequest> {
        self.requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl WorkspacePolicy for RecordingPolicy {
    fn evaluate(&self, request: &CapabilityRequest) -> PolicyDecision {
        self.requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(request.clone());
        self.inner.evaluate(request)
    }
}

async fn run_fetch(
    workspace: Workspace,
    policy: impl WorkspacePolicy + 'static,
    arguments: serde_json::Value,
) -> ToolCompletion {
    let web_root = tempfile::tempdir().unwrap();
    run_fetch_with_tool(
        workspace,
        policy,
        arguments,
        tool_storing_in(web_root.path()),
    )
    .await
}

/// The tool with its store in `web_root`. The store's default is under
/// `RHO_HOME`, which other tests in this process point at folders they then
/// delete.
fn tool_storing_in(web_root: &std::path::Path) -> SdkFetchContent {
    SdkFetchContent::new(
        12_000,
        rho_sdk::ProcessEnvironment::InheritAll.into(),
        WebAccessStore::with_root(web_root.to_path_buf()),
        Arc::new(crate::credential_store::AppCredentialStore),
        Audience::Owner,
    )
}

async fn run_fetch_with_tool(
    workspace: Workspace,
    policy: impl WorkspacePolicy + 'static,
    arguments: serde_json::Value,
    tool: SdkFetchContent,
) -> ToolCompletion {
    let provider = ScriptedProvider::new(
        ModelIdentity::new("scripted", "test", "model"),
        [
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
                ToolCall::new("fetch-1".into(), FETCH_CONTENT_TOOL.into(), arguments),
            )])),
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
                "done".into(),
            )])),
        ],
    );
    let runtime = Rho::builder()
        .provider(provider)
        .workspace(workspace)
        .workspace_policy(policy)
        .tool(tool)
        .build()
        .unwrap();
    let session = runtime.session(SessionOptions::default()).await.unwrap();
    let mut run = session.start(UserInput::text("fetch it")).await.unwrap();
    let mut completion = None;
    while let Some(event) = run.next_event().await {
        if let RunEvent::ToolFinished { result, .. } = event {
            completion = Some(result);
        }
    }
    run.outcome().await.unwrap();
    completion.unwrap()
}

#[tokio::test]
async fn local_target_requires_read_instead_of_tool_managed_network() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("note.txt");
    std::fs::write(&file, "workspace secret").unwrap();
    let policy =
        RecordingPolicy::new(ScopedWorkspacePolicy::new().allow_network_tool(FETCH_CONTENT_TOOL));

    let completion = run_fetch(
        Workspace::new(root.path()).unwrap(),
        policy.clone(),
        json!({"urls": ["note.txt"]}),
    )
    .await;

    let ToolCompletion::Failure(failure) = completion else {
        panic!("read-denied local fetch should fail");
    };
    assert_eq!(failure.kind(), ToolErrorKind::PolicyDenied);
    let requests = policy.requests();
    assert_eq!(requests.len(), 1);
    let CapabilityOperation::ReadPath { path, scope } = requests[0].operation() else {
        panic!("local target must request a read path");
    };
    assert_eq!(path, &file.canonicalize().unwrap());
    assert_eq!(scope, &PathScope::PrimaryWorkspace);
}

#[tokio::test]
async fn local_target_reads_only_after_workspace_authorization() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("note.txt"), "workspace content").unwrap();
    let policy = RecordingPolicy::new(ScopedWorkspacePolicy::new().allow_read_paths());

    let completion = run_fetch(
        Workspace::new(root.path()).unwrap(),
        policy.clone(),
        json!({"urls": ["note.txt"]}),
    )
    .await;

    let ToolCompletion::Completed(output) = completion else {
        panic!("authorized local fetch should succeed");
    };
    assert!(output.content().contains("workspace content"));
    assert!(matches!(
        policy.requests()[0].operation(),
        CapabilityOperation::ReadPath { .. }
    ));
}

#[tokio::test]
async fn local_target_outside_workspace_requires_a_granted_root() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let file = outside.path().join("secret.txt");
    std::fs::write(&file, "outside content").unwrap();
    let policy = RecordingPolicy::new(ScopedWorkspacePolicy::new().allow_read_paths());

    let completion = run_fetch(
        Workspace::new(root.path()).unwrap(),
        policy.clone(),
        json!({"urls": [file]}),
    )
    .await;

    let ToolCompletion::Failure(failure) = completion else {
        panic!("ungranted outside path should fail");
    };
    assert_eq!(failure.kind(), ToolErrorKind::PolicyDenied);
    assert!(policy.requests().is_empty());
}

#[tokio::test]
async fn granted_root_still_requires_explicit_outside_workspace_policy() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let file = outside.path().join("granted.txt");
    std::fs::write(&file, "granted content").unwrap();
    let workspace = Workspace::new(root.path())
        .unwrap()
        .with_granted_root(outside.path())
        .unwrap();
    let policy = RecordingPolicy::new(ScopedWorkspacePolicy::new().allow_read_paths());

    let completion = run_fetch(
        workspace.clone(),
        policy.clone(),
        json!({"urls": [file.clone()]}),
    )
    .await;
    let ToolCompletion::Failure(failure) = completion else {
        panic!("outside-workspace policy should remain independent");
    };
    assert_eq!(failure.kind(), ToolErrorKind::PolicyDenied);
    let requests = policy.requests();
    let CapabilityOperation::ReadPath { scope, .. } = requests[0].operation() else {
        panic!("granted local target must request a read path");
    };
    assert!(matches!(scope, PathScope::GrantedRoot { .. }));

    let allowed = run_fetch(
        workspace,
        ScopedWorkspacePolicy::new()
            .allow_read_paths()
            .allow_outside_workspace_paths(),
        json!({"urls": [file]}),
    )
    .await;
    assert!(
        matches!(allowed, ToolCompletion::Completed(_)),
        "{allowed:?}"
    );
}

#[tokio::test]
async fn http_target_requests_the_exact_url() {
    let root = tempfile::tempdir().unwrap();
    let policy = RecordingPolicy::new(ScopedWorkspacePolicy::new());
    let url = "https://example.com/articles/one?view=full";

    let completion = run_fetch(
        Workspace::new(root.path()).unwrap(),
        policy.clone(),
        json!({"urls": [url]}),
    )
    .await;

    assert!(matches!(completion, ToolCompletion::Failure(_)));
    let requests = policy.requests();
    assert_eq!(requests.len(), 1);
    let CapabilityOperation::NetworkAccess(NetworkTarget::Url(actual)) = requests[0].operation()
    else {
        panic!("HTTP target must request an exact URL");
    };
    assert_eq!(actual, url);
}

#[tokio::test]
async fn authorized_http_target_executes_the_authorized_url() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let (mut stream, _) = loop {
            match listener.accept() {
                Ok(connection) => break connection,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    // timing-ok: 10 s tripwire deadline on the accept poll
                    assert!(
                        std::time::Instant::now() < deadline,
                        "authorized HTTP fetch did not connect within the 10 s tripwire"
                    );
                    // timing-ok: poll interval inside the tripwire loop
                    thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(error) => panic!("test HTTP server failed: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        let mut reader = BufReader::new(&mut stream);
        loop {
            let mut line = String::new();
            let bytes_read = reader.read_line(&mut line).unwrap();
            assert_ne!(bytes_read, 0, "HTTP request ended before its headers");
            if line == "\r\n" {
                break;
            }
        }
        drop(reader);
        let body = "<html><title>Local Test</title><p>authorized response</p></html>";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).unwrap();
    });
    let policy = RecordingPolicy::new(ScopedWorkspacePolicy::new().allow_network_host("127.0.0.1"));
    let root = tempfile::tempdir().unwrap();
    let url = format!("http://{address}/article");
    let web_root = tempfile::tempdir().unwrap();
    let mut tool = tool_storing_in(web_root.path());
    tool.allow_ranges_override =
        Some(vec![super::super::ssrf::Cidr::parse("127.0.0.0/8").unwrap()]);

    let completion = run_fetch_with_tool(
        Workspace::new(root.path()).unwrap(),
        policy.clone(),
        json!({"urls": [&url]}),
        tool,
    )
    .await;
    server.join().unwrap();

    let ToolCompletion::Completed(output) = completion else {
        panic!("authorized HTTP fetch should succeed");
    };
    assert!(output.content().contains("authorized response"));
    let requests = policy.requests();
    let CapabilityOperation::NetworkAccess(NetworkTarget::Url(actual)) = requests[0].operation()
    else {
        panic!("HTTP target must request an exact URL");
    };
    assert_eq!(actual, &url);
}

#[tokio::test]
async fn github_api_target_authorizes_the_executed_api_url() {
    let root = tempfile::tempdir().unwrap();
    let policy = RecordingPolicy::new(ScopedWorkspacePolicy::new());

    let completion = run_fetch(
        Workspace::new(root.path()).unwrap(),
        policy.clone(),
        json!({"urls": ["https://github.com/acme/project/blob/main/README.md"]}),
    )
    .await;

    assert!(matches!(completion, ToolCompletion::Failure(_)));
    let requests = policy.requests();
    let CapabilityOperation::NetworkAccess(NetworkTarget::Url(actual)) = requests[0].operation()
    else {
        panic!("GitHub API target must request an exact URL");
    };
    assert_eq!(
        actual,
        "https://api.github.com/repos/acme/project/contents/README.md?ref=main"
    );
}

#[tokio::test]
async fn force_clone_authorizes_exact_network_and_process_plan_before_execution() {
    let root = tempfile::tempdir().unwrap();
    let workspace_root = root.path().canonicalize().unwrap();
    let policy =
        RecordingPolicy::new(ScopedWorkspacePolicy::new().allow_network_host("github.com"));

    let web_root = tempfile::tempdir().unwrap();
    let completion = run_fetch_with_tool(
        Workspace::new(root.path()).unwrap(),
        policy.clone(),
        json!({
            "urls": ["https://github.com/acme/project/tree/main/src"],
            "forceClone": true
        }),
        tool_storing_in(web_root.path()),
    )
    .await;

    let ToolCompletion::Failure(failure) = completion else {
        panic!("process-denied force clone should fail before execution");
    };
    assert_eq!(failure.kind(), ToolErrorKind::PolicyDenied);
    let requests = policy.requests();
    assert_eq!(requests.len(), 2);
    let CapabilityOperation::NetworkAccess(NetworkTarget::Url(network_url)) =
        requests[0].operation()
    else {
        panic!("force clone must authorize its clone URL");
    };
    assert_eq!(network_url, "https://github.com/acme/project.git");
    let CapabilityOperation::ExecuteProcess(process) = requests[1].operation() else {
        panic!("force clone must authorize git execution");
    };
    assert_eq!(process.working_directory(), workspace_root);
    assert_eq!(
        process.invocation().executable_path(),
        std::path::Path::new("git")
    );
    assert_eq!(
        process.invocation().executable_selection(),
        ExecutableSelection::SearchPath
    );
    let mut arguments = process.invocation().arguments();
    if cfg!(windows) {
        assert_eq!(arguments[..2], ["-c", "core.symlinks=false"]);
        arguments = &arguments[2..];
    }
    assert_eq!(arguments.len(), 5);
    assert_eq!(
        arguments[..4],
        [
            "clone",
            "--depth",
            "1",
            "https://github.com/acme/project.git"
        ]
    );
    let clone_path = std::path::Path::new(&arguments[4]);
    assert!(clone_path.starts_with(web_root.path()));
    assert_eq!(std::fs::read_dir(web_root.path()).unwrap().count(), 0);
    assert_eq!(
        clone_path.file_name().and_then(|name| name.to_str()),
        Some("0")
    );
}

#[cfg(unix)]
#[derive(Clone)]
struct ReplaceAuthorizedFile {
    path: PathBuf,
    outside: PathBuf,
}

#[cfg(unix)]
impl WorkspacePolicy for ReplaceAuthorizedFile {
    fn evaluate(&self, request: &CapabilityRequest) -> PolicyDecision {
        if matches!(request.operation(), CapabilityOperation::ReadPath { .. }) {
            std::fs::remove_file(&self.path).unwrap();
            std::os::unix::fs::symlink(&self.outside, &self.path).unwrap();
        }
        PolicyDecision::Allow
    }
}

#[cfg(unix)]
#[tokio::test]
async fn local_target_is_revalidated_after_authorization() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let path = root.path().join("note.txt");
    let outside_path = outside.path().join("secret.txt");
    std::fs::write(&path, "safe").unwrap();
    std::fs::write(&outside_path, "secret").unwrap();

    let completion = run_fetch(
        Workspace::new(root.path()).unwrap(),
        ReplaceAuthorizedFile {
            path,
            outside: outside_path,
        },
        json!({"urls": ["note.txt"]}),
    )
    .await;

    let ToolCompletion::Failure(failure) = completion else {
        panic!("changed path should fail revalidation");
    };
    assert_eq!(failure.kind(), ToolErrorKind::PolicyDenied);
}

// Covers: a channel's requests to GitHub signed in as the owner
// Owner: fetch_content
#[test]
fn only_the_owner_reads_github_signed_in() {
    let variables = [("GITHUB_TOKEN".to_owned(), "secret".to_owned())];
    let environment = crate::session_environment::SessionEnvironment::new(
        crate::session_environment::Ambient::Client(Arc::new(variables.into_iter().collect())),
    );
    let token = |audience| {
        let root = tempfile::tempdir().unwrap();
        let mut tool = tool_storing_in(root.path());
        tool.credentials = environment.credentials();
        tool.audience = audience;
        tool.github_token()
    };
    assert_eq!(token(Audience::Owner).as_deref(), Some("secret"));
    assert_eq!(token(Audience::Channel), None);
}

// Covers: web access taken from a channel while a call reads several pages
// Owner: fetch_content
#[tokio::test]
async fn a_channel_that_loses_the_web_reads_no_further_page() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    struct While(Arc<AtomicBool>);
    impl WorkspacePolicy for While {
        fn evaluate(&self, _: &CapabilityRequest) -> PolicyDecision {
            if self.0.load(Ordering::SeqCst) {
                PolicyDecision::Allow
            } else {
                PolicyDecision::Deny {
                    reason: "off".into(),
                }
            }
        }
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let policy = While(allowed.clone());
    // Serves one page, and web access is off before it is read.
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        assert_ne!(stream.read(&mut [0; 4096]).await.unwrap(), 0);
        allowed.store(false, Ordering::SeqCst);
        let page = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
        stream.write_all(page.as_bytes()).await.unwrap();
    });
    let root = tempfile::tempdir().unwrap();
    let mut tool = tool_storing_in(root.path());
    tool.audience = Audience::Channel;
    tool.allow_ranges_override =
        Some(vec![super::super::ssrf::Cidr::parse("127.0.0.0/8").unwrap()]);

    let pages = ["a", "b"].map(|page| format!("http://{address}/{page}"));
    let completion = run_fetch_with_tool(
        Workspace::new(root.path()).unwrap(),
        policy,
        json!({ "urls": pages }),
        tool,
    )
    .await;
    server.await.unwrap();

    let ToolCompletion::Failure(failure) = completion else {
        panic!("the second page must not be read");
    };
    assert_eq!(failure.kind(), ToolErrorKind::PolicyDenied);
}
