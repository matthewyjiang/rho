use std::sync::Arc;

use pretty_assertions::assert_eq;

use super::*;
use crate::client_variables::ClientVariables;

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

#[cfg(unix)]
fn environment(home: &std::path::Path) -> Ambient {
    let variables: ClientVariables = [
        ("HOME", home.to_str().unwrap()),
        ("PATH", "/usr/bin:/bin"),
        ("RHO_VLLM_API_KEY", "leaked-key"),
        ("PROMPT_SECRET", "leaked-secret"),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .collect();
    Ambient::Client(Arc::new(variables))
}

// Covers: the command must run with its configured arguments and no shell,
// from the home, with empty input and only the base environment, and a
// failure must say how it ended without what it printed.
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
    let cases: [(&str, &str, Vec<&str>, Ran); 4] = [
        (
            "reports",
            reports,
            vec!["~/bin/token", "--host", "a b"],
            Ok("{cwd}|--host a b|".to_owned()),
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
            Err("{home}/bin/token printed over 65536 bytes (OUTPUT_MAX_BYTES)".to_owned()),
        ),
        (
            "missing",
            "",
            vec!["~/bin/absent"],
            Err("there's no program ~/bin/absent that rho may run".to_owned()),
        ),
    ];
    for (case, body, command, expected) in cases {
        let home = home_with_script(body);
        let home_path = home.path().to_str().unwrap();
        let config =
            CredentialCommandConfig::new(command.into_iter().map(str::to_owned).collect()).unwrap();
        let ran = config
            .runner()
            .run_in(environment(home.path()))
            .await
            .map(|stdout| String::from_utf8(stdout).unwrap());
        let cwd = home.path().canonicalize().unwrap();
        let expected = expected
            .map(|out| out.replace("{cwd}", cwd.to_str().unwrap()))
            .map_err(|why| why.replace("{home}", home_path));
        assert_eq!(ran, expected, "{case}");
    }
}
