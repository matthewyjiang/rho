use pretty_assertions::assert_eq;
use rho_protocol::ModelChoice;

use super::*;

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
// exactly when it names an agent of rho's with another runtime; a session
// on rho's loop or as the runtime's own agent still opens on any daemon.
// Owner: session-control new (the agent-runtimes feature gate).
#[test]
fn only_an_agent_on_another_runtime_needs_a_daemon_that_runs_it() {
    let needs = |agent: Option<&str>, runtime: Option<&str>| {
        let params: NewParams = serde_json::from_value(serde_json::json!({
            "workspace": "/work",
            "prompt": "go",
            "agent": agent,
            "runtime": runtime,
        }))
        .unwrap();
        agent_on_another_runtime(&params).map(|(agent, runtime)| (agent.to_owned(), runtime))
    };

    assert_eq!(
        [
            needs(Some("lead"), Some("claude-cli")),
            needs(Some("claude-cli"), Some("claude-cli")),
            needs(None, Some("claude-cli")),
            needs(Some("lead"), Some("rho")),
            needs(Some("lead"), None),
        ],
        [
            Some(("lead".to_owned(), AgentRuntime::ClaudeCli)),
            None,
            None,
            None,
            None,
        ]
    );
}
