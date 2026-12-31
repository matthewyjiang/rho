use pretty_assertions::assert_eq;
use rho_providers::model::ReasoningCapabilities;
use rho_providers::reasoning::ReasoningLevel;

use super::{
    resume_argv, HerdrResumeKey, HerdrSync, HerdrSyncStep, ResumeLaunchOptions, ResumeSelection,
};
use crate::herdr::HerdrSession;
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

fn key(session_id: Option<&str>, permission_mode: PermissionMode) -> HerdrResumeKey {
    HerdrResumeKey {
        session_id: session_id.map(str::to_string),
        selection: selection(
            ("openai", "gpt-5.5", "api-key"),
            ReasoningLevel::High,
            permission_mode,
        ),
        config_modified: None,
    }
}

fn session(id: &str) -> HerdrSession {
    HerdrSession {
        id: id.into(),
        resume_argv: Some(vec!["rho".into(), "--resume".into(), id.into()]),
    }
}

// Covers: Herdr keeps the first session id a source reports and ignores a
// different one, and takes a resume command only on a pane claim. So until a
// claim is confirmed Rho claims again (a timed-out startup claim is retried),
// a session Herdr may hold that differs from the current one is released and
// reclaimed (even if its report was never confirmed), a same-session pin change
// is updated in place, and unchanged state sends nothing.
// Owner: herdr sync policy
#[test]
fn herdr_sync_steps_by_session_transition() {
    let plan = PermissionMode::Plan;
    let edits = PermissionMode::AllowEdits;
    let a = || Some("a".to_string());
    let cases = [
        (
            "unchanged",
            Some(key(Some("a"), plan)),
            a(),
            key(Some("a"), plan),
            Some(session("a")),
            HerdrSyncStep::InSync,
        ),
        (
            "claim unconfirmed, no session",
            None,
            None,
            key(None, plan),
            None,
            HerdrSyncStep::Claim(None),
        ),
        (
            "claim unconfirmed; retry with session",
            None,
            a(),
            key(Some("a"), plan),
            Some(session("a")),
            HerdrSyncStep::Claim(Some(session("a"))),
        ),
        (
            "claimed, first session",
            Some(key(None, plan)),
            None,
            key(Some("a"), plan),
            Some(session("a")),
            HerdrSyncStep::Report(session("a")),
        ),
        (
            "same session, new pins",
            Some(key(Some("a"), plan)),
            a(),
            key(Some("a"), edits),
            Some(session("a")),
            HerdrSyncStep::Report(session("a")),
        ),
        (
            "session switched",
            Some(key(Some("a"), plan)),
            a(),
            key(Some("b"), plan),
            Some(session("b")),
            HerdrSyncStep::Reclaim(Some(session("b"))),
        ),
        (
            "session dropped",
            Some(key(Some("a"), plan)),
            a(),
            key(None, plan),
            None,
            HerdrSyncStep::Reclaim(None),
        ),
        (
            "switched before first confirm",
            None,
            a(),
            key(Some("b"), plan),
            Some(session("b")),
            HerdrSyncStep::Reclaim(Some(session("b"))),
        ),
        (
            "dropped before first confirm",
            None,
            a(),
            key(None, plan),
            None,
            HerdrSyncStep::Reclaim(None),
        ),
    ];

    for (name, accepted, held, current, current_session, expected) in cases {
        let sync = HerdrSync {
            built: None,
            accepted,
            held,
        };
        assert_eq!(sync.step(&current, current_session), expected, "{name}");
    }
}

// Covers: after a confirmed release the pane is unclaimed, so a re-claim that
// failed must be retried as a claim (Herdr rejects session updates until one
// lands), for both a switched and a dropped session.
// Owner: herdr sync policy
#[test]
fn failed_reclaim_after_release_claims_again() {
    let plan = PermissionMode::Plan;
    let cases = [
        (
            "switched",
            key(Some("b"), plan),
            Some(session("b")),
            HerdrSyncStep::Claim(Some(session("b"))),
        ),
        ("dropped", key(None, plan), None, HerdrSyncStep::Claim(None)),
    ];

    for (name, current, current_session, expected) in cases {
        let mut sync = HerdrSync {
            built: None,
            accepted: Some(key(Some("a"), plan)),
            held: Some("a".into()),
        };
        sync.note_released();
        sync.note_sent(current_session.as_ref());

        assert_eq!(sync.step(&current, current_session), expected, "{name}");
    }
}

// Covers: a session started with `--agent` whose live model is what the agent
// binds must not pin `--model`, since the relaunch's agent binding already
// selects it and an explicit pin only makes restore stricter.
// Owner: resume command policy (agent baseline)
#[test]
fn agent_bound_model_is_not_drift() {
    use rho_other_agents::prompt_policy::PromptPolicy;
    use rho_sessions::agent::{
        AgentDefinition, AgentId, AgentRuntimeSpec, ModelPolicy, ModelSelection, ToolPolicy,
    };

    let definition = AgentDefinition {
        id: AgentId::new("local").unwrap(),
        description: "local".into(),
        prompt: PromptPolicy::Extend("instructions".into()),
        runtime: AgentRuntimeSpec::Rho {
            tools: ToolPolicy::All,
            model: ModelPolicy::Select(ModelSelection {
                provider: Some("openai".into()),
                model: "gpt-5.5-mini".into(),
                auth: Some("api-key".into()),
                fast: false,
            }),
            reasoning: Some(ReasoningLevel::Low),
        },
        starter_hears: rho_sessions::agent::StarterHears::TurnEnds,
        session_model: rho_sessions::agent::SessionModel::StartedSessions,
        compact_when_quiet: false,
    };
    let host = rho_sessions::config::Config {
        reasoning: ReasoningLevel::High,
        permission_mode: PermissionMode::Plan,
        ..rho_sessions::config::Config::with_model(
            "anthropic",
            "claude-opus-4-8",
            "anthropic-api-key",
        )
    };
    let baseline =
        ResumeSelection::from_config(&rho_sessions::app::relaunch_config(&definition, &host));
    let live = selection(
        ("openai", "gpt-5.5-mini", "api-key"),
        ReasoningLevel::Low,
        PermissionMode::Plan,
    );
    let launch = ResumeLaunchOptions {
        agent: Some("local".into()),
        ..ResumeLaunchOptions::default()
    };

    let argv = resume_argv(
        &launch,
        &live,
        Some(&baseline),
        &ReasoningCapabilities::Unknown,
        "session-1",
    );

    assert_eq!(
        argv,
        vec!["rho", "--agent", "local", "--resume", "session-1"]
    );
}
