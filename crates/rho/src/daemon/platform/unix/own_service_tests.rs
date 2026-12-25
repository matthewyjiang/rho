use pretty_assertions::assert_eq;

use super::{is_disabled, is_running};

// Covers: a person's `launchctl disable` must read as off, in both forms
// macOS prints it, and another agent's must not.
// Owner: rho's own service under launchd (parsing).
#[test]
fn launchd_says_which_agents_a_person_disabled() {
    for (listed, disabled) in [
        ("disabled services = {\n\t\"dev.rho\" => disabled\n}", true),
        ("disabled services = {\n\t\"dev.rho\" => true\n}", true),
        ("disabled services = {\n\t\"dev.rho\" => enabled\n}", false),
        ("disabled services = {\n\t\"dev.rho\" => false\n}", false),
        (
            "disabled services = {\n\t\"dev.rho.mcp\" => disabled\n}",
            false,
        ),
        ("", false),
    ] {
        assert_eq!(is_disabled(listed, "dev.rho"), disabled, "{listed}");
    }
}

// Covers: an agent whose process runs must not be unloaded, which would end
// the daemon; a loaded one without a process must be started anew.
// Owner: rho's own service under launchd (parsing).
#[test]
fn launchd_says_whether_an_agent_has_a_process() {
    for (printed, running) in [
        (
            "gui/501/dev.rho = {\n\tstate = running\n\n\tpid = 412\n}",
            true,
        ),
        (
            "gui/501/dev.rho = {\n\tstate = not running\n\truns = 1\n}",
            false,
        ),
    ] {
        assert_eq!(is_running(printed), running, "{printed}");
    }
}
