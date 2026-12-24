use pretty_assertions::assert_eq;
use rho_protocol::{AgentRuntime, ContextHandoff, HandoffSide, ModelRef};

use super::summary_preamble;

// Covers: the first prompt of an agent's conversation after a handoff moved
// a session to its runtime carries the handoff's summary, named for what
// wrote it; a handoff that wrote no summary adds nothing.
// Owner: daemon sessions handed off to an external runtime.
#[test]
fn a_handoff_to_another_runtime_seeds_the_agent_with_its_summary() {
    let rho = HandoffSide::new(
        AgentRuntime::Rho,
        Some(ModelRef {
            provider: "anthropic".into(),
            model: "claude-opus-5-5".into(),
        }),
    );
    let claude = HandoffSide::new(AgentRuntime::ClaudeCli, None);
    let antigravity = HandoffSide::new(AgentRuntime::Antigravity, None);
    let cases = [
        (
            "from Rho names its model",
            ContextHandoff::new(rho.clone(), claude.clone()).with_summary("did X"),
            Some("<handoff_summary from=\"Rho · claude-opus-5-5\">\ndid X\n</handoff_summary>"),
        ),
        (
            "from an agent with no model names its runtime",
            ContextHandoff::new(claude.clone(), antigravity).with_summary("did Y"),
            Some("<handoff_summary from=\"Claude Code\">\ndid Y\n</handoff_summary>"),
        ),
        (
            "one with no summary adds nothing",
            ContextHandoff::new(rho, claude),
            None,
        ),
    ];

    for (name, handoff, expected) in cases {
        assert_eq!(summary_preamble(&handoff).as_deref(), expected, "{name}");
    }
}
