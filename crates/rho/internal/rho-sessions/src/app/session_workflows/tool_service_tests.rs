use std::{collections::BTreeMap, path::Path, str::FromStr};

use pretty_assertions::assert_eq;
use rho_sdk::{tool::ToolErrorKind, CapabilityKind, CapabilityOperation, PathScope};
#[cfg(any(unix, windows))]
use sha2::Digest as _;

use rho_workflow::{ContentHash, PlanId, RunId, VerifiedPath};

use super::{
    agent_catalog_roots_for, capabilities::config_to_freeze, model_workflow_tool_error,
    AppWorkflowToolService, WorkflowToolRequest,
};

fn service() -> AppWorkflowToolService {
    AppWorkflowToolService {
        session_host: crate::tools::sdk_registry::test_host(),
        cwd: "/workspace".into(),
        config_path: None,
        tracker: crate::tools::workflow_tracker::WorkflowRunTracker::new(),
        pool: crate::app::subagent_pool::SubagentPool::Own,
        environment: crate::session_environment::SessionEnvironment::default(),
    }
}

fn plan_id(value: &str) -> PlanId {
    PlanId::from_str(value).expect("canonical plan id")
}

fn run_id(value: &str) -> RunId {
    RunId::from_str(value).expect("canonical run id")
}

// Covers: a malformed private agent file must not expose its absolute path to
// the model, while the local CLI diagnostic must still identify that file.
// Owner: model-facing workflow tool adapter.
#[test]
fn malformed_agent_catalog_error_redacts_private_absolute_path() {
    let private_path = Path::new("/home/alice/private/agents/worker.md");
    let catalog = crate::agent::AgentCatalog::from_sources(crate::agent::AgentCatalogSources {
        rho_home: vec![crate::agent::AgentSource::read(
            private_path.to_owned(),
            "---\ndescription: demo\nruntime: malformed\n---\n".to_owned(),
        )],
        ..Default::default()
    })
    .unwrap();
    // Discovery skips the file; a plan naming its agent gets the file's error.
    let error = catalog.find("worker").unwrap_err();
    let local_error = anyhow::Error::from(error.clone());

    assert!(
        super::super::diagnostics::diagnostic_for_error(&local_error)
            .message
            .contains(private_path.to_str().unwrap())
    );
    let model_error = model_workflow_tool_error(anyhow::Error::from(error));
    assert_eq!(model_error.kind(), ToolErrorKind::Execution);
    assert_eq!(
        model_error.message(),
        "agent catalog is invalid at <redacted>"
    );
}

// Covers: generic nested anyhow errors and untrusted workflow text must not
// bypass the opaque model-facing fallback.
// Owner: model-facing workflow tool adapter.
#[test]
fn opaque_fallback_redacts_nested_and_untrusted_workflow_error_text() {
    let private_path = "/home/alice/private/workflow.star";
    let generic_error = anyhow::anyhow!("read failed at {private_path}")
        .context(format!("could not load {private_path}"));
    assert!(
        super::super::diagnostics::diagnostic_for_error(&generic_error)
            .message
            .contains(private_path)
    );
    let cases = [
        (generic_error, "workflow operation failed"),
        (
            anyhow::Error::from(rho_workflow::WorkflowError::Schema {
                path: private_path.to_owned(),
                reason: format!("invalid source at {private_path}"),
            }),
            "workflow operation failed",
        ),
        (
            anyhow::Error::from(rho_workflow::WorkflowError::Starlark(format!(
                "evaluation failed in {private_path}"
            ))),
            "workflow evaluation failed",
        ),
    ];

    for (error, expected) in cases {
        let error = model_workflow_tool_error(error);
        assert_eq!(error.kind(), ToolErrorKind::Execution);
        assert_eq!(error.message(), expected);
        assert!(!error.message().contains(private_path));
    }
}

