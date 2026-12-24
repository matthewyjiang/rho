use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::{AgentRuntime, SessionCapability, SessionCapabilityStatus};

use super::{CommandContext, CommandId, SessionEngine};

// Covers: a model capability gates its command without hiding session commands.
// Owner: command discovery policy
#[test]
fn discovery_depends_on_the_required_capability() {
    for (fast_mode_supported, expected) in
        [(false, [false, true, true]), (true, [true, false, true])]
    {
        let context = CommandContext {
            fast_mode_supported,
            persistent_reasoning_supported: !fast_mode_supported,
            engine: Arc::default(),
        };
        assert_eq!(
            [CommandId::Fast, CommandId::Persistent, CommandId::Limits]
                .map(|command| context.is_discoverable(command)),
            expected,
        );
    }
}

// Covers: only a command that needs what the session lacks is hidden and
// refused, with the daemon's reason, whatever the runtime is.
// Owner: command discovery policy
#[test]
fn a_command_the_runtime_cannot_run_is_refused_with_its_reason() {
    let reason = "it compacts its own context";
    let context = CommandContext {
        fast_mode_supported: true,
        persistent_reasoning_supported: true,
        engine: Arc::new(SessionEngine {
            runtime: AgentRuntime::Unknown,
            capabilities: vec![
                SessionCapabilityStatus::new(SessionCapability::Hooks, /*unavailable*/ None),
                SessionCapabilityStatus::new(SessionCapability::Compact, Some(reason.into())),
            ],
        }),
    };
    assert_eq!(
        [CommandId::Compact, CommandId::Hooks, CommandId::Info]
            .map(|command| (context.is_discoverable(command), context.refusal(command))),
        [(false, Some(reason)), (true, None), (true, None)],
    );
}
