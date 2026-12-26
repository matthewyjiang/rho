use std::{process::Stdio, time::Duration};

use pretty_assertions::assert_eq;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::Command,
};

/// Bounds each wait on a real process event; a hang fails.
const TRIPWIRE: Duration = Duration::from_secs(60);

/// Kills the groups of the processes still running on drop.
struct Leftovers(Vec<libc::pid_t>);

impl Drop for Leftovers {
    fn drop(&mut self) {
        for &pid in &self.0 {
            // SAFETY: plain integer calls; `getpgid` fails for a pid that ended.
            unsafe {
                let group = libc::getpgid(pid);
                if group > 1 {
                    libc::kill(-group, libc::SIGKILL);
                }
            }
        }
    }
}

// Covers: a command that `timeout` moved to a process group of its own
// survives the end of the tool that ran it, also when it ignores the SIGTERM
// that ends the tool's shell and so loses its way back to the tool; or a job
// that took a session of its own is ended with the tool.
// Owner: process tree
#[tokio::test]
async fn ending_a_child_ends_what_moved_to_another_group_but_no_other_session() {
    for asked_first in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        // The job lets go of the output, so that ends once the rest is gone.
        let script = "setsid sh -c 'echo $$ > job; exec sleep 1000' > /dev/null &
            while [ ! -s job ]; do sleep 0.01; done
            timeout 1000 sh -c 'trap \"\" TERM; echo $$; sleep 1000'
            true";
        let mut command = Command::new("bash");
        command
            .args(["-c", script])
            .current_dir(dir.path())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        crate::process_session::start_new_session(command.as_std_mut());
        let mut child = command.spawn().unwrap();
        let leader = child.id().unwrap().try_into().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut moved = String::new();
        let started = tokio::time::timeout(TRIPWIRE, output.read_line(&mut moved));
        started.await.expect("the command started").unwrap();
        let job = std::fs::read_to_string(dir.path().join("job")).unwrap();
        let [moved, job] = [moved, job].map(|pid| pid.trim().parse().unwrap());
        let _leftovers = Leftovers(vec![moved, job]);

        if asked_first {
            let ending = super::terminate(leader);
            child.wait().await.unwrap();
            drop(ending);
        } else {
            super::kill(leader);
            child.wait().await.unwrap();
        }

        let rest = tokio::time::timeout(TRIPWIRE, output.read_to_end(&mut Vec::new())).await;
        // SAFETY: signal 0 only checks that the process exists.
        let job_runs = unsafe { libc::kill(job, 0) } == 0;
        assert_eq!(
            (rest.is_ok(), job_runs),
            (true, true),
            "asked first: {asked_first}"
        );
    }
}
