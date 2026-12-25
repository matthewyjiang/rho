use pretty_assertions::assert_eq;

use super::{is_disabled, is_running, unit_of_main_process};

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

// Covers: `rho daemon service on` names the unit a person runs the daemon
// from, and never the one of a client that had rho start it, as today's
// `rho-mcp.service`, whether or not the daemon moved out of that unit.
// Owner: rho's own service on systemd, from what `/proc` says.
#[test]
fn only_a_daemon_systemd_started_itself_belongs_to_a_unit() {
    let manager = "0::/user.slice/user-1000.slice/user@1000.service";
    for (case, environ, cgroup, unit) in [
        (
            "a unit of the user's manager",
            "PATH=/bin\0SYSTEMD_EXEC_PID=42\0",
            format!("{manager}/app.slice/my-rho.service\n"),
            Some("my-rho.service"),
        ),
        (
            "a unit of the system's manager, with a control group of its own",
            "SYSTEMD_EXEC_PID=42\0",
            "0::/system.slice/my-rho.service/payload\n".to_owned(),
            Some("my-rho.service"),
        ),
        (
            "started by the bridge's service, and not moved out",
            "SYSTEMD_EXEC_PID=7\0",
            format!("{manager}/app.slice/rho-daemon-http.service\n"),
            None,
        ),
        (
            "started by the MCP server's service, in a scope of its own",
            "SYSTEMD_EXEC_PID=7\0",
            format!("{manager}/app.slice/rho-daemon-42.scope\n"),
            None,
        ),
        (
            "a unit that ran it by way of `systemd-run --scope`",
            "SYSTEMD_EXEC_PID=42\0",
            format!("{manager}/app.slice/run-1.scope\n"),
            None,
        ),
        (
            "started from a shell",
            "PATH=/bin\0",
            format!("{manager}/app.slice/app-term.service\n"),
            None,
        ),
    ] {
        assert_eq!(
            unit_of_main_process(42, environ.as_bytes(), &cgroup),
            unit,
            "{case}"
        );
    }
}