// Covers: each model workflow action must declare its durable and process
// authority before service dispatch, including explicit recovery authority.
// Owner: workflow application tool adapter.
#[test]
fn action_preparation_declares_exact_capabilities() {
    let cases = [
        (
            WorkflowToolRequest::Validate {
                file: "flow.star".into(),
                inputs: BTreeMap::new(),
            },
            vec![
                CapabilityKind::Read,
                CapabilityKind::Read,
                CapabilityKind::Read,
                CapabilityKind::Read,
                CapabilityKind::Read,
                CapabilityKind::Process,
            ],
        ),
        (
            WorkflowToolRequest::Plan {
                file: "flow.star".into(),
                inputs: BTreeMap::new(),
            },
            vec![
                CapabilityKind::Read,
                CapabilityKind::Read,
                CapabilityKind::Read,
                CapabilityKind::Read,
                CapabilityKind::Read,
                CapabilityKind::Process,
                CapabilityKind::Write,
            ],
        ),
        (
            WorkflowToolRequest::Start {
                file: "flow.star".into(),
                inputs: BTreeMap::new(),
            },
            vec![
                CapabilityKind::Read,
                CapabilityKind::Read,
                CapabilityKind::Read,
                CapabilityKind::Read,
                CapabilityKind::Read,
                CapabilityKind::Process,
                CapabilityKind::Write,
                CapabilityKind::Write,
            ],
        ),
        (
            WorkflowToolRequest::Run {
                plan_id: plan_id("00000000-0000-0000-0000-000000000001"),
            },
            vec![CapabilityKind::Read, CapabilityKind::Write],
        ),
        (
            WorkflowToolRequest::Status {
                run_id: run_id("00000000-0000-0000-0000-000000000002"),
            },
            vec![CapabilityKind::Read],
        ),
        (
            WorkflowToolRequest::Cancel {
                run_id: run_id("00000000-0000-0000-0000-000000000002"),
            },
            vec![CapabilityKind::Read, CapabilityKind::Write],
        ),
        (
            WorkflowToolRequest::Resume {
                run_id: run_id("00000000-0000-0000-0000-000000000002"),
                recover_uncertain: true,
            },
            vec![CapabilityKind::Read, CapabilityKind::Write],
        ),
    ];
    for (request, expected) in cases {
        let capabilities = service()
            .capabilities_for_paths(
                &request,
                Path::new("/rho"),
                Some(Path::new("/home/test")),
                Path::new("/bin/rho"),
                false,
            )
            .unwrap();
        assert_eq!(
            capabilities
                .iter()
                .map(|request| request.kind())
                .collect::<Vec<_>>(),
            expected
        );
        assert!(capabilities.iter().all(
            |request| request.source() == &rho_sdk::CapabilitySource::built_in_tool("workflow")
        ));
    }
}

