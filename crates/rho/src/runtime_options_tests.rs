use agent_client_protocol::v1::schema::{
    SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelectOption,
};
use pretty_assertions::assert_eq;

use super::{check, RuntimeOptionError, RuntimeOptions};
use crate::agent::AgentRuntime;

fn select(id: &str, current: &str, values: &[&str]) -> SessionConfigOption {
    SessionConfigOption::select(
        id.to_owned(),
        id.to_owned(),
        current.to_owned(),
        values
            .iter()
            .map(|value| SessionConfigSelectOption::new(value.to_string(), value.to_string()))
            .collect::<Vec<_>>(),
    )
}

fn options(pairs: &[(&str, &str)]) -> RuntimeOptions {
    pairs
        .iter()
        .map(|(id, value)| (id.to_string(), value.to_string()))
        .collect::<std::collections::BTreeMap<_, _>>()
        .into()
}

// Covers: what a session's runtime options may name, before any session
// showed the agent's options and after: never on rho's loop, never the
// option the runtime's model is (Devin's `devin_version` has no category)
// or one of category model or mode, and, once seen, only an option the
// agent offers with a value it takes; a refused value names the values
// taken. An unseen runtime takes anything else, for its first turn to
// check.
// Owner: runtime options (the check every entry point shares).
#[test]
fn runtime_options_are_checked_against_what_the_agent_offers() {
    let offered = vec![
        select("platform", "linux", &["linux", "macos", "windows"]),
        select("devin_version", "devin-2-5", &["devin-2-5"]),
        select("mode", "default", &["default", "plan"]).category(SessionConfigOptionCategory::Mode),
        select("effort", "low", &["low"]).category(SessionConfigOptionCategory::Model),
    ];
    let devin = AgentRuntime::Devin;
    let cases = [
        (
            "unseen",
            devin,
            options(&[("platform", "solaris")]),
            None,
            Ok(()),
        ),
        (
            "offered",
            devin,
            options(&[("platform", "macos")]),
            Some(&offered),
            Ok(()),
        ),
        (
            "on rho",
            AgentRuntime::Rho,
            options(&[("platform", "macos")]),
            None,
            Err(RuntimeOptionError::OnRho {
                options: "`platform`".into(),
            }),
        ),
        (
            "the runtime's model, unseen",
            devin,
            options(&[("devin_version", "devin-2-5")]),
            None,
            Err(RuntimeOptionError::Model {
                agent: "Devin",
                id: "devin_version".into(),
            }),
        ),
        (
            "a model category",
            devin,
            options(&[("effort", "low")]),
            Some(&offered),
            Err(RuntimeOptionError::Model {
                agent: "Devin",
                id: "effort".into(),
            }),
        ),
        (
            "a mode category",
            devin,
            options(&[("mode", "plan")]),
            Some(&offered),
            Err(RuntimeOptionError::PermissionMode {
                agent: "Devin",
                id: "mode".into(),
            }),
        ),
        (
            "not offered",
            devin,
            options(&[("platfrom", "macos")]),
            Some(&offered),
            Err(RuntimeOptionError::Unknown {
                agent: "Devin",
                id: "platfrom".into(),
                offered: "`platform`".into(),
            }),
        ),
        (
            "a value not offered",
            devin,
            options(&[("platform", "solaris")]),
            Some(&offered),
            Err(RuntimeOptionError::Value {
                agent: "Devin",
                id: "platform".into(),
                value: "solaris".into(),
                values: "`linux`, `macos`, `windows`".into(),
            }),
        ),
    ];
    for (case, runtime, options, offered, expected) in cases {
        assert_eq!(
            check(runtime, &options, offered.map(Vec::as_slice)),
            expected,
            "{case}"
        );
    }
}
