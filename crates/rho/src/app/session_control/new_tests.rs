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

// Covers: an outside agent's `new` on another machine names this machine,
// via its token, as the session's starter only to a machine whose rho takes
// such a starter; one before that is refused as needing an update, rather
// than open a session started by nobody there.
// Owner: session-control new (the machine-starter feature gate).
#[test]
fn a_machine_starts_sessions_only_where_rho_takes_a_machine_starter() {
    let this = DaemonId::new("1b4e28ba-2fa1-11d2-883f-0016d3cca427").unwrap();
    let workstation = DaemonIdentity::new(
        DaemonId::new("6ba7b810-9dad-11d1-80b4-00c04fd430c8").unwrap(),
        "workstation",
    );
    let started = |features: &[DaemonFeature]| {
        machine_starter(
            this.clone(),
            "grok",
            &workstation,
            &features.iter().copied().collect(),
        )
        .map_err(|error| error.to_string())
    };

    assert_eq!(
        [
            started(&[DaemonFeature::Mesh, DaemonFeature::MachineStarter]),
            started(&[DaemonFeature::Mesh]),
        ],
        [
            Ok(MachineStarter::new(this.clone(), Some("grok".to_owned()))),
            Err(
                "update rho on workstation to start sessions there from outside a session"
                    .to_owned()
            ),
        ]
    );
}