// Covers: action preparation must bind approval to the exact durable target
// and exact planner process facts, not only to a broad capability class.
// Owner: workflow application tool adapter.
#[test]
fn preparation_keeps_exact_durable_and_process_facts() {
    let plan = service()
        .capabilities_for_paths(
            &WorkflowToolRequest::Plan {
                file: "flow.star".into(),
                inputs: BTreeMap::new(),
            },
            Path::new("/rho"),
            Some(Path::new("/home/test")),
            Path::new("/bin/rho"),
            false,
        )
        .unwrap();
    assert!(matches!(
        plan[0].operation(),
        CapabilityOperation::ReadPath { path, scope }
            if path == Path::new("/workspace/flow.star") && *scope == PathScope::PrimaryWorkspace
    ));
    assert!(matches!(
        plan[1].operation(),
        CapabilityOperation::ReadPath { path, scope }
            if path == Path::new("/rho/config.toml")
                && *scope == PathScope::UnrestrictedFilesystem
    ));
    assert!(matches!(
        plan[2].operation(),
        CapabilityOperation::ReadPath { path, scope }
            if path == Path::new("/home/test/.agents/agents")
                && *scope == PathScope::UnrestrictedFilesystem
    ));
    assert!(matches!(
        plan[3].operation(),
        CapabilityOperation::ReadPath { path, scope }
            if path == Path::new("/home/test/.rho/agents")
                && *scope == PathScope::UnrestrictedFilesystem
    ));
    assert!(matches!(
        plan[4].operation(),
        CapabilityOperation::ReadPath { path, scope }
            if path == Path::new("/workspace/agents")
                && *scope == PathScope::PrimaryWorkspace
    ));
    assert!(matches!(
        plan[5].operation(),
        CapabilityOperation::ExecuteProcess(process)
            if process.invocation().executable_path() == Path::new("/bin/rho")
                && process.invocation().arguments()
                    == [crate::workflow_planner::WORKFLOW_PLANNER_WORKER_COMMAND]
                && process.environment()
                    == &rho_sdk::ProcessEnvironment::InheritListed {
                        variable_names: vec![crate::workflow_planner::PLANNER_WORKER_ENV.to_owned()],
                    }
    ));
    assert!(matches!(
        plan[6].operation(),
        CapabilityOperation::WritePath { path, scope }
            if path == &rho_workflow::WorkflowLayout::new(Path::new("/rho")).plans()
                && *scope == PathScope::UnrestrictedFilesystem
    ));

    let recovery = service()
        .capabilities_for_paths(
            &WorkflowToolRequest::Resume {
                run_id: run_id("00000000-0000-0000-0000-000000000002"),
                recover_uncertain: true,
            },
            Path::new("/rho"),
            Some(Path::new("/home/test")),
            Path::new("/bin/rho"),
            false,
        )
        .unwrap();
    assert!(matches!(
        recovery[1].operation(),
        CapabilityOperation::WritePath { path, .. }
            if path == &rho_workflow::WorkflowLayout::new(Path::new("/rho"))
                .run(run_id("00000000-0000-0000-0000-000000000002"))
    ));
    assert!(service()
        .capabilities_for_paths(
            &WorkflowToolRequest::Validate {
                file: "../outside.star".into(),
                inputs: BTreeMap::new(),
            },
            Path::new("/rho"),
            Some(Path::new("/home/test")),
            Path::new("/bin/rho"),
            false,
        )
        .is_err());
}

// Covers: a workspace-local --config must not be labeled unrestricted, or
// Plan/Auto treat a host config read as an outside-workspace agent read.
// Owner: workflow application tool adapter
#[test]
fn workspace_config_declares_primary_workspace_scope() {
    let capabilities = AppWorkflowToolService {
        session_host: crate::tools::sdk_registry::test_host(),
        cwd: "/workspace".into(),
        config_path: Some("rho.toml".into()),
        tracker: crate::tools::workflow_tracker::WorkflowRunTracker::new(),
        pool: crate::app::subagent_pool::SubagentPool::Own,
        environment: Default::default(),
    }
    .capabilities_for_paths(
        &WorkflowToolRequest::Validate {
            file: "flow.star".into(),
            inputs: BTreeMap::new(),
        },
        Path::new("/rho"),
        Some(Path::new("/home/test")),
        Path::new("/bin/rho"),
        false,
    )
    .unwrap();
    assert!(matches!(
        capabilities[1].operation(),
        CapabilityOperation::ReadPath { path, scope }
            if path == Path::new("/workspace/rho.toml")
                && *scope == PathScope::PrimaryWorkspace
    ));
}

// Covers: catalog discovery must turn each possible read into an exact path
// before model-tool planning resolves an agent. `PATH` candidates are
// covered by `rho_other_agents::executable`'s tests.
// Owner: workflow application tool capability preparation.
#[test]
fn discovery_capability_paths_are_exact() {
    assert_eq!(
        agent_catalog_roots_for(
            Path::new("/workspace/project"),
            Some(Path::new("/home/test")),
            true,
        ),
        vec![
            Path::new("/home/test/.agents/agents").to_path_buf(),
            Path::new("/home/test/.rho/agents").to_path_buf(),
            Path::new("/workspace/project/.agents/agents").to_path_buf(),
        ]
    );
}

#[cfg(any(unix, windows))]
fn replace_opened_file(path: &Path, replacement: &str) {
    std::fs::rename(path, path.with_extension("authorized")).unwrap();
    std::fs::write(path, replacement).unwrap();
}

#[cfg(unix)]
fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

#[cfg(windows)]
fn make_executable(_path: &Path) {}

