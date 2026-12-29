use agent_client_protocol::v1::schema::{
    SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelectOption,
};
use pretty_assertions::assert_eq;

use super::{check, person_options, RuntimeOptionError, RuntimeOptions};
use crate::agent_runtime::AgentRuntime;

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
// or one of category model or mode, never what the run sets for its
// permission mode or a choice about the person's data, and, once seen, only an option the
// agent offers. A value is the first turn's to check, as the agent may
// offer more than it showed then; so is any option of an unseen runtime.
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
            "a value not seen, which the turn checks",
            devin,
            options(&[("platform", "solaris")]),
            Some(&offered),
            Ok(()),
        ),
        (
            "Kiro's autopilot, which names no category",
            AgentRuntime::Kiro,
            options(&[("autopilot", "on")]),
            None,
            Err(RuntimeOptionError::PermissionMode {
                agent: "Kiro",
                id: "autopilot".into(),
            }),
        ),
        (
            "a choice about the person's data",
            AgentRuntime::Kiro,
            options(&[("contentCollection", "enabled")]),
            None,
            Err(RuntimeOptionError::PersonsOwn {
                agent: "Kiro",
                id: "contentCollection".into(),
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

// Covers: which offered options the runtime list shows a person: every
// settable one for Claude Code and Antigravity, only `platform` for Devin
// and `effortLevel` for Kiro, so an option either adds later stays hidden,
// and none on rho's loop.
// Owner: runtime options (the list `rho/runtime/list` serves).
#[test]
fn a_person_chooses_every_option_but_hidden_ones() {
    let offered = vec![
        select("org_id", "org", &["org"]),
        select("repos", "", &["", "a/b"]),
        select("platform", "linux", &["linux", "macos"]),
        select("effortLevel", "high", &["high"]),
        select("added_later", "x", &["x"]),
        select("model", "m", &["m"]),
        select("devin_version", "d", &["d"]),
    ];
    let listed = |runtime| {
        person_options(runtime, &offered)
            .map(|option| option.id)
            .collect::<Vec<_>>()
    };
    let ids = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
    // Every settable option: all but the runtime's model.
    let every = ids(&[
        "org_id",
        "repos",
        "platform",
        "effortLevel",
        "added_later",
        "devin_version",
    ]);

    assert_eq!(
        [
            AgentRuntime::Rho,
            AgentRuntime::ClaudeCli,
            AgentRuntime::Antigravity,
            AgentRuntime::Devin,
            AgentRuntime::Kiro,
        ]
        .map(listed),
        [
            Vec::new(),
            every.clone(),
            every,
            ids(&["platform"]),
            ids(&["effortLevel"])
        ]
    );
}
