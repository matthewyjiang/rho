//! Asking a service manager something without waiting on it for ever: a
//! client starts the daemon itself once its manager does not answer.

use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read as _, Seek as _},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

/// How long a service manager may take over one request. A tripwire for one
/// that hangs: `systemctl --user start` and `is-enabled` take under 10 ms.
const MANAGER_TIMEOUT: Duration = Duration::from_secs(5);

const POLL_INTERVAL: Duration = Duration::from_millis(2);

/// Runs `request` and returns what it printed, whether or not it succeeded.
/// The error names the command.
pub(super) fn ask(request: &mut Command) -> io::Result<Output> {
    ask_within(request, MANAGER_TIMEOUT)
}

/// Runs `request`, failing with what it printed when it does not succeed.
pub(super) fn tell(request: &mut Command) -> io::Result<()> {
    let output = ask(request)?;
    if output.status.success() {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "`{}` failed with {}: {}",
        shown(request),
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    )))
}

fn ask_within(request: &mut Command, limit: Duration) -> io::Result<Output> {
    let named = |error: io::Error, shown: &str| {
        io::Error::new(error.kind(), format!("could not run `{shown}`: {error}"))
    };
    let shown = shown(request);
    // Files, as a pipe nobody reads meanwhile could fill up.
    let (stdout, stderr) = (tempfile::tempfile()?, tempfile::tempfile()?);
    let started = Instant::now();
    let mut child = request
        .stdin(Stdio::null())
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?)
        .spawn()
        .map_err(|error| named(error, &shown))?;
    loop {
        if let Some(status) = child.try_wait().map_err(|error| named(error, &shown))? {
            return Ok(Output {
                status,
                stdout: contents(stdout)?,
                stderr: contents(stderr)?,
            });
        }
        if started.elapsed() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("`{shown}` did not finish within MANAGER_TIMEOUT ({limit:?})"),
            ));
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn contents(mut file: File) -> io::Result<Vec<u8>> {
    let mut contents = Vec::new();
    file.rewind()?;
    file.read_to_end(&mut contents)?;
    Ok(contents)
}

/// `request` as a person would type it.
fn shown(request: &Command) -> String {
    std::iter::once(request.get_program())
        .chain(request.get_args())
        .map(OsStr::to_string_lossy)
        .collect::<Vec<_>>()
        .join(" ")
}