// Covers: replacing a config, agent, or workflow source file after its
// identity check must not change the bytes read through the authorized handle,
// whole or bounded for the planner.
// Owner: workflow dynamic capability adapter.
#[cfg(any(unix, windows))]
#[test]
fn verified_reads_use_the_authorized_open_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("workflow.star");
    std::fs::write(&path, "authorized source").unwrap();
    let open = || rho_workflow::VerifiedPath::open(&path, rho_workflow::ContentHash::Skip).unwrap();
    let (whole, bounded) = (open(), open());
    let budget = rho_workflow::Budget::new("source bytes", 64).unwrap();

    replace_opened_file(&path, "replacement source");

    assert_eq!(
        (
            whole.read_utf8().unwrap(),
            bounded.read_utf8_bounded(&budget, 0).unwrap()
        ),
        (
            "authorized source".to_owned(),
            "authorized source".to_owned()
        )
    );
}

// Covers: replacing an authorized catalog root must not change which agent
// files are enumerated or read.
// Owner: workflow dynamic capability adapter.
#[cfg(any(unix, windows))]
#[test]
fn agent_discovery_stays_on_the_authorized_directory_handle() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("agents");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(
        root.join("worker.md"),
        "---\ndescription: authorized\n---\nauthorized prompt\n",
    )
    .unwrap();
    let opened_root = rho_workflow::open_verified_directory(&root).unwrap();

    std::fs::rename(&root, parent.path().join("authorized-agents")).unwrap();
    std::fs::create_dir(&root).unwrap();
    std::fs::write(
        root.join("worker.md"),
        "---\ndescription: replacement\n---\nreplacement prompt\n",
    )
    .unwrap();

    let names = rho_workflow::opened_directory_names(&opened_root).unwrap();
    assert_eq!(names, vec![std::ffi::OsString::from("worker.md")]);
    let opened = rho_workflow::open_verified_file_in_directory(
        &opened_root,
        Path::new("worker.md"),
        rho_workflow::ContentHash::Skip,
    )
    .unwrap();
    let source = opened.read_utf8().unwrap();
    let catalog = crate::agent::AgentCatalog::from_sources(crate::agent::AgentCatalogSources {
        rho_home: vec![crate::agent::AgentSource::read(
            root.join("worker.md"),
            source,
        )],
        ..Default::default()
    })
    .unwrap();

    assert_eq!(
        catalog.find("worker").unwrap().definition.description,
        "authorized"
    );
}

// Covers: executable replacement during approval must freeze the opened executable bytes.
// Owner: workflow dynamic capability adapter.
#[cfg(any(unix, windows))]
#[test]
fn executable_freeze_uses_the_authorized_open_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("command");
    std::fs::write(&path, "authorized executable").unwrap();
    make_executable(&path);
    let opened = rho_workflow::open_executable(&path).unwrap();

    replace_opened_file(&path, "replacement executable");
    make_executable(&path);
    let identity = rho_workflow::freeze_opened_executable(opened, None).unwrap();

    assert_eq!(
        identity.file.content_digest.unwrap().0,
        format!(
            "sha256:{}",
            hex::encode(sha2::Sha256::digest(b"authorized executable"))
        )
    );
}

