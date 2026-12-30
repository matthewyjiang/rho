use std::{
    ffi::{OsStr, OsString},
    os::unix::fs::MetadataExt,
    process::Command,
};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{caller_slice, find_user_manager};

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

// Covers: a client without the variables that name its user's bus, or with
// empty ones, must still reach the user's systemd manager, or the daemon it
// starts stays in its unit and dies with it, and `rho daemon bridge setup`
// fails. A bus the client names stays the one asked, and a directory that
// is not the user's is never trusted to hold one.
// Owner: requests to the user's systemd manager.
#[test]
fn a_request_finds_the_users_manager_without_the_clients_variables() {
    const BUS: &str = "DBUS_SESSION_BUS_ADDRESS";
    const RUNTIME_DIR: &str = "XDG_RUNTIME_DIR";
    let runtime_dirs = TempDir::new().unwrap();
    let user = runtime_dirs.path().metadata().unwrap().uid();
    let another_user = user ^ 1;
    let user_without_a_directory = user ^ 2;
    let own = runtime_dirs.path().join(user.to_string());
    std::fs::create_dir(&own).unwrap();
    std::fs::create_dir(runtime_dirs.path().join(another_user.to_string())).unwrap();

    let bus = (BUS, "unix:path=/run/user/7/bus");
    let runtime_dir = (RUNTIME_DIR, "/run/user/7");
    let (no_bus, no_runtime_dir) = ((BUS, ""), (RUNTIME_DIR, ""));
    // The request's own variables: `None` is one it does not inherit.
    let without = |name| (OsStr::new(name), None);
    let finds_own = [
        without(BUS),
        (OsStr::new(RUNTIME_DIR), Some(own.as_os_str())),
    ];
    let bus_only = [without(RUNTIME_DIR)];
    let runtime_dir_only = [without(BUS)];
    let finds_none = [without(BUS), without(RUNTIME_DIR)];

    for (case, client, user, expected) in [
        ("neither variable", &[][..], user, &finds_own[..]),
        ("an empty address", &[no_bus], user, &finds_own),
        ("an empty directory", &[no_runtime_dir], user, &finds_own),
        ("both empty", &[no_bus, no_runtime_dir], user, &finds_own),
        ("an address", &[bus], user, &bus_only),
        (
            "an address, an empty directory",
            &[bus, no_runtime_dir],
            user,
            &bus_only,
        ),
        ("both", &[bus, runtime_dir], user, &[]),
        ("a directory", &[runtime_dir], user, &runtime_dir_only),
        (
            "a directory, an empty address",
            &[no_bus, runtime_dir],
            user,
            &runtime_dir_only,
        ),
        ("no directory", &[], user_without_a_directory, &finds_none),
        ("another user's directory", &[], another_user, &finds_none),
    ] {
        let mut request = Command::new("systemctl");
        find_user_manager(&mut request, runtime_dirs.path(), user, |name| {
            let (_, value) = client.iter().find(|(set, _)| *set == name)?;
            Some(OsString::from(value))
        });

        assert_eq!(request.get_envs().collect::<Vec<_>>(), expected, "{case}");
    }
}
