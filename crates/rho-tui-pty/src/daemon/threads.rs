//! What a running process's threads are doing, for the failure message of a
//! daemon that won't exit. Each platform gives what it offers without a
//! debugger: call stacks from `sample` on macOS, and on Linux what the kernel
//! has each thread waiting for.
//!
//! Collecting is best effort and bounded by [`COLLECT_LIMIT`]. What goes wrong
//! is told in the text, so it can't replace the failure the text explains.

#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::time::Duration;

/// How long [`describe`] may take.
//
// Four times the 15 s `sample` took for a debug rho daemon on a macOS CI
// runner busy with the whole test suite (run 51245508507). For a small test
// binary it took 1.4 s there.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const COLLECT_LIMIT: Duration = Duration::from_secs(60);

/// One line per thread of `pid`: its name, its state, the kernel function it
/// sleeps in, and its system call (number, arguments, stack pointer, program
/// counter). Reading these waits for nothing `pid` does.
///
/// Tokio's idle workers exit when the runtime shuts down, so a `tokio-rt-worker`
/// still here runs a blocking task, or an async task that blocks its worker.
#[cfg(target_os = "linux")]
pub(super) fn describe(pid: u32) -> String {
    use std::{fs, path::Path, time::Instant};

    fn field(task: &Path, name: &str) -> String {
        match fs::read_to_string(task.join(name)) {
            Ok(value) => value.trim().to_owned(),
            Err(error) => format!("({error})"),
        }
    }

    let started = Instant::now();
    let tasks = match fs::read_dir(format!("/proc/{pid}/task")) {
        Ok(tasks) => tasks,
        Err(error) => return format!("could not list its threads: {error}"),
    };
    let mut lines = Vec::new();
    for task in tasks.flatten() {
        if started.elapsed() >= COLLECT_LIMIT {
            lines.push(format!("gave up after COLLECT_LIMIT ({COLLECT_LIMIT:?})"));
            break;
        }
        let path = task.path();
        let status = field(&path, "status");
        let state = status
            .lines()
            .find_map(|line| line.strip_prefix("State:"))
            .unwrap_or(&status)
            .trim();
        lines.push(format!(
            "{} {}: state {state}, wchan {}, syscall {}",
            task.file_name().to_string_lossy(),
            field(&path, "comm"),
            field(&path, "wchan"),
            field(&path, "syscall"),
        ));
    }
    lines.join("\n")
}

/// The call stacks `sample` saw `pid`'s threads in over one second.
#[cfg(target_os = "macos")]
pub(super) fn describe(pid: u32) -> String {
    sample(pid).unwrap_or_else(|error| format!("could not run `sample`: {error}"))
}

#[cfg(target_os = "macos")]
fn sample(pid: u32) -> std::io::Result<String> {
    use std::{
        fs,
        process::{Command, Stdio},
    };

    let dir = tempfile::tempdir()?;
    let report = dir.path().join("report");
    // A file, not a pipe: nobody reads while `sample` runs.
    let messages = dir.path().join("messages");
    let output = fs::File::create(&messages)?;
    let mut sample = Command::new("/usr/bin/sample")
        // `-mayDie` reads the symbols first, in case `pid` exits meanwhile.
        .args([&pid.to_string(), "1", "-mayDie", "-file"])
        .arg(&report)
        .stdin(Stdio::null())
        .stdout(output.try_clone()?)
        .stderr(output)
        .spawn()?;
    let problem = match super::poll(COLLECT_LIMIT, || sample.try_wait().transpose()) {
        Some(Ok(status)) if status.success() => None,
        Some(Ok(status)) => Some(format!("`sample` failed with {status}")),
        Some(Err(error)) => Some(format!("could not wait for `sample`: {error}")),
        None => {
            // Not waited for, which could block: it stays a zombie until this
            // test process exits.
            let _ = sample.kill();
            Some(format!(
                "`sample` was killed after COLLECT_LIMIT ({COLLECT_LIMIT:?})"
            ))
        }
    };
    let report = fs::read(&report).unwrap_or_default();
    let report = String::from_utf8_lossy(&report);
    // Hundreds of lines of loaded libraries follow the stacks.
    let stacks = report
        .split("\nBinary Images:")
        .next()
        .unwrap_or_default()
        .trim();
    if problem.is_none() && !stacks.is_empty() {
        return Ok(stacks.to_owned());
    }
    // What there is of the report may be cut short, so say what went wrong.
    let problem = problem.unwrap_or_else(|| "`sample` wrote no report".to_owned());
    let messages = fs::read(&messages).unwrap_or_default();
    let messages = String::from_utf8_lossy(&messages);
    Ok(format!("{problem}\n{}\n{}", messages.trim(), stacks))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn describe(_pid: u32) -> String {
    format!(
        "not collected: {} has no simple way to read another process's stacks",
        std::env::consts::OS
    )
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[path = "threads_tests.rs"]
mod tests;