// Covers: node resolution must reuse the authorized frozen identity after path replacement.
// Owner: workflow dynamic capability adapter.
#[cfg(any(unix, windows))]
#[test]
fn node_resolution_reuses_the_authorized_executable_identity() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("command");
    std::fs::write(&path, "authorized executable").unwrap();
    make_executable(&path);
    let opened = rho_workflow::open_executable(&path).unwrap();
    let identity = rho_workflow::freeze_opened_executable(opened, None).unwrap();
    let executable = path.to_string_lossy().into_owned();

    replace_opened_file(&path, "replacement executable");
    make_executable(&path);
    let node_id = rho_workflow::test_support::id("command");
    let program = rho_workflow::WorkflowProgram {
        name: rho_workflow::WorkflowName::new("race").unwrap(),
        root: rho_workflow::ScopeDefinition {
            parameters: BTreeMap::new(),
            nodes: BTreeMap::from([(
                node_id.clone(),
                rho_workflow::Node {
                    id: node_id.clone(),
                    display_name: "command".into(),
                    needs: Vec::new(),
                    condition: None,
                    execution: rho_workflow::NodeExecution::Command(
                        rho_workflow::CommandNode::Direct {
                            executable: executable.clone(),
                            arguments: Vec::new(),
                            cwd: ".".into(),
                            output: None,
                        },
                    ),
                    access: rho_workflow::WorkspaceAccess::Mutating,
                    allow_failure: false,
                    timeout_seconds: 5,
                    max_output_bytes: 1024,
                },
            )]),
            exports: BTreeMap::new(),
        },
    };
    let catalog = crate::agent::AgentCatalog::from_sources(Default::default()).unwrap();
    let available_tools = crate::agent::AgentCapabilities::all_host_tools();
    let config = crate::config::Config::default();
    let executables = BTreeMap::from([(executable, identity.clone())]);
    let host = super::super::plan_host::AuthorizedPlanHost::new(
        directory.path(),
        &config,
        &catalog,
        &available_tools,
        &executables,
        &crate::credential_store::AppCredentialStore,
    );
    let launchable = super::super::plan_host::ensure_program_launchable(
        &program,
        &catalog,
        rho_workflow::HandleLaunch::Supported,
    )
    .unwrap();
    let resolved = super::super::plan_host::resolve_nodes_with_host(launchable, &host).unwrap();

    let rho_workflow::ResolvedNode::Command(command) = &resolved[&node_id] else {
        panic!("command node resolved as an agent");
    };
    assert_eq!(command.executable_identity, identity);
}

// Covers: interpreter replacement during approval must freeze the opened interpreter bytes.
// Owner: workflow dynamic capability adapter.
#[cfg(any(unix, windows))]
#[test]
fn interpreter_freeze_uses_the_authorized_open_file() {
    let directory = tempfile::tempdir().unwrap();
    let interpreter_path = directory.path().join("interpreter");
    std::fs::write(&interpreter_path, "authorized interpreter").unwrap();
    make_executable(&interpreter_path);
    let script_path = directory.path().join("script");
    std::fs::write(&script_path, format!("#!{}\n", interpreter_path.display())).unwrap();
    make_executable(&script_path);
    let opened_script = rho_workflow::open_executable(&script_path).unwrap();
    let opened_interpreter = rho_workflow::open_executable(&interpreter_path).unwrap();

    replace_opened_file(&interpreter_path, "replacement interpreter");
    make_executable(&interpreter_path);
    let interpreter = opened_interpreter.into_binary().unwrap();
    let identity =
        rho_workflow::freeze_opened_executable(opened_script, Some(interpreter)).unwrap();

    assert_eq!(
        identity.interpreter.unwrap().content_digest.unwrap().0,
        format!(
            "sha256:{}",
            hex::encode(sha2::Sha256::digest(b"authorized interpreter"))
        )
    );
}

// Covers: a plan made while `config.toml` is being saved freezes the finished
// file's settings, not a cut-off file's defaults, and none while it keeps
// changing.
// Owner: workflow tool config read.
#[tokio::test]
async fn a_plan_made_during_a_save_takes_the_finished_config() {
    const SAVED: &str =
        "[web_search]\nmode = \"off\"\n\n[behavior]\npermission_mode = \"supervised\"\n";
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().canonicalize().unwrap().join("config.toml");
    let freeze = async || {
        let opened = VerifiedPath::open(&path, ContentHash::Skip).unwrap();
        config_to_freeze(&path, Some(opened)).await
    };
    std::fs::write(&path, "[web_search]\nmode = \"off\"\n").unwrap();
    let (saving, mut finished) = (path.clone(), false);
    crate::settled_file::clock::on_pause(move |_| {
        if !std::mem::replace(&mut finished, true) {
            std::fs::write(&saving, SAVED).unwrap();
        }
    });
    let config = freeze().await.unwrap();
    assert_eq!(
        config.permission_mode,
        rho_other_agents::permission::PermissionMode::Supervised
    );

    std::fs::write(&path, "").unwrap();
    let (saving, mut lines) = (path.clone(), 0);
    crate::settled_file::clock::on_pause(move |_| {
        lines += 1;
        std::fs::write(&saving, format!("# {lines}\n")).unwrap();
    });
    let refused = freeze().await;
    assert!(crate::settled_file::is_still_saving(&refused.unwrap_err()));
}
