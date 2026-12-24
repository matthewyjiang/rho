#![cfg(unix)]

use std::time::Duration;

use tokio::process::Command;

use super::*;

/// Covers: a hanging probe is killed at the injected timeout rather than
/// waiting out the child or the production budget.
/// Owner: bounded CLI probe machinery.
#[cfg(unix)]
#[tokio::test]
async fn bounded_probe_times_out_and_kills_hanging_child() {
    let mut command = Command::new("/bin/sh");
    command.arg("-c").arg("sleep 30");
    let injected = Duration::from_millis(200);
    // Tripwire: 10 s, well under the 30 s child a missing kill would wait out.
    let tripwire = Duration::from_secs(10);
    let error = tokio::time::timeout(
        tripwire,
        run_bounded_command_with_timeout(command, "/bin/sh".into(), injected),
    )
    .await
    .unwrap_or_else(|_| panic!("hung probe outlived the {tripwire:?} tripwire"))
    .unwrap_err();
    match error {
        ProbeError::Timeout { timeout, .. } => assert_eq!(timeout, injected),
        other => panic!("expected Timeout, got {other:?}"),
    }
}

/// Covers: a probe that is given up on leaves none of its processes, the
/// real CLI a shim started included.
/// Owner: bounded CLI probe machinery.
#[tokio::test]
async fn a_dropped_probe_kills_the_whole_process_tree() {
    use tokio::io::AsyncReadExt;

    // Every process of the probe holds the pipe's write end, so it closes
    // once the last one is gone.
    let (reader, writer) = std::os::unix::net::UnixStream::pair().unwrap();
    reader.set_nonblocking(true).unwrap();
    let mut reader = tokio::net::UnixStream::from_std(reader).unwrap();
    let writer = std::os::fd::OwnedFd::from(writer);
    let mut command = Command::new("/bin/sh");
    // The shim's own stdio is the probe's, so the socket goes in as fd 3.
    command
        .arg("-c")
        .arg("(printf ready >&3; exec sleep 600) & wait");
    let fd = std::os::fd::AsRawFd::as_raw_fd(&writer);
    // SAFETY: `dup2` is async-signal-safe, and `fd` stays open until the spawn.
    unsafe {
        command.pre_exec(move || match libc::dup2(fd, 3) {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    let probe = tokio::spawn(run_bounded_command_with_timeout(
        command,
        "/bin/sh".into(),
        Duration::from_secs(600),
    ));
    let mut ready = [0; 5];
    reader.read_exact(&mut ready).await.unwrap();
    drop(writer);

    probe.abort();

    let mut rest = Vec::new();
    let tripwire = Duration::from_secs(10);
    tokio::time::timeout(tripwire, reader.read_to_end(&mut rest))
        .await
        .unwrap_or_else(|_| panic!("a process outlived its probe for {tripwire:?}"))
        .unwrap();
    assert_eq!(rest, b"");
}
