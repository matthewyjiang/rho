use pretty_assertions::assert_eq;

use super::{
    test_support::{Login, BROKEN, RUNS},
    *,
};

const NPM_CALL: &str = "install -g --prefix @agentclientprotocol/claude-agent-acp";

/// How an install ended, without the prose of its failure.
#[derive(Debug, PartialEq, Eq)]
enum Ended {
    Installed,
    NpmMissing,
    /// npm failed, with the end of what it printed.
    Npm(String),
    /// The adapter does not run, with the end of what it printed.
    DoesNotRun(String),
}

async fn install_on(login: &Login) -> Ended {
    let done = install(
        &login.rho_home(),
        &login.environment(),
        &CancellationToken::new(),
    )
    .await;
    match done {
        Ok(()) => Ended::Installed,
        Err(InstallError::NpmMissing) => Ended::NpmMissing,
        Err(InstallError::Npm { output, .. }) => Ended::Npm(output),
        Err(InstallError::DoesNotRun { output, .. }) => Ended::DoesNotRun(output),
        Err(error) => panic!("unexpected failure: {error}"),
    }
}

// Covers: an adapter is left where lookups find it only when npm succeeded
// and the adapter runs; npm failing or missing, and an npm that succeeds with
// an adapter that does not run, leave none, and no half-made copy, also of an
// earlier install that was cut short. Rho's copy that runs is kept without
// running npm; a broken one is replaced.
// Owner: the adapter's install.
#[tokio::test]
async fn only_an_adapter_that_runs_is_left_installed() {
    let refused = "echo 'npm error code EACCES' >&2; exit 243";
    let own = "claude-agent-acp".to_owned();
    let ran = vec![NPM_CALL.to_owned()];
    let cases = [
        (
            "npm installs an adapter that runs",
            Login::isolated().with_npm(RUNS, ""),
            None,
            (Ended::Installed, vec![own.clone()], ran.clone()),
        ),
        (
            "npm succeeds, but the adapter does not run",
            Login::isolated().with_npm(BROKEN, ""),
            None,
            (
                Ended::DoesNotRun("node: bad option".to_owned()),
                vec![],
                ran.clone(),
            ),
        ),
        (
            "npm fails",
            Login::isolated().with_npm(RUNS, refused),
            None,
            (
                Ended::Npm("npm error code EACCES".to_owned()),
                vec![],
                ran.clone(),
            ),
        ),
        (
            "npm is missing",
            Login::isolated(),
            None,
            (Ended::NpmMissing, vec![], vec![]),
        ),
        (
            "rho's copy already runs",
            Login::isolated().with_npm(RUNS, ""),
            Some(RUNS),
            (Ended::Installed, vec![own.clone()], vec![]),
        ),
        (
            "rho's copy is broken",
            Login::isolated().with_npm(RUNS, ""),
            Some(BROKEN),
            (Ended::Installed, vec![own.clone()], ran),
        ),
    ];
    for (name, login, own_copy, expected) in cases {
        if let Some(script) = own_copy {
            login.own_copy_that(script);
        }
        let cut_short = login.rho_home().join("runtimes/.claude-agent-acp-cut/new");
        std::fs::create_dir_all(cut_short).unwrap();

        let ended = install_on(&login).await;

        assert_eq!(
            (ended, login.installed(), login.npm_calls()),
            expected,
            "{name}"
        );
        if !login.installed().is_empty() {
            let check = std::process::Command::new(login.own_copy())
                .args([CLI, "--version"])
                .status()
                .unwrap();
            assert!(check.success(), "{name}: the copy left there runs");
        }
    }
}

// Covers: a failure names npm's own code where npm printed one, since its
// exit status alone tells a person nothing.
// Owner: the adapter's install (npm's output).
#[test]
fn a_failure_is_named_by_npms_code() {
    for (output, code) in [
        (
            "npm error code EACCES\nnpm error syscall mkdir",
            Some("EACCES"),
        ),
        ("npm warn old\nnpm ERR! code ENOTFOUND\n", Some("ENOTFOUND")),
        ("Segmentation fault", None),
    ] {
        assert_eq!(npm_error_code(output), code, "{output}");
    }
}
