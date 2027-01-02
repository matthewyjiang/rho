//! A daemon with no open files left keeps running: it serves the
//! connections it has, and takes new ones once files are free.

use std::ptr;

use pretty_assertions::assert_eq;
use rho_protocol::{methods::JobList, JobListParams};

use super::sessions::Sandbox;

/// Sets the soft limit on open files of process `pid` to `soft`; the one it
/// had.
pub(super) fn set_open_file_limit(pid: u32, soft: libc::rlim_t) -> libc::rlim_t {
    let pid = libc::pid_t::try_from(pid).unwrap();
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is a valid rlimit for the call to fill in.
    let read = unsafe { libc::prlimit(pid, libc::RLIMIT_NOFILE, ptr::null(), &mut limit) };
    assert_eq!(read, 0, "{}", std::io::Error::last_os_error());
    let before = limit.rlim_cur;
    limit.rlim_cur = soft;
    // SAFETY: `limit` is a valid rlimit, which the call only reads.
    let set = unsafe { libc::prlimit(pid, libc::RLIMIT_NOFILE, &limit, ptr::null_mut()) };
    assert_eq!(set, 0, "{}", std::io::Error::last_os_error());
    before
}

// Covers: a daemon that has no file left for a new connection used to exit
// with every session it hosts. It answers the client it has about its
// session, and the client that came meanwhile once files are free.
// Owner: daemon accept loop, on a real listener.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_daemon_out_of_open_files_keeps_its_sessions_and_its_waiting_clients() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("fixed").await;
    let session = sandbox.new_session(&client).await;
    let pid = sandbox.isolated.daemon_pid().unwrap();

    let limit = set_open_file_limit(pid, 0);
    let (waiting, jobs) = tokio::join!(sandbox.connect(), async {
        sandbox
            .poll_until("the daemon to run out of open files", async || {
                sandbox
                    .isolated
                    .daemon_log()
                    .contains("out of open files")
                    .then_some(())
            })
            .await;
        let jobs = client.request::<JobList>(&JobListParams::default()).await;
        set_open_file_limit(pid, limit);
        jobs.unwrap().jobs
    });

    let sessions = |jobs: Vec<rho_protocol::JobSummary>| -> Vec<_> {
        jobs.into_iter().filter_map(|job| job.session).collect()
    };
    let after = waiting.request::<JobList>(&JobListParams::default()).await;
    assert_eq!(
        (sessions(jobs), sessions(after.unwrap().jobs)),
        (vec![session.clone()], vec![session]),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
