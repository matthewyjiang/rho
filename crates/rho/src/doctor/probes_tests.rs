use pretty_assertions::assert_eq;
use rho_providers::{model::provider_models::ProviderModelHealth, provider};

use super::*;

// Covers: the disabled gate plans nothing; the live gate plans an endpoint
// probe only for the active provider or a user-configured host, then the
// binaries. Unused built-in defaults are not probed, nor is rtk when
// `[behavior].rtk` is off. The active host is the argument, not the
// conversation model's, so an unsaved session provider is still planned.
// Owner: pure unit
#[test]
fn plan_follows_gate_and_selected_or_configured_hosts() {
    let config = Config::default();

    assert!(plan_probes(
        &config,
        /*active_provider*/ "",
        DoctorProbeGate::Disabled
    )
    .is_empty());
    assert_eq!(
        plan_probes(&config, /*active_provider*/ "", DoctorProbeGate::Live),
        vec![
            DoctorProbeId::Claude,
            DoctorProbeId::Antigravity,
            DoctorProbeId::Devin,
            DoctorProbeId::Rtk,
            DoctorProbeId::Daemon,
        ]
    );
    let rtk_off = Config {
        rtk: false,
        ..Config::default()
    };
    assert_eq!(
        plan_probes(&rtk_off, /*active_provider*/ "", DoctorProbeGate::Live),
        vec![
            DoctorProbeId::Claude,
            DoctorProbeId::Antigravity,
            DoctorProbeId::Devin,
            DoctorProbeId::Daemon,
        ]
    );

    let active = Config::with_model("ollama", "local-model", "none");
    assert_endpoint_then_binaries(
        &active,
        &active.expect_conversation_model().provider,
        "ollama",
    );

    let mut configured = Config::default();
    configured
        .providers
        .set_endpoint("ollama", rho_providers::provider::OLLAMA_API_BASE)
        .unwrap();
    assert_endpoint_then_binaries(&configured, /*active_provider*/ "", "ollama");

    let unsaved = Config::default();
    assert_endpoint_then_binaries(&unsaved, "ollama", "ollama");
}

fn assert_endpoint_then_binaries(config: &Config, active_provider: &str, provider: &str) {
    let probes = plan_probes(config, active_provider, DoctorProbeGate::Live);
    let DoctorProbeId::ProviderEndpoint {
        provider: planned,
        endpoint,
    } = &probes[0]
    else {
        panic!("expected an endpoint probe first, got {:?}", probes[0]);
    };
    assert_eq!(planned, provider);
    assert!(
        provider::provider_descriptor(provider)
            .is_some_and(|descriptor| descriptor.probes_configured_endpoint()),
        "{provider} does not expose a model endpoint"
    );
    assert_eq!(
        config.resolved_provider_endpoint(provider).as_ref(),
        Some(endpoint)
    );
    assert_eq!(
        &probes[1..],
        &[
            DoctorProbeId::Claude,
            DoctorProbeId::Antigravity,
            DoctorProbeId::Devin,
            DoctorProbeId::Rtk,
            DoctorProbeId::Daemon,
        ]
    );
}

// Covers: placeholder rows, timed-out rows, and finished rows all cover the
// same identities so a probe never leaves a stale row behind.
// Owner: pure unit
#[test]
fn placeholders_and_results_cover_the_same_rows() {
    let ids = |checks: &[DoctorCheck]| {
        checks
            .iter()
            .map(|check| check.id.clone())
            .collect::<Vec<_>>()
    };
    let claude_ids = vec![DoctorCheckId::ClaudeAuth, DoctorCheckId::ClaudeBinary];

    let checking = placeholder_checks(&DoctorProbeId::Claude);
    assert_eq!(ids(&checking), claude_ids);
    assert!(checking
        .iter()
        .all(|check| check.status == DoctorStatus::Checking && check.summary == "checking"));

    let timed_out = probe_checks(
        &DoctorProbeOutcome::TimedOut(DoctorProbeId::Claude),
        "openai",
    );
    assert_eq!(ids(&timed_out), claude_ids);
    assert!(timed_out
        .iter()
        .all(|check| check.status == DoctorStatus::Warn && check.summary == "timed out"));

    let failed = probe_checks(&DoctorProbeOutcome::Failed(DoctorProbeId::Rtk), "openai");
    assert_eq!(ids(&failed), vec![DoctorCheckId::Rtk]);
    assert_eq!(
        (failed[0].status, failed[0].summary.as_str()),
        (DoctorStatus::Warn, "probe failed")
    );
}

