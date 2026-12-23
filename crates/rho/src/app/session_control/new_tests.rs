use pretty_assertions::assert_eq;
use rho_protocol::ModelChoice;

use super::*;

// Covers: a child choice cannot raise an existing cap on a linked start.
// Owner: session control's outgoing grant.
#[test]
fn a_linked_start_sends_the_stricter_mode() {
    use PermissionMode::{Bypass, Plan, Supervised};

    let sent = |prior: Option<PermissionMode>, choice| {
        let mut grant = CallerContext::ROOT;
        grant.scope.max_mode = prior.map(ModeCap);
        let tightened = tighten(&mut grant, choice);
        let wire = rho_protocol::SessionGrant::from(grant);
        (wire.max_permission_mode, tightened)
    };
    assert_eq!(
        [
            sent(None, Plan),
            sent(Some(Bypass), Supervised),
            sent(Some(Plan), Bypass)
        ],
        [
            (Some(Plan.into()), Some(Plan)),
            (Some(Supervised.into()), Some(Supervised)),
            (Some(Plan.into()), None)
        ]
    );
}

fn choice(provider: &str, model: &str) -> ModelChoice {
    ModelChoice {
        model: ModelRef {
            provider: provider.into(),
            model: model.into(),
        },
        label: model.into(),
        reasoning: None,
    }
}

// Covers: `new`'s model is found as provider/model, or as a model id only
// one provider offers; an ambiguous or unknown one is refused with what the
// session offers.
// Owner: session-control new.
#[test]
fn a_model_is_chosen_by_provider_and_id() {
    let offered = [
        choice("openai", "gpt"),
        choice("azure", "gpt"),
        choice("xai", "grok"),
    ];
    let chosen = |wanted| {
        choose_model(&OfferedModels::listed(&offered), wanted).map_err(|error| error.to_string())
    };

    assert_eq!(
        [chosen("azure/gpt"), chosen("grok"), chosen("gpt")],
        [
            Ok(offered[1].model.clone()),
            Ok(offered[2].model.clone()),
            Err("model \"gpt\" does not name one model the session offers; name it as provider/model, one of: openai/gpt, azure/gpt, xai/grok".into()),
        ]
    );
}

// Covers: an outside agent's `new` on another machine names this machine
// as the session's starter only to a machine whose rho takes such a
// starter; one before that is refused as needing an update, rather than
// open a session started by nobody there.
// Owner: session-control new (the machine-starter feature gate).
#[test]
fn a_machine_starts_sessions_only_where_rho_takes_a_machine_starter() {
    let workstation = DaemonIdentity::new(
        DaemonId::new("6ba7b810-9dad-11d1-80b4-00c04fd430c8").unwrap(),
        "workstation",
    );
    let started = |features: &[DaemonFeature]| {
        takes_machine_starters(&workstation, &features.iter().copied().collect())
            .map_err(|error| error.to_string())
    };

    assert_eq!(
        [
            started(&[DaemonFeature::Mesh, DaemonFeature::MachineStarter]),
            started(&[DaemonFeature::Mesh]),
        ],
        [
            Ok(()),
            Err(
                "update rho on workstation to start sessions there from outside a session"
                    .to_owned()
            ),
        ]
    );
}

// Covers: `new` asks for a daemon that runs rho's agents on other runtimes
// exactly when it names an agent of rho's with Claude Code; a session on
// rho's loop or as the runtime's own agent opens on any daemon, and no
// update lets Devin run an agent of rho's, or Claude Code Devin's.
// Owner: session-control new (the agent-runtimes feature gate).
#[test]
fn only_an_agent_of_rhos_on_claude_code_needs_a_daemon_that_runs_it() {
    let needs = |agent: Option<&str>, runtime: Option<&str>| {
        let params: NewParams = serde_json::from_value(serde_json::json!({
            "workspace": "/work",
            "prompt": "go",
            "agent": agent,
            "runtime": runtime,
        }))
        .unwrap();
        rhos_agent_on_claude_code(&params).map(str::to_owned)
    };

    assert_eq!(
        [
            needs(Some("lead"), Some("claude-cli")),
            needs(Some("claude-cli"), Some("claude-cli")),
            needs(Some("devin"), Some("claude-cli")),
            needs(None, Some("claude-cli")),
            needs(Some("lead"), Some("devin")),
            needs(Some("lead"), Some("rho")),
            needs(Some("lead"), None),
        ],
        [Some("lead".to_owned()), None, None, None, None, None, None]
    );
}
