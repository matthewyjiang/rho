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
    // Records its pid in the profile, then waits without reading the pipe.
    std::fs::write(
        &executable,
        "#!/bin/sh\nfor arg in \"$@\"; do case $arg in --user-data-dir=*) profile=${arg#--user-data-dir=};; esac; done\necho $$ > \"$profile/pid\"\nexec sleep 30\n",
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    let profile = dir.path().join("profile");
    std::fs::create_dir(&profile).unwrap();
    let mut options = LaunchOptions::new(&executable, &profile);
    // Long enough for the script to record its pid before the limit.
    options.handshake_timeout = Duration::from_secs(2);

    let error = Browser::launch(&options).await.unwrap_err();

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
