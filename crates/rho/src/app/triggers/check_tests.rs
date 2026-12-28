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

// Covers: a check forks the daemon to start, which stops all its threads
// Owner: adapter
#[cfg(unix)]
#[tokio::test]
async fn a_check_starts_without_a_fork() {
    thread_local!(static FORKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
    extern "C" fn count_fork() {
        FORKS.with(|forks| forks.set(forks.get() + 1));
    }
    // SAFETY: the handler only counts, on the thread that forks.
    let counts = unsafe { libc::pthread_atfork(Some(count_fork), None, None) };
    assert_eq!(counts, 0);
    let folder = tempfile::tempdir().unwrap();
    let path = std::env::var("PATH").unwrap();
    let environment = ProcessEnvironment::Explicit {
        variables: [("PATH".to_owned(), path)].into_iter().collect(),
    };

    let printed = run(&execution("echo one", folder.path(), environment)).await;

    assert_eq!((printed, FORKS.get()), (Ok("one\n".into()), 0));
}
