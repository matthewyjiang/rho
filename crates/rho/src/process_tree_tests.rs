use pretty_assertions::assert_eq;

use super::*;

fn sh(script: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]);
    command
}

// Covers: a program's output is read whole up to the cap, and one byte more
// ends it, though it would print forever; of its error output only the end
// is kept, however much it prints; and a child it left holding its output
// open is killed rather than waited for.
// Owner: process tree
#[tokio::test]
async fn capped_output_never_grows_past_its_caps() {
    let caps = OutputCaps {
        stdout: 4,
        stderr_tail: 3,
    };
    let run = |script: &'static str| async move {
        supervised_output_capped(&mut sh(script), b"in".to_vec(), caps).await
    };

    let left = run("cat; printf ok; printf 'long error' >&2; sleep 1000 &").await;
    let left = left.unwrap();
    assert_eq!(
        (left.stdout.as_slice(), left.stderr.as_slice()),
        (&b"inok"[..], &b"ror"[..])
    );
    assert!(left.status.success());

    assert!(matches!(
        run("cat; while :; do printf more; done").await,
        Err(CappedError::TooLong)
    ));
}
