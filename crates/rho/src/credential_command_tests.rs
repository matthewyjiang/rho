use std::sync::Arc;

use pretty_assertions::assert_eq;

use super::*;

/// A home holding `bin/token`, a script with `body`.
#[cfg(unix)]
fn home_with_script(body: &str) -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;

    let home = tempfile::tempdir().unwrap();
    let bin = home.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let script = bin.join("token");
    std::fs::write(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    home
}

/// What the login shell of a user whose home is `home` prints: its `PATH`
/// finds `bin/token` there, as this process's needn't, and it holds
/// variables an agent command never gets.
#[cfg(unix)]
fn login(home: &std::path::Path) -> Arc<UserLogin> {
    let path = format!("{}/bin:/usr/bin:/bin", home.display());
    let environment: ClientEnvironment = [
        ("HOME", home.to_str().unwrap()),
        ("PATH", path.as_str()),
        ("RHO_VLLM_API_KEY", "leaked-key"),
        ("PROMPT_SECRET", "leaked-secret"),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .collect();
    Arc::new(UserLogin::given(environment))
}

#[cfg(unix)]
fn runner(command: &[&str], home: &std::path::Path, limits: RunLimits) -> ProgramRunner {
    let config =
        CredentialCommandConfig::new(command.iter().map(|&part| part.to_owned()).collect())
            .unwrap();
    ProgramRunner {
        limits,
        ..config.runner(login(home))
    }
}

// Covers: the command must be found and run with the login shell's
// environment, with its configured arguments and no shell, from the home,
// with empty input and only the base environment, and a failure must say
// how it ended without what it printed.
// Owner: credential command runner.
#[cfg(unix)]
#[tokio::test]
async fn a_command_runs_alone_and_fails_without_its_output() {
    // `cat` returns at once only on empty input.
    let reports =
        r#"cat; printf '%s|%s|' "$(pwd -P)" "$*"; if env | grep -q leaked; then echo leaked; fi"#;
    let fails = "echo leaked-stdout; echo leaked-stderr >&2; exit 3";
    let floods = "head -c 70000 /dev/zero";
    // What it prints, or why it failed, with `{home}` and `{cwd}` filled in.
    type Ran = Result<String, String>;
    let cases: [(&str, &str, Vec<&str>, Ran); 6] = [
        (
            "reports",
            reports,
            vec!["~/bin/token", "--host", "a b"],
            Ok("{cwd}|--host a b|".to_owned()),
        ),
        (
            "on the login PATH",
            reports,
            vec!["token"],
            Ok("{cwd}||".to_owned()),
        ),
        (
            "fails",
            fails,
            vec!["~/bin/token"],
            Err("{home}/bin/token exited with status 3".to_owned()),
        ),
        (
            "floods",
            floods,
            vec!["~/bin/token"],
            Err("{home}/bin/token printed over 65536 bytes".to_owned()),
        ),
        (
            "missing",
            "",
            vec!["~/bin/absent"],
            Err("there's no program ~/bin/absent that rho may run".to_owned()),
        ),
        (
            "not on the login PATH",
            "",
            vec!["absent"],
            Err("absent isn't on the PATH your login shell sets".to_owned()),
        ),
    ];
    for (case, body, command, expected) in cases {
        let home = home_with_script(body);
        let home_path = home.path().to_str().unwrap();
        let ran = runner(&command, home.path(), CREDENTIAL_LIMITS)
            .run_once()
            .await
            .map(|stdout| String::from_utf8(stdout).unwrap());
        let cwd = home.path().canonicalize().unwrap();
        let expected = expected
            .map(|out| out.replace("{cwd}", cwd.to_str().unwrap()))
            .map_err(|why| why.replace("{home}", home_path));
        assert_eq!(ran, expected, "{case}");
    }
}

// Covers: a command that runs past its deadline must fail, and everything
// it started must be killed with it, not only the program itself.
// Owner: credential command runner.
#[cfg(unix)]
#[tokio::test]
async fn a_hung_command_is_killed_with_what_it_started() {
    let home = home_with_script(r#"sleep 300 & echo $! > "$HOME/sleeper"; wait"#);
    let limits = RunLimits {
        deadline: Duration::from_secs(1),
        ..CREDENTIAL_LIMITS
    };
    let ran = runner(&["~/bin/token"], home.path(), limits)
        .run_once()
        .await;
    let shown = home.path().join("bin/token");
    assert_eq!(
        ran,
        Err(format!("{} didn't finish within 1 s", shown.display()))
    );
    let sleeper: i32 = std::fs::read_to_string(home.path().join("sleeper"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // Killed already; the kernel may take a moment to say so.
    while crate::process_tree::process_is_running(sleeper) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
