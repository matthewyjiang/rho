//! Launch failures against fake browsers.

use super::*;

// Covers: a browser that starts but never answers is gone once the launch
// fails, so the caller can remove its profile without the browser still
// writing to it.
// Owner: browser launch
#[cfg(unix)]
#[tokio::test]
async fn a_browser_that_never_answers_is_gone_when_the_launch_fails() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let executable = dir.path().join("silent-browser");
    // Records its pid in the profile, says so through a FIFO, then waits
    // without reading the pipe.
    std::fs::write(
        &executable,
        "#!/bin/sh\nfor arg in \"$@\"; do case $arg in --user-data-dir=*) profile=${arg#--user-data-dir=};; esac; done\necho $$ > \"$profile/pid\"\necho > \"$profile/ready\"\nexec sleep 30\n",
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    let profile = dir.path().join("profile");
    std::fs::create_dir(&profile).unwrap();
    let ready = profile.join("ready");
    let fifo = std::ffi::CString::new(ready.to_str().unwrap()).unwrap();
    // SAFETY: `fifo` is a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let options = LaunchOptions::new(&executable, &profile);
    let launch = tokio::spawn(async move { Browser::launch(&options).await });

    // Opening the FIFO blocks until the script has recorded its pid.
    tokio::time::timeout(
        Duration::from_secs(60),
        tokio::task::spawn_blocking(move || std::fs::read(ready)),
    )
    .await
    .expect("the browser recorded its pid")
    .unwrap()
    .unwrap();
    // The handshake limit passes on the paused clock instead of waiting it out.
    tokio::time::pause();
    let error = launch.await.unwrap().unwrap_err();

    assert!(
        matches!(error, LaunchError::HandshakeTimeout { .. }),
        "{error:?}"
    );
    let pid: libc::pid_t = std::fs::read_to_string(profile.join("pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: signal 0 only checks whether the process exists.
    let alive = unsafe { libc::kill(pid, 0) } == 0;
    assert!(
        !alive,
        "the browser process {pid} outlived the failed launch"
    );
}
