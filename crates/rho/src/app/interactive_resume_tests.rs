use clap::Parser;
use pretty_assertions::assert_eq;
use rho_providers::model::{ReasoningCapabilities, ReasoningLevelSet};
use rho_providers::reasoning::ReasoningLevel;

use crate::tui::{resume_argv, ResumeLaunchOptions, ResumeSelection};
use rho_other_agents::permission::PermissionMode;

fn selection(
    (provider, model, auth): (&str, &str, &str),
    reasoning: ReasoningLevel,
    permission_mode: PermissionMode,
) -> ResumeSelection {
    ResumeSelection {
        provider: provider.into(),
        model: model.into(),
        auth: auth.into(),
        reasoning,
        permission_mode,
    }
}

// Covers: the Herdr resume command must reopen the same session with the live
// selection where it drifted from config, leave matching values to config (an
// explicit --model is stricter than a plain resume), repeat launch-only flags,
// parse as a real Rho command line, and stay within Herdr's argv rules.
// Owner: resume command policy
#[test]
fn resume_argv_pins_only_drift_from_config() {
    let codex = ("openai-codex", "gpt-6-astra", "codex");
    let levels = ReasoningCapabilities::Levels(ReasoningLevelSet::new(vec![
        ReasoningLevel::Low,
        ReasoningLevel::High,
    ]));
    let live = selection(codex, ReasoningLevel::High, PermissionMode::AllowEdits);
    let cases = [
        (
            "matches config",
            ResumeLaunchOptions::default(),
            live.clone(),
            Some(live.clone()),
            levels.clone(),
            vec!["rho", "--resume", "session-1"],
        ),
        (
            "model drift pins model, auth, and reasoning",
            ResumeLaunchOptions::default(),
            live.clone(),
            Some(selection(
                ("openai", "gpt-5.5", "api-key"),
                ReasoningLevel::High,
                PermissionMode::AllowEdits,
            )),
            levels.clone(),
            vec![
                "rho",
                "--model",
                "openai-codex/gpt-6-astra",
                "--auth",
                "codex",
                "--reasoning",
                "high",
                "--resume",
                "session-1",
            ],
        ),
        (
            "reasoning and permission drift only",
            ResumeLaunchOptions::default(),
            live.clone(),
            Some(selection(codex, ReasoningLevel::Low, PermissionMode::Plan)),
            levels.clone(),
            vec![
                "rho",
                "--reasoning",
                "high",
                "--permission-mode",
                "allow_edits",
                "--resume",
                "session-1",
            ],
        ),
        (
            "unreadable config pins everything; launch flags repeat",
            ResumeLaunchOptions {
                agent: Some("reviewer".into()),
                definition: None,
                no_system_prompt: true,
                no_tools: true,
                no_subagents: true,
                minimal: true,
            },
            live.clone(),
            None,
            ReasoningCapabilities::Unknown,
            vec![
                "rho",
                "--agent",
                "reviewer",
                "--no-system-prompt",
                "--no-tools",
                "--no-subagents",
                "--minimal",
                "--model",
                "openai-codex/gpt-6-astra",
                "--auth",
                "codex",
                "--reasoning",
                "high",
                "--permission-mode",
                "allow_edits",
                "--resume",
                "session-1",
            ],
        ),
        (
            "keyless auth and fixed reasoning are not pinned",
            ResumeLaunchOptions::default(),
            selection(
                ("ollama", "team/model:q8", "none"),
                ReasoningLevel::Medium,
                PermissionMode::Plan,
            ),
            Some(live.clone()),
            ReasoningCapabilities::NotConfigurable,
            vec![
                "rho",
                "--model",
                "ollama/team/model:q8",
                "--permission-mode",
                "plan",
                "--resume",
                "session-1",
            ],
        ),
    ];

    for (name, launch, live, configured, capabilities, expected) in cases {
        let argv = resume_argv(
            &launch,
            &live,
            configured.as_ref(),
            &capabilities,
            "session-1",
        );

        assert_eq!(argv, expected, "{name}");
        assert!(crate::herdr::resume_argv_is_valid(&argv), "{name}");
        let command = argv.iter().position(|arg| arg == "rho").unwrap();
        let cli = crate::cli::Cli::try_parse_from(&argv[command..])
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(cli.resume, Some(Some("session-1".into())), "{name}");
        assert!(cli.command.is_none(), "{name}");
    }
}
