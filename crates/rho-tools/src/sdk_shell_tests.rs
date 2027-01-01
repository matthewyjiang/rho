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

    #[tokio::test]
    async fn approved_process_facts_are_the_command_that_executes() {
        let root = tempfile::tempdir().unwrap();
        let command = "printf '%s' '$TOKEN; && | $(touch must-not-exist)' > exact-output.txt";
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
            .tool(SdkShellTool::bash(
                ShellToolOptions::new().max_output_bytes(777),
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
            "$TOKEN; && | $(touch must-not-exist)"
        );
        assert!(!root.path().join("must-not-exist").exists());
        // Hosts title the running call with the command, e.g. Zed's command card.
        assert_eq!(started_command.as_deref(), Some(command));

        let expected = ProcessExecution::new(
            root.path().canonicalize().unwrap(),
            ProcessInvocation::shell_from_path("bash", vec!["-lc".into()], command),
            ProcessEnvironment::InheritAll,
            ProcessOutputLimits::new(777, Some(std::time::Duration::from_secs(9))),
        );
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
                    assert!(result.finished && result.failed);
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
    }

    // Covers: with RTK on, the shell must rewrite before authorization, so the
    // approved process is the rewritten one that runs, `before_tool_use` hooks
    // see both it and the command the model asked for (absent when nothing
    // was rewritten, #1647), and the run is recorded
    // for `rtk discover`, under the `CLAUDE_CONFIG_DIR` of the environment
    // the command runs in; with RTK unavailable, or `RTK_DISABLED=1` in that
    // environment, nothing is rewritten or recorded. RTK was silently off
    // for months when this broke, and a daemon session's environment is its
    // client's, not the process's (#1779).
    // Owner: shell tool adapter
    #[tokio::test]
    async fn rtk_rewrites_the_command_before_it_is_approved() {
        let original = "printf original > out.txt";
        let rewritten = "printf rewritten > out.txt";
        let available = "case \"$1\" in\n\
             --version) echo 'rtk 1.1.0' ;;\n\
             rewrite) [ \"$2\" = 'printf original > out.txt' ] || exit 1\n\
             printf 'printf rewritten > out.txt'; exit 3 ;;\n\
             esac\n";
        let unavailable = "exit 127\n";
        for (script, disabled, expected_command, expected_output, expected_records) in [
            (available, None, rewritten, "rewritten", 1),
            (unavailable, None, original, "original", 0),
            (available, Some("1"), original, "original", 0),
            // Only `1` turns it off, as for `rtk` itself.
            (available, Some("0"), rewritten, "rewritten", 1),
        ] {
            let outcome = run_with_fake_rtk(script, original, disabled).await;
            let hook_commands = if expected_command == original {
                json!({ "shell_command": original })
            } else {
                json!({ "shell_command": expected_command, "requested_command": original })
            };
            assert_eq!(
                outcome,
                FakeRtkOutcome {
                    // The card shows what the model asked for.
                    started_command: Some(original.to_owned()),
                    approved_command: Some(expected_command.to_owned()),
                    hook_commands,
                    output: expected_output.to_owned(),
                    recorded_commands: vec![expected_command.to_owned(); expected_records],
                },
                "{script}, RTK_DISABLED={disabled:?}"
            );
        }
    }

    // Covers: a result that `rtk` may have shortened doesn't say so when the
    // command fails, times out or prints more than fits; the note reaches a
    // card or a script's data; or what it says to do doesn't give all of the
    // output.
    // Owner: shell tool adapter
    #[tokio::test]
    async fn a_result_rtk_may_have_shortened_says_how_to_get_all_of_it() {
        const MAX_OUTPUT_BYTES: usize = 2000;
        let rtk_dir = tempfile::tempdir().unwrap();
        let fake_rtk = rtk_dir.path().join("rtk.sh");
        // The rewritten command drops the first line, as `rtk` might.
        std::fs::write(
            &fake_rtk,
            "case \"$1\" in\n\
             --version) echo 'rtk 1.1.0' ;;\n\
             rewrite) printf 'rtk() { shift 2; \"$@\" | tail -n +2; }; rtk git log %s' \"$2\" ;;\n\
             esac\n",
        )
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        let host = ToolHost::builder()
            .workspace(Workspace::new(root.path()).unwrap())
            .workspace_policy(ScopedWorkspacePolicy::new().allow_processes())
            .tool(SdkShellTool::bash(
                ShellToolOptions::new()
                    .max_output_bytes(MAX_OUTPUT_BYTES)
                    .environment(rho_sdk::ProcessEnvironment::Explicit {
                        variables: [
                            ("PATH", std::env::var("PATH").unwrap()),
                            ("CLAUDE_CONFIG_DIR", rtk_dir.path().display().to_string()),
                        ]
                        .into_iter()
                        .map(|(name, value)| (name.to_owned(), value))
                        .collect(),
                    })
                    .rtk_with(crate::rtk::Rtk::new("sh".into(), vec![fake_rtk.into()])),
            ))
            .build()
            .unwrap();
        // The text of a result, of a timeout too, and the data of one.
        let run = async |arguments: serde_json::Value| match host
            .invoke(ToolHostCall::new("bash", arguments))
            .await
        {
            Ok(output) => (
                output.content().to_owned(),
                output.structured_content().cloned(),
            ),
            Err(rho_sdk::Error::Tool(error)) => (error.message().to_owned(), None),
            Err(error) => panic!("the host failed: {error}"),
        };

        for (command, timeout_seconds, exit_code) in [
            ("seq 3", None, None),
            ("seq 3; exit 4", None, Some(4)),
            ("seq 900", None, None),
            ("seq 3; sleep 60", Some(1), None),
        ] {
            let mut arguments = json!({ "command": command });
            if let Some(seconds) = timeout_seconds {
                arguments["timeout_seconds"] = json!(seconds);
            }
            let (text, data) = run(arguments.clone()).await;
            assert!(text.len() <= MAX_OUTPUT_BYTES, "{command}: {}", text.len());
            let (note, rest) = text.split_once('\n').unwrap();
            assert!(note.starts_with("[rtk "), "{command}: {text}");
            assert!(!rest.contains("[rtk "), "{command}: {text}");
            let card = crate::parse_shell_content(&text);
            assert_eq!(card, crate::parse_shell_content(rest), "{command}");
            assert_eq!(card.exit_code, exit_code, "{command}");
            // A command that times out may not have printed by then.
            let is_whole_run = timeout_seconds.is_none();
            assert!(
                !is_whole_run || card.stdout.starts_with("2\n3"),
                "{command}: {text}"
            );
            // A script that parses it gets what the command printed alone.
            if let Some(data) = data {
                assert_eq!(data["stdout"], "2\n3\n", "{command}");
            }

            // As the note says it, to the letter.
            let start = note.split('`').nth(1).unwrap();
            arguments["command"] = json!(format!("{start} {command}"));
            let (text, _) = run(arguments).await;
            assert!(!text.contains("[rtk "), "{command}: {text}");
            let card = crate::parse_shell_content(&text);
            assert!(
                !is_whole_run || card.stdout.starts_with("1\n2\n3"),
                "{command}: {text}"
            );
        }
    }

    #[derive(Debug, PartialEq)]
    struct FakeRtkOutcome {
        started_command: Option<String>,
        approved_command: Option<String>,
        /// The command fields of the `before_tool_use` capability, as hooks read them.
        hook_commands: serde_json::Value,
        output: String,
        recorded_commands: Vec<String>,
    }

    /// Runs `command` through the bash tool with a fake `rtk` of `script`,
    /// in an environment of the process's `PATH`, a `CLAUDE_CONFIG_DIR` of
    /// its own, and `RTK_DISABLED` as `disabled` gives it.
    async fn run_with_fake_rtk(
        script: &str,
        command: &str,
        disabled: Option<&str>,
    ) -> FakeRtkOutcome {
        let root = tempfile::tempdir().unwrap();
        let rtk_dir = tempfile::tempdir().unwrap();
        let fake_rtk = rtk_dir.path().join("rtk.sh");
        // Run through `sh` rather than exec'd: a freshly written executable can
        // fail with ETXTBSY while concurrent tests fork.
        std::fs::write(&fake_rtk, script).unwrap();
        let projects_dir = rtk_dir.path().join("projects");
        let rtk = crate::rtk::Rtk::new("sh".into(), vec![fake_rtk.into()]);
        let environment = rho_sdk::ProcessEnvironment::Explicit {
            variables: [
                ("PATH", std::env::var("PATH").unwrap()),
                (
                    "CLAUDE_CONFIG_DIR",
                    rtk_dir.path().to_str().unwrap().to_owned(),
                ),
            ]
            .into_iter()
            .chain(disabled.map(|value| ("RTK_DISABLED", value.to_owned())))
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
        };
        let provider = ScriptedProvider::new(
            ModelIdentity::new("scripted", "test", "model"),
            [
                ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
                    ToolCall::new(
                        "shell-1".into(),
                        "bash".into(),
                        json!({ "command": command }),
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
        let gate = Arc::new(RecordingGate::default());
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
                    .environment(environment)
                    .rtk_with(rtk),
            ))
            .build()
            .unwrap();
        let session = runtime.session(SessionOptions::default()).await.unwrap();
        let mut run = session.start(UserInput::text("run it")).await.unwrap();
        let mut started_command = None;
        while let Some(event) = run.next_event().await {
            if let RunEvent::ToolStarted { metadata, .. } = event {
                started_command = metadata.command_line_text().map(str::to_owned);
            }
        }
        run.outcome().await.unwrap();

        let approved_command = {
            let requests = approvals
                .requests
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let CapabilityOperation::ExecuteProcess(approved) =
                requests[0].capability().operation()
            else {
                panic!("shell approval must contain typed process facts");
            };
            approved.invocation().shell_command().map(str::to_owned)
        };
        let recorded_commands = jsonl_files(&projects_dir)
            .iter()
            .flat_map(|path| {
                std::fs::read_to_string(path)
                    .unwrap()
                    .lines()
                    .filter_map(|line| {
                        serde_json::from_str::<serde_json::Value>(line)
                            .unwrap()
                            .pointer("/message/content/0/input/command")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_owned)
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let hook_commands = {
            let envelopes = gate
                .envelopes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let capability = &envelopes[0]["payload"]["capability"];
            ["shell_command", "requested_command"]
                .into_iter()
                .filter_map(|field| Some((field.to_owned(), capability.get(field)?.clone())))
                .collect::<serde_json::Map<_, _>>()
                .into()
        };
        FakeRtkOutcome {
            started_command,
            approved_command,
            hook_commands,
            output: std::fs::read_to_string(root.path().join("out.txt")).unwrap(),
            recorded_commands,
        }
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

    fn jsonl_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut found = Vec::new();
        let mut pending = vec![dir.to_path_buf()];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                } else if path.extension().is_some_and(|ext| ext == "jsonl") {
                    found.push(path);
                }
            }
        }
        found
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
