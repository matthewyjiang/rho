use pretty_assertions::assert_eq;

use super::*;

const TOOK_IT: &str = "I1222 server.go:239] ACP Request received: session/new\n";
const REJECTED: &str = "I1222 server.go:239] ACP Request received: session/new\nW1222 session_handlers.go:158] Agent \"rho-run-1\" not found, falling back to default\n";

// Covers: a run goes on only when agy's log shows the request and does not
// name the run's agent, and only a conversation that passed is reopened, not
// another one in the same run directory. Log lines are agy 1.6.2's. Kills:
// a missing or an earlier run's log taken for consent, a refused
// conversation recorded.
// Owner: Antigravity agent check; the driver tests cover that a refusal
// sends no prompt.
#[test]
fn only_a_conversation_on_the_runs_agent_goes_on_and_reopens() {
    for (log, goes_on) in [
        (Some(TOOK_IT), true),
        (Some(REJECTED), false),
        (Some(""), false),
        (None, false),
    ] {
        let run_dir = tempfile::tempdir().unwrap();
        let check = AgentCheck::prepare(run_dir.path()).unwrap();
        if let Some(log) = log {
            std::fs::write(check.log(), log).unwrap();
        }
        assert_eq!(
            (
                check.may_reopen("one").is_ok(),
                check.opened("rho-run-1", "one", Some("1.6.2")).is_ok(),
                check.may_reopen("one").is_ok(),
                check.may_reopen("another").is_ok(),
            ),
            (false, goes_on, goes_on, false),
            "{log:?}"
        );
        // The next run keeps the record, not the log.
        let next = AgentCheck::prepare(run_dir.path()).unwrap();
        assert_eq!(
            (next.log().exists(), next.may_reopen("one").is_ok()),
            (false, goes_on),
            "{log:?}"
        );
    }
}
