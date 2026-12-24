use pretty_assertions::assert_eq;
use rho_sdk::ProcessEnvironment;

use super::{execution, run};

async fn output(command: &str) -> Result<String, String> {
    let folder = tempfile::tempdir().unwrap();
    let environment = ProcessEnvironment::InheritAll;
    run(&execution(command, folder.path(), environment)).await
}

// Covers: a check that failed read as one that printed something
// Owner: adapter
#[tokio::test]
async fn only_a_check_that_exits_well_has_output() {
    assert_eq!(output("echo one").await.unwrap().trim_end(), "one");
    let failed = output("echo one; exit 3").await.unwrap_err();
    assert!(failed.contains('3'), "{failed}");
}

// Covers: a failed check that does not say why
// Owner: adapter
#[cfg(unix)]
#[tokio::test]
async fn a_failed_check_gives_its_last_error_line() {
    let failed = output("echo first >&2; echo 'no such repo' >&2; exit 1").await;
    assert_eq!(failed, Err("exit status: 1: no such repo".into()));
}
