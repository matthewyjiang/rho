//! The process between Rho and a command in the sandbox.

use std::{fs, io, path::Path, thread, time::Duration};

use mxc_sdk::v1::{
    self, ContainerRequest, FilesystemPolicy, SpawnExtendedOptions, SpawnStdio, WaitResult,
};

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
        eprintln!("The command was not run, or not to its end. {why}.");
        1
    })
}

fn run() -> Result<u8, String> {
    extern "C" fn go_on(_signal: libc::c_int) {}
    // systemd may send it to all of the scope once the memory ran out, which
    // this has to say yet.
    // SAFETY: the handler does nothing.
    unsafe { libc::signal(libc::SIGTERM, go_on as *const () as libc::sighandler_t) };
    let mut line = String::new();
    let read = io::stdin().read_line(&mut line);
    read.map_err(|error| error.to_string())?;
    let request: Request = serde_json::from_str(&line).map_err(|error| error.to_string())?;
    let rho = thread::spawn(|| io::copy(&mut io::stdin(), &mut io::sink()));
    keep_open_files().map_err(|error| error.to_string())?;

    let mut watch = Watch::new(&request)?;
    let mut options = SpawnExtendedOptions::default();
    options.stdio = SpawnStdio::Inherit;
    let mut command = v1::spawn_with_extended_options(policy(&request)?, options)
        .map_err(|error| limits::explained(error.to_string()))?;
    watch.started()?;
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
        eprintln!("Limit reached: {limit}.");
        return Ok(1);
    }
    match ended.map_err(|error| error.to_string())? {
        WaitResult::Exited(code) => Ok(u8::try_from(code).unwrap_or(1)),
        _ => Ok(1),
    }
}

/// What the command may see: what is named here, and what MXC always shows,
/// which is the system's programs and settings.
fn policy(request: &Request) -> Result<ContainerRequest, String> {
    let text = |path: &Path| match path.to_str() {
        Some(text) => Ok(text.to_owned()),
        None => Err(format!("{} is not UTF-8", path.display())),
    };
    let mut words = vec![include_str!("checkout.sh").into(), "bash".into()];
    words.push(request.command.clone());
    let mut filesystem = FilesystemPolicy::default();
    filesystem.readonly_paths.push("/usr".into());
    for project in &request.projects {
        words.push(text(&project.folder)?);
        for path in &project.data {
            filesystem.readonly_paths.push(text(path)?);
        }
    }
    let scratch = text(&request.scratch)?;
    // On Linux it is one the sandbox has of its own.
    if cfg!(target_os = "macos") {
        filesystem.readwrite_paths.push(scratch.clone());
    }
    let words = words.iter().map(|word| word.replace('\'', r"'\''"));
    let words: Vec<_> = words.map(|word| format!("'{word}'")).collect();
    let mut policy = ContainerRequest::new(format!("exec bash -c {} </dev/null", words.join(" ")));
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

/// Keeps from the command what files this process was started with, which every
/// child gets of what started Rho.
fn keep_open_files() -> io::Result<()> {
    for file in fs::read_dir("/dev/fd")? {
        let number = file?.file_name().to_string_lossy().parse().unwrap_or(0);
        if number > 2 {
            // SAFETY: only sets a flag. One that is closed by now is an error.
            unsafe { libc::fcntl(number, libc::F_SETFD, libc::FD_CLOEXEC) };
        }
    }
    Ok(())
}
