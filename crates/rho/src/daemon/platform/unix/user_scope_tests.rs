use std::{
    ffi::{OsStr, OsString},
    os::unix::fs::MetadataExt,
    path::Path,
};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{caller_slice, manager_runtime_dir, scope_request};

// Covers: a client the user's systemd manager runs in a unit of its own
// must start its daemon beside that unit, in the unit's slice, and a client
// the manager cannot take a process from must leave the daemon alone; the
// daemon otherwise dies with the unit of whichever client started it
// (#1685).
// Owner: daemon detach (Linux), which decides where a started daemon lives.
#[test]
fn the_daemon_moves_beside_a_unit_of_the_users_manager_only() {
    let manager = "0::/user.slice/user-1000.slice/user@1000.service";
    for (case, cgroup, slice) in [
        (
            "a host's transient agent scope",
            format!("{manager}/app.slice/app-t3code.slice/app-t3code-agents-1404.slice/t3code-acp-55e1afd6.scope\n"),
            Some("app-t3code-agents-1404.slice"),
        ),
        (
            "a service with control groups of its own",
            format!("{manager}/app.slice/rho-mcp.service/payload\n"),
            Some("app.slice"),
        ),
        (
            "cgroup v1 controllers listed first",
            format!("12:pids:/user.slice\n1:name=systemd:/user.slice\n{manager}/app.slice/vte-spawn-1.scope\n"),
            Some("app.slice"),
        ),
        (
            "the manager itself",
            format!("{manager}/init.scope\n"),
            None,
        ),
        (
            "a login session of the system manager",
            "0::/user.slice/user-1000.slice/session-25817.scope\n".to_owned(),
            None,
        ),
        (
            "a system service",
            "0::/system.slice/actions.runner.service\n".to_owned(),
            None,
        ),
        ("a container's root", "0::/\n".to_owned(), None),
        (
            "cgroup v1 only",
            "1:name=systemd:/user.slice/user-1000.slice/user@1000.service/app.slice/a.scope\n"
                .to_owned(),
            None,
        ),
    ] {
        assert_eq!(caller_slice(&cgroup), slice, "{case}");
    }
}

// Covers: a client in a unit of the user's manager, run without the
// variables that name the manager's bus, must still ask that manager for
// the daemon's scope, or the daemon stays in the unit and stopping it kills
// every session. A bus the client names stays the one asked, and a
// directory that is not the user's is never trusted to hold one.
// Owner: daemon detach (Linux), which decides where a started daemon lives.
#[test]
fn a_scope_request_finds_the_managers_bus_without_the_clients_variables() {
    let runtime_dirs = TempDir::new().unwrap();
    let own = runtime_dirs.path().join("1000");
    std::fs::create_dir(&own).unwrap();
    let user = own.metadata().unwrap().uid();
    let another_user = user ^ 1;
    let bus = ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/7/bus");
    let runtime_dir = ("XDG_RUNTIME_DIR", "/run/user/7");

    for (case, client, manager, user, given) in [
        ("neither variable", &[][..], "1000", user, Some(&own)),
        ("a bus address", &[bus], "1000", user, None),
        ("a runtime directory", &[runtime_dir], "1000", user, None),
        ("both", &[bus, runtime_dir], "1000", user, None),
        ("no directory", &[], "1001", user, None),
        ("another user's directory", &[], "1000", another_user, None),
    ] {
        let cgroup = format!(
            "0::/user.slice/user-{manager}.slice/user@{manager}.service/app.slice/a.service\n"
        );
        let env = |name: &str| {
            let (_, value) = client.iter().find(|(set, _)| *set == name)?;
            Some(OsString::from(value))
        };
        let found = manager_runtime_dir(&cgroup, runtime_dirs.path(), user, env);
        let request = scope_request(
            "rho-daemon-7.scope",
            "app.slice",
            /*pid*/ 7,
            Path::new("/home/ada/.rho"),
            found.as_deref(),
        );

        let set: Vec<_> = request.get_envs().collect();
        let expected: Vec<_> = given
            .map(|dir| (OsStr::new("XDG_RUNTIME_DIR"), Some(dir.as_os_str())))
            .into_iter()
            .collect();
        assert_eq!(set, expected, "{case}");
    }
}
