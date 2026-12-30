use super::*;
use std::sync::Arc;

// Covers: malformed or duplicate --input values could produce an ambiguous frozen plan.
// Owner: workflow CLI input parser.
#[test]
fn parses_inputs_as_typed_values_and_rejects_ambiguous_entries() {
    let parsed = parse_inputs(&[
        "target=\"src\"".to_owned(),
        "attempts=3".to_owned(),
        "enabled=true".to_owned(),
    ])
    .unwrap();
    assert_eq!(
        parsed,
        BTreeMap::from([
            (
                InputName::new("attempts").unwrap(),
                WorkflowValue::Integer(3),
            ),
            (
                InputName::new("enabled").unwrap(),
                WorkflowValue::Bool(true),
            ),
            (
                InputName::new("target").unwrap(),
                WorkflowValue::String("src".to_owned()),
            ),
        ])
    );

    for values in [
        vec!["missing-separator".to_owned()],
        vec!["target=not-json".to_owned()],
        vec!["target=1".to_owned(), "target=2".to_owned()],
    ] {
        assert!(parse_inputs(&values).is_err());
    }
}

// Covers: a redirected run could start without consent, or --yes could still prompt.
// Owner: workflow CLI confirmation policy.
#[test]
fn confirmation_policy_requires_yes_only_when_not_interactive() {
    assert_eq!(
        confirmation_requirement(true, false),
        ConfirmationRequirement::Confirmed
    );
    assert_eq!(
        confirmation_requirement(true, true),
        ConfirmationRequirement::Confirmed
    );
    assert_eq!(
        confirmation_requirement(false, true),
        ConfirmationRequirement::Prompt
    );
    assert_eq!(
        confirmation_requirement(false, false),
        ConfirmationRequirement::FlagRequired
    );
}

// Covers: resume must use the run's copied graph when its plan and source no longer exist.
// Owner: workflow CLI resume preflight.
#[tokio::test]
async fn resume_preflight_is_self_contained_after_plan_deletion() {
    struct SuccessfulExecutor;
    impl<I: Send + 'static> rho_workflow::driver::WorkflowNodeExecutor<I> for SuccessfulExecutor {
        fn execute<'a>(
            &'a self,
            _request: rho_workflow::driver::NodeExecutionRequest<I>,
        ) -> rho_workflow::driver::WorkflowExecutionFuture<'a> {
            Box::pin(async {
                Ok(rho_workflow::driver::NodeExecutionResult::terminal(
                    rho_workflow::NodeTerminalState::Success,
                ))
            })
        }
    }

    let home = tempfile::tempdir().unwrap();
    let source = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(source.path(), "WORKFLOW = None").unwrap();
    let workspace = std::env::current_dir().unwrap().canonicalize().unwrap();
    let graph = rho_workflow::test_support::workflow(vec![rho_workflow::test_support::agent_node(
        "inspect",
        &[],
        rho_workflow::WorkspaceAccess::Mutating,
    )]);
    let run = rho_workflow::driver::test_support::create_run_with_workflow(
        home.path(),
        &workspace,
        graph,
    );
    std::fs::remove_dir_all(
        rho_workflow::WorkflowLayout::new(home.path()).plan(run.manifest.plan_id),
    )
    .unwrap();
    std::fs::remove_file(source.path()).unwrap();
    let config = super::ConfigRepository::temporary_for_tests().unwrap();
    config
        .update(|config| {
            config.permission_mode = rho_other_agents::permission::PermissionMode::Auto
        })
        .unwrap();

    // recheck_run validates the in-memory run graph and workspace identity; it does not
    // need the temporary store root. Ops still need a creatable rho home on fresh hosts.
    WorkflowOps::open(
        std::env::current_dir().unwrap(),
        Some(config.configured_path().unwrap()),
        &rho_sessions::session_environment::SessionEnvironment::default(),
    )
    .unwrap()
    .recheck_run(&run)
    .unwrap();
    let executor = Arc::new(SuccessfulExecutor);
    let resumed = WorkflowRunner::new(
        home.path().to_owned(),
        workspace,
        rho_workflow::driver::RuntimeSecurity {
            project_trusted: true,
            project_plugins_trusted: true,
        },
        executor.clone(),
        executor,
    )
    .drive(
        run.manifest.run_id,
        rho_workflow::driver::RecoveryDecision::NormalResume,
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        resumed.state.state.lifecycle,
        rho_workflow::RunLifecycle::Completed
    );
}
