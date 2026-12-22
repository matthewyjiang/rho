use pretty_assertions::assert_eq;
use rho_protocol::{ClientInfo, ConnectionId};

use super::*;
use crate::claude_runtime::install::test_support::{Login as Install, RUNS};

fn caller() -> Caller {
    Caller::new(
        ConnectionId::new(1),
        ClientInfo {
            name: "test".to_owned(),
            version: "0".to_owned(),
        },
    )
}

/// A login shell at `dir/shell` that runs `body` as its login files, then
/// the command it is given, and counts its runs in `dir/runs`; its user's
/// home is `dir`.
///
/// A child process writes it: a write fd held by this test binary can be
/// inherited across a concurrent test's fork, and exec of the fresh script
/// would then fail with ETXTBSY.
fn fake_login(dir: &Path, body: &str) -> Login {
    let shell = dir.join("shell");
    let runs = dir.join("runs");
    let script = format!(
        "#!/bin/sh\necho run >> '{}'\n{body}\nshift\nexec /bin/sh \"$@\"\n",
        runs.display()
    );
    let written = std::process::Command::new("/bin/sh")
        .args(["-c", r#"printf '%s' "$1" > "$2" && chmod +x "$2""#, "sh"])
        .arg(script)
        .arg(&shell)
        .status()
        .unwrap();
    assert!(written.success(), "writing {}", shell.display());
    Login {
        home: dir.to_path_buf(),
        shell,
        path: STANDARD_PATH.to_owned(),
    }
}

/// The `PATH` [`fake_login`]'s shell starts from: none the test process
/// has, and the folders `env` is in.
const STANDARD_PATH: &str = "/rho-standard-path:/usr/bin:/bin";

fn runs(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("runs"))
        .map(|runs| runs.lines().count())
        .unwrap_or(0)
}

// Covers: host info gives the environment the user's login shell prints,
// past what its login files print first, with a value that spans lines;
// the shell starts in the home with a login's variables, not the daemon's
// own, its PATH the system's rather than the one the daemon inherited
// (such as a virtualenv's); it runs once and its environment is kept for
// later calls.
// Owner: daemon host calls.
#[tokio::test]
async fn host_info_gives_the_login_shells_environment_once_read() {
    let dir = tempfile::tempdir().unwrap();
    let login = fake_login(
        dir.path(),
        "echo 'Welcome!'\nexport FROM_PROFILE=yes\nexport SPANS='one\ntwo'\nexport STARTED_IN=\"$(pwd)\"\nexport STARTED_WITH_PATH=\"$PATH\"",
    );
    let shell = login.shell.clone();
    let machine = Machine::with_login(Path::new("/home/me/.rho"), Some(login), Daemon::idle());

    let first = machine
        .host_info(caller(), HostInfoParams::default())
        .await
        .unwrap();
    let second = machine
        .host_info(caller(), HostInfoParams::default())
        .await
        .unwrap();

    let environment: std::collections::BTreeMap<_, _> = first.login_environment.iter().collect();
    let home = dir.path().to_str().unwrap();
    assert_eq!(environment.get("FROM_PROFILE"), Some(&"yes"));
    assert_eq!(environment.get("SPANS"), Some(&"one\ntwo"));
    assert_eq!(environment.get("HOME"), Some(&home));
    // Compared resolved: macOS's temporary directory is under /var, a
    // symlink, and `pwd` gives /private/var.
    assert_eq!(
        environment
            .get("STARTED_IN")
            .map(|dir| std::fs::canonicalize(dir).unwrap()),
        Some(dir.path().canonicalize().unwrap())
    );
    assert_eq!(environment.get("STARTED_WITH_PATH"), Some(&STANDARD_PATH));
    // The test runner's own, which no login has.
    assert_eq!(environment.get("CARGO_PKG_NAME"), None);
    assert_eq!(first.rho_home, HostPath::new("/home/me/.rho"));
    assert_eq!(first.shell, Some(HostPath::new(shell.to_str().unwrap())));
    assert_eq!(second.login_environment, first.login_environment);
    assert_eq!(runs(dir.path()), 1);
}

// Covers: a login shell that fails gives the environment it would have
// started from, the system's PATH included, never the daemon's own, and
// is asked again on the next call rather than the failure kept.
// Owner: daemon host calls.
#[tokio::test]
async fn a_failing_login_shell_gives_what_it_starts_from_and_is_asked_again() {
    let dir = tempfile::tempdir().unwrap();
    let login = fake_login(dir.path(), "exit 3");
    let machine = Machine::with_login(
        Path::new("/home/me/.rho"),
        Some(login.clone()),
        Daemon::idle(),
    );

    let info = machine
        .host_info(caller(), HostInfoParams::default())
        .await
        .unwrap();
    machine
        .host_info(caller(), HostInfoParams::default())
        .await
        .unwrap();

    assert_eq!(info.login_environment, starting_environment(&login));
    let path = info
        .login_environment
        .iter()
        .find(|(name, _)| *name == "PATH");
    assert_eq!(path, Some(("PATH", STANDARD_PATH)));
    assert_eq!(runs(dir.path()), 2);
}

// Covers: a person told to install Node.js who did, and asks again, gets the
// install without a daemon restart, although the login's PATH was read
// before; later calls, such as the host info a remote client takes its PATH
// from, then have the new one.
// Owner: daemon host calls (`rho/runtime/install`).
#[tokio::test]
async fn an_install_finds_the_npm_a_login_gained_since_it_was_read() {
    let node = Install::new().with_npm(RUNS, "");
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile");
    // Only `env`, which reading the login needs: the system's folders may
    // have an npm.
    let tools = dir.path().join("tools");
    std::fs::create_dir(&tools).unwrap();
    std::os::unix::fs::symlink("/usr/bin/env", tools.join("env")).unwrap();
    let body = format!(
        "export PATH='{}'\n[ ! -f '{1}' ] || . '{1}'",
        tools.display(),
        profile.display()
    );
    let machine = Machine::with_login(
        &node.rho_home(),
        Some(fake_login(dir.path(), &body)),
        Daemon::idle(),
    );
    let install = || {
        machine.install_runtime(
            caller(),
            RuntimeInstallParams::new(rho_protocol::AgentRuntime::ClaudeCli),
        )
    };

    let without = install().await.map(drop);
    let path = format!("{}:{}", node.bin().display(), tools.display());
    std::fs::write(&profile, format!("export PATH='{path}'")).unwrap();
    let with = install().await.map(drop);

    assert_eq!(
        without.unwrap_err().error_code(),
        Some(ErrorCode::HostCallFailed)
    );
    assert_eq!(with, Ok(()));
    let later = machine.login_environment().await;
    let later = later.iter().find(|(name, _)| *name == "PATH");
    assert_eq!(later, Some(("PATH", path.as_str())));
}

// Covers: `env` output whose lines continue a value or name no variable,
// such as a function bash exports, reads as the variables alone, less one
// whose value is not UTF-8.
// Owner: daemon host calls.
#[test]
fn env_output_reads_as_its_variables() {
    let environment = parse_env(
        b"PATH=/bin\nSPANS=one\ntwo\nBASH_FUNC_f%%=() {  echo\n}\nBAD=a\n\xff\n_=/usr/bin/env\n",
    );

    let variables: Vec<_> = environment.iter().collect();
    assert_eq!(
        variables,
        [
            ("PATH", "/bin"),
            ("SPANS", "one\ntwo"),
            ("_", "/usr/bin/env")
        ]
    );
}

// Covers: the PATH `/etc/environment` gives a login, as pam_env reads it:
// the last PATH line, with `export`, a trailing comment and enclosing
// quotes, none for a file that sets none or an empty one.
// Owner: daemon host calls.
#[test]
fn environment_file_path_reads_as_pam_env_does() {
    let cases = [
        (
            "PATH=\"/usr/sbin:/usr/bin\"\nLANG=C\n",
            Some("/usr/sbin:/usr/bin"),
        ),
        ("export PATH='/opt/bin:/bin'", Some("/opt/bin:/bin")),
        ("PATH=/first\n  PATH=/second\n", Some("/second")),
        ("# PATH=/commented\nLANG=C\n", None),
        (
            "PATH=\"/usr/bin:/bin\" # set by the admin\n",
            Some("/usr/bin:/bin"),
        ),
        ("PATH=\"\"\n", None),
        ("", None),
    ];
    for (file, path) in cases {
        assert_eq!(environment_file_path(file).as_deref(), path, "{file:?}");
    }
}
