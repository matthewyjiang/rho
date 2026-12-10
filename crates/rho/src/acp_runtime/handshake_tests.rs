use agent_client_protocol::v1::schema::{
    SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelectOption,
};
use pretty_assertions::assert_eq;

use super::runtime_choices;
use crate::{acp_runtime::policy::SessionConfigChoice, runtime_options::RuntimeOptions};

fn select(id: &str, category: Option<SessionConfigOptionCategory>) -> SessionConfigOption {
    let option = SessionConfigOption::select(
        id.to_owned(),
        id.to_owned(),
        "a".to_owned(),
        vec![SessionConfigSelectOption::new(
            "a".to_owned(),
            "a".to_owned(),
        )],
    );
    match category {
        Some(category) => option.category(category),
        None => option,
    }
}

fn choice(id: &str, value: &str) -> SessionConfigChoice {
    SessionConfigChoice {
        id: id.to_owned().into(),
        value: value.to_owned().into(),
    }
}

// Covers: a run's runtime options become choices, set before the policy's
// own, but never one that sets what fences the run: an option the policy
// sets itself (its model), or one the agent marks as its model or mode,
// which would undo the permission mode rho checked. Those fail the run
// before its prompt, naming the option.
// Owner: ACP session setup (runtime options).
#[test]
fn runtime_options_never_set_what_fences_the_run() {
    let own = [choice("devin_version", "devin-2-5")];
    let offered = [
        select("platform", None),
        select("devin_version", None),
        select("mode", Some(SessionConfigOptionCategory::Mode)),
        select("effort", Some(SessionConfigOptionCategory::Model)),
    ];
    let chosen = |pairs: &[(&str, &str)]| {
        let options: RuntimeOptions = pairs
            .iter()
            .map(|(id, value)| (id.to_string(), value.to_string()))
            .collect::<std::collections::BTreeMap<_, _>>()
            .into();
        runtime_choices(&own, &offered, &options).map_err(|error| error.message)
    };
    let refused = |id: &str| {
        Err(format!(
            "acp: runtime option `{id}`: the run's model or permission mode sets it; choose that instead"
        ))
    };

    assert_eq!(
        [
            chosen(&[("platform", "macos")]),
            chosen(&[("devin_version", "devin-swe21-low")]),
            chosen(&[("mode", "bypassPermissions")]),
            chosen(&[("effort", "max")]),
        ],
        [
            Ok(vec![choice("platform", "macos")]),
            refused("devin_version"),
            refused("mode"),
            refused("effort"),
        ]
    );
}
