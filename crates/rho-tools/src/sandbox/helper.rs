//! The process between Rho and a command in the sandbox.

#[cfg(unix)]
use std::{
    fs::{self, File},
    os::fd::{AsFd, AsRawFd},
    path::Path,
};
use std::{
    io::{self, Write},
    thread,
    time::Duration,
};

use mxc_sdk::v1::{self, SpawnExtendedOptions, SpawnStdio, WaitResult};
#[cfg(unix)]
use mxc_sdk::v1::{ContainerRequest, FilesystemPolicy};

#[cfg(windows)]
use super::windows::{keep_from_command, policy};
use super::{
    limits::{self, Watch},
    Request,
};

/// How often it looks whether the command ended.
const LOOK: Duration = Duration::from_millis(5);

/// Runs the command that Rho writes to this process's input, and returns the
/// code to exit with. To be called first thing, as each thread of this process
/// counts in the limits too.
pub fn helper() -> u8 {
    run().unwrap_or_else(|why| {
        say(format_args!(
            "The command was not run, or not to its end. {why}."
        ));
        1
    })
}

/// Not with `eprintln`, which the tests' program keeps to itself.
pub(super) fn say(what: std::fmt::Arguments<'_>) {
    let _ = writeln!(io::stderr(), "{what}");
}

fn run() -> Result<u8, String> {
    // As in every release build for Windows that didn't rule it out, which
    // `cargo install` doesn't. `.cargo/config.toml` does it for Rho's own.
    if mxc_sdk::mxc_telemetry::REQUIRED_COLLECTION_ELIGIBLE {
        return Err(
            "This Rho comes from `cargo install`, and its sandbox would report to \
                    Microsoft. Install Rho as https://matthewyjiang.github.io/rho/installation \
                    says for Windows to run commands"
                .into(),
        );
    }
    let mut line = String::new();
    let read = io::stdin().read_line(&mut line);
    read.map_err(|error| error.to_string())?;
    let request: Request = serde_json::from_str(&line).map_err(|error| error.to_string())?;
    let rho = keep_from_command().map_err(|error| error.to_string())?;
    let rho = thread::spawn(|| io::copy(&mut { rho }, &mut io::sink()));

    let mut watch = Watch::new(&request)?;
    let mut options = SpawnExtendedOptions::default();
    options.stdio = SpawnStdio::Inherit;
    let mut command = v1::spawn_with_extended_options(policy(&request, &watch.scratch)?, options)
        .map_err(|error| limits::explained(error.to_string()))?;
    let mut limit = None;
    // The input ends when Rho does, or when it cancels the command.
    while !rho.is_finished() && limit.is_none() {
        let ended = command.try_wait_detailed();
        if ended.map_err(|error| error.to_string())?.is_some() {
            break;
        }
        thread::sleep(LOOK);
        limit = watch.passed()?;
    }
    if rho.is_finished() || limit.is_some() {
        command.kill().map_err(|error| error.to_string())?;
    }
    // Also ends what the command left running.
    let ended = command.wait_detailed();
    if let Some(limit) = limit.or_else(|| watch.reached()) {
        say(format_args!("Limit reached: {limit}."));
        return Ok(1);
    }
    match ended.map_err(|error| error.to_string())? {
        WaitResult::Exited(code) => Ok(u8::try_from(code).unwrap_or(1)),
        // Rho keeps the time, so MXC is given none that could run out.
        WaitResult::TimedOut => Ok(1),
    }
}

/// What the command may see: what is named here, and what MXC always shows,
/// which is the system's programs and settings. It is offline, as MXC lets
/// nothing through that `network` doesn't allow.
#[cfg(unix)]
fn policy(request: &Request, scratch: &Path) -> Result<ContainerRequest, String> {
    let text = |path: &Path| match path.to_str() {
        Some(text) => Ok(text.to_owned()),
        None => Err(format!("{} is not UTF-8", path.display())),
    };
    let mut words = vec![include_str!("checkout.sh").into(), "bash".into()];
    words.push(request.command.clone());
    let mut filesystem = FilesystemPolicy::default();
    // MXC itself shows only parts of it, without `/usr/local` or headers.
    filesystem.readonly_paths.push("/usr".into());
    for project in &request.projects {
        words.push(text(&project.folder)?);
        for path in &project.data {
            filesystem.readonly_paths.push(text(path)?);
        }
    }
    let scratch = text(scratch)?;
    // On Linux it is one the sandbox has of its own.
    if cfg!(target_os = "macos") {
        filesystem.readwrite_paths.push(scratch.clone());
    }
    let words = words.iter().map(|word| word.replace('\'', r"'\''"));
    let words: Vec<_> = words.map(|word| format!("'{word}'")).collect();
    let mut policy = ContainerRequest::new(format!("exec bash -c {}", words.join(" ")));
    let environment = [
        ("PATH", "/usr/bin:/bin"),
        ("HOME", &scratch),
        ("TMPDIR", &scratch),
        ("LANG", "C.UTF-8"),
    ];
    policy.environment = Some(environment.map(|(k, v)| (k.into(), v.into())).to_vec());
    policy.filesystem = Some(filesystem);
    policy.working_directory = Some(scratch);
    Ok(policy)
}

/// Keeps from the command what this process has and a child would get: the
/// files that whatever started Rho left open, room for what is in memory at a
/// crash, which some systems keep, and its input. That it returns. A command
/// that got hold of it could keep its end from being seen.
#[cfg(unix)]
fn keep_from_command() -> io::Result<File> {
    extern "C" fn go_on(_signal: libc::c_int) {}
    // The shell around this ignores it, which the command would get too. A
    // handler ends with this process.
    // SAFETY: the handler does nothing.
    unsafe { libc::signal(libc::SIGTERM, go_on as *const () as libc::sighandler_t) };
    let input = io::stdin().as_fd().try_clone_to_owned()?;
    let nothing = File::open("/dev/null")?;
    let no_dump = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `no_dump` is a limit, both files are open, and setsid has no
    // preconditions. Rho ends its own process group at once, so this leaves it.
    if unsafe {
        libc::setrlimit(libc::RLIMIT_CORE, &no_dump) == -1
            || libc::dup2(nothing.as_raw_fd(), libc::STDIN_FILENO) == -1
            || libc::setsid() == -1
    } {
        return Err(io::Error::last_os_error());
    }
    for file in fs::read_dir("/dev/fd")? {
        let number = file?.file_name().to_string_lossy().parse().unwrap_or(0);
        if number > 2 {
            // SAFETY: only sets a flag. One that is closed by now is an error.
            unsafe { libc::fcntl(number, libc::F_SETFD, libc::FD_CLOEXEC) };
        }
    }
    Ok(input.into())
}
