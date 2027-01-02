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

// Covers: what a program printed is kept when a process that left its group,
// as a daemon does, holds its output open, however it is read.
// Owner: process tree
#[tokio::test]
async fn a_process_that_left_the_tree_does_not_cost_the_output() {
    enum Read {
        Whole,
        Capped,
        Fed,
    }
    for read in [Read::Whole, Read::Capped, Read::Fed] {
        // Job control gives the background job a group of its own.
        let mut command = Command::new("bash");
        command.args(["-c", "set -m; sleep 1000 & echo $!"]);
        command.stdin(Stdio::null());
        let printed = async {
            match read {
                Read::Whole => supervised_output(&mut command).await.unwrap().stdout,
                Read::Capped => {
                    let caps = OutputCaps {
                        stdout: 100,
                        stderr_tail: 0,
                    };
                    let output = supervised_output_capped(&mut command, Vec::new(), caps);
                    output.await.unwrap().stdout
                }
                Read::Fed => {
                    let mut fed = Vec::new();
                    let run = supervised_feed(&mut command, |piece| fed.extend_from_slice(piece));
                    run.await.unwrap();
                    fed
                }
            }
        };
        let printed = tokio::time::timeout(Duration::from_secs(60), printed).await;
        let pid = String::from_utf8(printed.expect("it waited for the process that left"));
        let pid = pid.unwrap();
        let killed = Command::new("kill").arg(pid.trim()).status().await.unwrap();
        assert!(killed.success(), "{pid}");
    }
}