fn ollama_endpoint_id() -> DoctorProbeId {
    DoctorProbeId::ProviderEndpoint {
        provider: "ollama".into(),
        endpoint: rho_providers::provider::OLLAMA_API_BASE.parse().unwrap(),
    }
}

// Covers: a hung or panicked active host must fail `rho doctor`; the same
// outcome on an unused configured host stays informational so CI still
// gates on the selected setup.
// Owner: pure unit
#[test]
fn timed_out_or_failed_active_endpoint_fails_ci() {
    let id = ollama_endpoint_id();
    for (name, outcome, summary) in [
        (
            "active timeout",
            DoctorProbeOutcome::TimedOut(id.clone()),
            "timed out",
        ),
        (
            "active failure",
            DoctorProbeOutcome::Failed(id.clone()),
            "probe failed",
        ),
    ] {
        let checks = probe_checks(&outcome, "ollama");
        assert_eq!(
            (checks[0].status, checks[0].summary.as_str()),
            (DoctorStatus::Fail, summary),
            "{name}"
        );
    }

    let unused = probe_checks(
        &DoctorProbeOutcome::TimedOut(ollama_endpoint_id()),
        "openai",
    );
    assert_eq!(unused[0].status, DoctorStatus::Info);
}

// Covers: finished outcomes become the rows their placeholders reserved,
// with the status each outcome implies.
// Owner: pure unit
#[test]
fn outcomes_map_to_rows() {
    let rows = |checks: Vec<DoctorCheck>| {
        checks
            .into_iter()
            .map(|check| (check.id, check.status))
            .collect::<Vec<_>>()
    };
    for (case, outcome, expected) in [
        (
            "rtk unavailable",
            DoctorProbeOutcome::Rtk { available: false },
            vec![(DoctorCheckId::Rtk, DoctorStatus::Info)],
        ),
        (
            "active endpoint reachable",
            DoctorProbeOutcome::ProviderEndpoint {
                provider: "ollama".into(),
                health: ProviderModelHealth::ReachableWithModels { model_count: 1 },
            },
            vec![(
                DoctorCheckId::ProviderEndpoint {
                    provider: "ollama".into(),
                },
                DoctorStatus::Ok,
            )],
        ),
    ] {
        assert_eq!(rows(probe_checks(&outcome, "ollama")), expected, "{case}");
    }
}

// Covers: a hung `rtk --version` child must be killed and reaped instead of
// pinning doctor past the 2s probe budget.
// Owner: OS or process
#[cfg(unix)]
#[tokio::test]
async fn hung_rtk_probe_is_killed_within_budget() {
    let mut command = tokio::process::Command::new("sh");
    command.args(["-c", "sleep 30"]);
    // The budget is injected so the test need not wait out the real 2 s one.
    // Without the kill the probe would wait out the 30 s child. The 5 s bound
    // is a tripwire between the 50 ms budget and that 30 s child, loose enough
    // for a loaded runner; locally the probe returns in about 58 ms.
    let budget = std::time::Duration::from_millis(50);
    let started = std::time::Instant::now();
    assert!(!super::probe_rtk_command(command, budget).await);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "hung probe must not outlive its {budget:?} budget by much, elapsed {:?}",
        started.elapsed()
    );
}
