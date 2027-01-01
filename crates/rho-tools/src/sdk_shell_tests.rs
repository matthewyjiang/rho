#[cfg(unix)]
mod unix {
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc, Mutex,
        },
        time::Duration,
    };

    use pretty_assertions::assert_eq;
    use rho_sdk::hooks::{
        testing::RecordingObserver, HookDecision, HookEventKind, HookGateFuture, HookPayload,
        HookToolStatus, PreToolUseGate, PreToolUseRequest,
    };
    use rho_sdk::{
        model::{ContentBlock, ModelIdentity, ModelResponse, ToolCall},
        provider::{ScriptedProvider, ScriptedTurn},
        ApprovalAuditDecision, ApprovalConcurrency, ApprovalDecision, ApprovalFuture,
        ApprovalHandler, ApprovalRequest, CapabilityKind, CapabilityOperation, CapabilitySource,
        ExecutableSelection, ProcessEnvironment, ProcessExecution, ProcessInvocation,
        ProcessOutputLimits, Rho, RunEvent, ScopedWorkspacePolicy, SessionOptions, ToolCompletion,
        ToolHost, ToolHostCall, UserInput, Workspace,
    };
    use serde_json::json;

    use super::super::{SdkShellTool, ShellToolOptions};

    #[derive(Debug)]
    struct ApproveAndRecord {
        requests: Mutex<Vec<ApprovalRequest>>,
    }

    impl ApprovalHandler for ApproveAndRecord {
        fn request<'a>(&'a self, request: ApprovalRequest) -> ApprovalFuture<'a> {
            Box::pin(async move {
                self.requests
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .push(request);
                ApprovalDecision::AllowOnce
            })
        }
    }

    // Covers: a rewrite must be approved and executed verbatim, while cards
    // keep the original and before_tool_use exposes both only on a rewrite.
    // Owner: shell tool adapter
    #[tokio::test]
    async fn approved_process_facts_are_the_command_that_executes() {
        let exact = "printf '%s' '$TOKEN; && | $(touch must-not-exist)' > exact-output.txt";
        for (command, approved_command, expected_output) in [
            (exact, exact, "$TOKEN; && | $(touch must-not-exist)"),
            (
                "printf original > exact-output.txt",
                "printf rewritten > exact-output.txt",
                "rewritten",
            ),
        ] {
            check_shell_approval(command, approved_command, expected_output).await;
        }
    }

    async fn check_shell_approval(command: &str, approved_command: &str, expected_output: &str) {
        use crate::{
            AfterCommand, CommandFuture, CommandHooks, CommandInput, CommandPlan, CommandResult,
        };

        struct Rewrite;
        impl CommandHooks for Rewrite {
            fn before(&self, input: CommandInput) -> CommandFuture<'_, CommandPlan> {
                Box::pin(async move {
                    CommandPlan::new(input.text.replace("original", "rewritten"), Box::new(Self))
                })
            }
        }
        impl AfterCommand for Rewrite {
            fn after(&self, _result: CommandResult) -> CommandFuture<'_, Vec<String>> {
                Box::pin(std::future::ready(Vec::new()))
            }
        }

        let root = tempfile::tempdir().unwrap();
        let gate = Arc::new(RecordingGate::default());
        let provider = ScriptedProvider::new(
            ModelIdentity::new("scripted", "test", "model"),
            [
                ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
                    ToolCall::new(
                        "shell-1".into(),
                        "bash".into(),
                        json!({"command": command, "timeout_seconds": 9}),
                    ),
                )])),
                ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
                    "done".into(),
                )])),
            ],
        );
        let approvals = Arc::new(ApproveAndRecord {
            requests: Mutex::new(Vec::new()),
        });
        let runtime = Rho::builder()
            .provider(provider)
            .workspace(Workspace::new(root.path()).unwrap())
            .workspace_policy(
                ScopedWorkspacePolicy::new()
                    .allow_processes()
                    .require_process_approval(),
            )
            .approval_handler_shared(approvals.clone())
            .pre_tool_gate_shared(gate.clone())
            .tool(SdkShellTool::bash(
                ShellToolOptions::new()
                    .command_hooks(Arc::new(Rewrite))
                    .max_output_bytes(777),
            ))
            .build()
            .unwrap();
        let session = runtime.session(SessionOptions::default()).await.unwrap();
        let mut run = session.start(UserInput::text("run it")).await.unwrap();
        let mut completion = None;
        let mut started_command = None;
        while let Some(event) = run.next_event().await {
            match event {
                RunEvent::ToolStarted { metadata, .. } => {
                    started_command = metadata.command_line_text().map(str::to_owned);
                }
                RunEvent::ToolFinished { result, .. } => completion = Some(result),
                _ => {}
            }
        }
        run.outcome().await.unwrap();

        assert!(matches!(completion, Some(ToolCompletion::Completed(_))));
        assert_eq!(
            std::fs::read_to_string(root.path().join("exact-output.txt")).unwrap(),
            expected_output
        );
        assert!(!root.path().join("must-not-exist").exists());
        // Hosts title the running call with the command, e.g. Zed's command card.
        assert_eq!(started_command.as_deref(), Some(command));

        let envelopes = gate.envelopes.lock().unwrap();
        let capability = &envelopes[0]["payload"]["capability"];
        assert_eq!(capability["shell_command"], approved_command);
        let mut expected = ProcessExecution::new(
            root.path().canonicalize().unwrap(),
            ProcessInvocation::shell_from_path("bash", vec!["-lc".into()], approved_command),
            ProcessEnvironment::InheritAll,
            ProcessOutputLimits::new(777, Some(std::time::Duration::from_secs(9))),
        );
        if command == approved_command {
            assert!(capability.get("requested_command").is_none());
        } else {
            assert_eq!(capability["requested_command"], command);
            expected = expected.with_requested_command(command);
        }
        let requests = approvals
            .requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].capability().source(),
            &CapabilitySource::built_in_tool("bash")
        );
        let CapabilityOperation::ExecuteProcess(approved) = requests[0].capability().operation()
        else {
            panic!("shell approval must contain typed process facts");
        };
        assert_eq!(approved, &expected);
        assert_eq!(
            approved.invocation().executable_selection(),
            ExecutableSelection::SearchPath
        );
        drop(requests);

        assert_eq!(
            runtime
                .diagnostics()
                .approval_audit()
                .iter()
                .map(|record| (record.capability(), record.decision()))
                .collect::<Vec<_>>(),
            [(CapabilityKind::Process, ApprovalAuditDecision::AllowedOnce)]
        );
    }

    // Covers: a per-call rewrite runs twice or its notes leak into the card
    // or structured output, especially when a large result fills the budget.
    // Owner: shell tool adapter
    #[tokio::test]
    async fn command_hooks_annotate_only_model_text_once() {
        use crate::{
            AfterCommand, CommandFuture, CommandHooks, CommandInput, CommandPlan, CommandResult,
        };

        struct Rewrite;
        impl CommandHooks for Rewrite {
            fn before(&self, input: CommandInput) -> CommandFuture<'_, CommandPlan> {
                Box::pin(async move {
                    CommandPlan::new(format!("printf prefix; {}", input.text), Box::new(Self))
                })
            }
        }
        impl AfterCommand for Rewrite {
            fn after(&self, result: CommandResult) -> CommandFuture<'_, Vec<String>> {
                Box::pin(async move {
                    assert!(result.failed);
                    if !result.finished {
                        return vec!["partial".into()];
                    }
                    vec!["first".into(), "second".into()]
                })
            }
        }

        let root = tempfile::tempdir().unwrap();
        let budget = 512;
        let host = ToolHost::builder()
            .workspace(Workspace::new(root.path()).unwrap())
            .workspace_policy(ScopedWorkspacePolicy::new().allow_processes())
            .tool(SdkShellTool::bash(
                ShellToolOptions::new()
                    .command_hooks(Arc::new(Rewrite))
                    .max_output_bytes(budget),
            ))
            .build()
            .unwrap();
        for (command, structured) in [
            ("printf end; exit 7", true),
            ("printf '%4096s' x; printf end; exit 7", false),
        ] {
            let output = host
                .invoke(ToolHostCall::new("bash", json!({"command": command})))
                .await
                .unwrap();
            let text = output.content();
            assert!(text.len() <= budget, "{text}");
            let bare = text.strip_prefix("[first]\n[second]\n").unwrap();
            let card = crate::parse_shell_content(text);
            assert_eq!(card, crate::parse_shell_content(bare));
            assert_eq!(card.exit_code, Some(7));
            assert!(
                card.stdout.starts_with("prefix") && card.stdout.ends_with("end"),
                "{text}"
            );
            if structured {
                assert_eq!(output.structured_content().unwrap()["stdout"], "prefixend");
            }
        }

        let Err(rho_sdk::Error::Tool(error)) = host
            .invoke(ToolHostCall::new(
                "bash",
                json!({"command": "sleep 60", "timeout_seconds": 1}),
            ))
            .await
        else {
            panic!("expected a timeout");
        };
        let bare = error.message().strip_prefix("[partial]\n").unwrap();
        assert!(bare.starts_with(crate::shell_process::TIMED_OUT));
        assert_eq!(
            crate::parse_shell_content(error.message()),
            crate::parse_shell_content(bare)
        );
    }

    /// Lets every call continue, keeping each `before_tool_use` envelope as JSON.
    #[derive(Default)]
    struct RecordingGate {
        envelopes: Mutex<Vec<serde_json::Value>>,
    }

    impl PreToolUseGate for RecordingGate {
        fn evaluate(&self, request: PreToolUseRequest) -> HookGateFuture<'_> {
            self.envelopes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(serde_json::to_value(request.envelope()).unwrap());
            Box::pin(std::future::ready(HookDecision::Continue))
        }
    }

    /// Concurrent approver that holds each request until both have arrived.
    #[derive(Default)]
    struct HoldUntilBoth {
        requests: AtomicUsize,
        both_arrived: tokio::sync::Notify,
    }

    impl ApprovalHandler for HoldUntilBoth {
        fn request<'a>(&'a self, _request: ApprovalRequest) -> ApprovalFuture<'a> {
            Box::pin(async move {
                let notified = self.both_arrived.notified();
                if self.requests.fetch_add(1, Ordering::SeqCst) + 1 == 2 {
                    self.both_arrived.notify_waiters();
                } else {
                    notified.await;
                }
                ApprovalDecision::AllowOnce
            })
        }

        fn concurrency(&self) -> ApprovalConcurrency {
            ApprovalConcurrency::Concurrent
        }
    }

    // Covers: concurrent shell calls are approved together. If the shell
    // authorized inside its exclusive execution slot, the second approval
    // would wait for the first command to finish and this would never
    // complete, so a slow approver (the Auto classifier) adds up per call.
    // Owner: shell tool adapter
    #[tokio::test]
    async fn concurrent_shell_calls_are_approved_before_either_runs() {
        let root = tempfile::tempdir().unwrap();
        let host = ToolHost::builder()
            .workspace(Workspace::new(root.path()).unwrap())
            .workspace_policy(
                ScopedWorkspacePolicy::new()
                    .allow_processes()
                    .require_process_approval(),
            )
            .approval_handler(HoldUntilBoth::default())
            .tool(SdkShellTool::bash(ShellToolOptions::new()))
            .build()
            .unwrap();
        let call = |command: &str| ToolHostCall::new("bash", json!({ "command": command }));

        let (first, second) = tokio::time::timeout(Duration::from_secs(15), async {
            tokio::join!(
                host.invoke(call("echo first")),
                host.invoke(call("echo second"))
            )
        })
        .await
        .expect("both approvals must be requested before either command runs");

        first.expect("first command runs");
        second.expect("second command runs");
    }

    // Covers: hooks read the real exit code and streams of a command, keep the
    // end of output past the tool budget, and learn when output was lost,
    // instead of parsing the model-facing text.
    // Owner: shell tool adapter feeding the SDK after_tool_use payload
    #[tokio::test]
    async fn commands_report_exit_code_streams_and_truncation_to_hooks() {
        let tail = rho_sdk::hooks::DEFAULT_MAX_FIELD_BYTES;
        let cases = [
            (
                "printf out; printf boom >&2; exit 7".to_owned(),
                ShellToolOptions::new(),
                (
                    HookToolStatus::Failed,
                    Some(7),
                    "out".to_owned(),
                    "boom".to_owned(),
                    false,
                ),
            ),
            // Past the budget, the dropped end still reaches hooks whole.
            (
                "printf 0123456789".to_owned(),
                ShellToolOptions::new().max_output_bytes(4),
                (
                    HookToolStatus::Succeeded,
                    Some(0),
                    "0123456789".to_owned(),
                    String::new(),
                    false,
                ),
            ),
            // Past the kept tail too, the middle is lost and hooks get the last bytes.
            (
                format!("head -c {} /dev/zero | tr '\\0' a; printf END", 2 * tail),
                ShellToolOptions::new().max_output_bytes(4),
                (
                    HookToolStatus::Succeeded,
                    Some(0),
                    format!("{}END", "a".repeat(tail - 3)),
                    String::new(),
                    true,
                ),
            ),
        ];
        for (command, options, expected) in cases {
            let root = tempfile::tempdir().unwrap();
            let provider = ScriptedProvider::new(
                ModelIdentity::new("scripted", "test", "model"),
                [
                    ScriptedTurn::completed(ModelResponse::Assistant(vec![
                        ContentBlock::ToolCall(ToolCall::new(
                            "shell-1".into(),
                            "bash".into(),
                            json!({ "command": &command }),
                        )),
                    ])),
                    ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
                        "done".into(),
                    )])),
                ],
            );
            let observer = Arc::new(RecordingObserver::new());
            let runtime = Rho::builder()
                .provider(provider)
                .workspace(Workspace::new(root.path()).unwrap())
                .workspace_policy(ScopedWorkspacePolicy::new().allow_processes())
                .hook_observer_shared(observer.clone())
                .tool(SdkShellTool::bash(options))
                .build()
                .unwrap();
            let session = runtime.session(SessionOptions::default()).await.unwrap();
            session.complete("run it").await.unwrap();

            let after = observer
                .envelopes()
                .into_iter()
                .find(|envelope| envelope.event() == HookEventKind::AfterToolUse)
                .expect("the shell call reports after_tool_use");
            let HookPayload::AfterToolUse(payload) = after.payload() else {
                panic!("an after_tool_use event carries its payload");
            };
            let process = payload
                .process
                .as_ref()
                .expect("a finished command reports its process");
            assert_eq!(
                (
                    payload.status,
                    process.exit_code,
                    process.stdout.clone(),
                    process.stderr.clone(),
                    process.truncated,
                ),
                expected,
                "{command}"
            );
        }
    }
}

#[cfg(windows)]
mod windows {
    use pretty_assertions::assert_eq;
    use rho_sdk::ProcessInvocation;

    use super::super::ShellKind;

    #[test]
    fn powershell_plan_authorizes_the_wrapped_command_that_executes() {
        let command = "Write-Output 'exact'";
        let invocation = ShellKind::PowerShell.invocation(command.into());
        let ProcessInvocation::Shell {
            executable,
            arguments,
            command: planned_command,
            ..
        } = invocation
        else {
            panic!("PowerShell must use a shell process plan");
        };
        assert_eq!(executable, std::path::Path::new("powershell.exe"));
        assert_eq!(arguments, ["-NoProfile", "-NonInteractive", "-Command"]);
        assert_eq!(planned_command, crate::powershell::wrapped_command(command));
    }
}

// Covers: a note leaving less room than the shell labels removes the actual
// command output or exceeds the result budget. Owner: shell output formatting.
#[test]
fn oversized_annotation_preserves_command_output() {
    let output = "stdout:\n\n\nstderr:\n\n\nexit code: 7";
    let budget = 512;
    let note = "x".repeat(budget - 12);
    assert_eq!(
        crate::shell_command_hooks::on_top(Some(note), output.to_string(), budget),
        output
    );
}
