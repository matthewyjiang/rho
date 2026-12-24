use std::{
    ffi::{OsStr, OsString},
    os::unix::fs::MetadataExt,
    process::Command,
    time::Duration,
};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{find_user_manager, wait_until_gone};

// Covers: a stop returns only once the manager let go of the service (here
// on the third look), and one that never does fails after the timeout
// instead of hanging, naming how long it waited.
// Owner: service manager stop (pure polling).
#[test]
fn a_stop_waits_until_the_service_is_gone_within_its_timeout() {
    let mut looks = 0;
    let gone_on_third = wait_until_gone(
        || {
            looks += 1;
            looks == 3
        },
        Duration::from_secs(60),
        Duration::ZERO,
    );
    assert_eq!((gone_on_third, looks), (Ok(()), 3));

    let never = wait_until_gone(|| false, Duration::ZERO, Duration::ZERO);
    assert!(never.is_err());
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
    let without_bus = (OsStr::new(BUS), None);
    let finds_own = [
        without_bus,
        (OsStr::new(RUNTIME_DIR), Some(own.as_os_str())),
    ];

    for (case, client, user, expected) in [
        ("neither variable", &[][..], user, &finds_own[..]),
        ("an empty bus address", &[no_bus], user, &finds_own),
        (
            "an empty runtime directory",
            &[no_runtime_dir],
            user,
            &finds_own,
        ),
        ("both empty", &[no_bus, no_runtime_dir], user, &finds_own),
        ("a bus address", &[bus], user, &[]),
        (
            "a bus address, an empty directory",
            &[bus, no_runtime_dir],
            user,
            &[],
        ),
        ("both", &[bus, runtime_dir], user, &[]),
        ("a runtime directory", &[runtime_dir], user, &[without_bus]),
        (
            "a directory, an empty address",
            &[no_bus, runtime_dir],
            user,
            &[without_bus],
        ),
        (
            "no directory",
            &[],
            user_without_a_directory,
            &[without_bus],
        ),
        (
            "another user's directory",
            &[],
            another_user,
            &[without_bus],
        ),
    ] {
        let mut request = Command::new("systemctl");
        find_user_manager(&mut request, runtime_dirs.path(), user, |name| {
            let (_, value) = client.iter().find(|(set, _)| *set == name)?;
            Some(OsString::from(value))
        });

        assert_eq!(request.get_envs().collect::<Vec<_>>(), expected, "{case}");
    }
}
