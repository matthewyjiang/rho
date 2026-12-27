//! Each runs real commands in a real sandbox, with secrets and services made
//! up for it. Where there is none they pass without a check, but not in CI,
//! which has to have one.

use std::{
    fs,
    io::ErrorKind,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::net::UnixListener,
    },
    path::{Path, PathBuf},
    process::Command as HostCommand,
    time::Duration,
};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;

const SECRET: &str = "canary-3f9c";

async fn has_sandbox() -> bool {
    let why = unavailable().await;
    let in_ci = std::env::var_os("CI").is_some();
    assert!(why.is_none() || !in_ci, "CI needs the sandbox: {why:?}");
    if let Some(why) = &why {
        eprintln!("not checked, as there is no sandbox here: {why}");
    }
    why.is_none()
}

/// What `script` printed on both streams, and whether it succeeded.
async fn ran(limits: Limits, script: &str, folders: &[&Path]) -> (String, bool) {
    let folders = folders.iter().map(|folder| folder.to_path_buf()).collect();
    let cancellation = RunCancellation::default();
    match run_within(
        limits,
        script,
        folders,
        /*max_output_bytes*/ 64_000,
        &cancellation,
    )
    .await
    {
        Ok(run) => (run.text().to_owned(), !run.is_failure()),
        Err(error) => (error.to_string(), false),
    }
}

async fn printed(script: &str, folders: &[&Path]) -> String {
    let (text, succeeded) = ran(LIMITS, script, folders).await;
    assert!(succeeded, "{script} failed: {text}");
    text
}

/// A folder outside of `/tmp`, which the sandbox has one of its own of.
fn scratch() -> (TempDir, PathBuf) {
    let program = std::env::current_exe().unwrap();
    let folder = TempDir::new_in(program.parent().unwrap()).unwrap();
    let path = folder.path().canonicalize().unwrap();
    (folder, path)
}

fn git(folder: &Path, arguments: &[&str]) {
    let run = HostCommand::new("git")
        .args(["-c", "user.name=a", "-c", "user.email=a@example.com"])
        .args(arguments)
        .current_dir(folder)
        .output()
        .unwrap();
    assert!(run.status.success(), "git {arguments:?}: {run:?}");
}

/// A project in `folder` with one commit, whose file `code` says `code`.
fn project(folder: &Path, init: &[&str]) {
    fs::create_dir_all(folder).unwrap();
    git(folder, &[&["init", "--quiet"], init].concat());
    fs::write(folder.join("code"), "code\n").unwrap();
    git(folder, &["add", "code"]);
    git(folder, &["commit", "--quiet", "--message", "first"]);
}

// Covers: a command reads what its channel may not, or not what it may.
// Owner: OS or process
#[tokio::test]
async fn reads_only_what_it_was_given() {
    if !has_sandbox().await {
        return;
    }
    let (_scratch, root) = scratch();
    let shared = root.join("shared");
    let inner = shared.join("ignored/inner");
    let notes = root.join("notes");
    for folder in [&shared, &inner] {
        project(folder, &[]);
        git(folder, &["config", "http.extraheader", SECRET]);
        fs::write(folder.join(".git/hooks/hook"), SECRET).unwrap();
    }
    fs::create_dir(&notes).unwrap();
    // Neither committed nor in a project.
    for hidden in [
        root.join("key"),
        shared.join(".env"),
        shared.join("ignored/file"),
        shared.join("code"),
        notes.join("note"),
    ] {
        fs::write(hidden, SECRET).unwrap();
    }
    std::os::unix::fs::symlink(root.join("key"), shared.join("link")).unwrap();
    git(&shared, &["add", "link"]);
    git(&shared, &["commit", "--quiet", "--message", "second"]);

    // Without close-on-exec, as what started Rho may have left it one.
    let key = fs::File::open(root.join("key")).unwrap();
    // SAFETY: `dup` returns a new descriptor, which nothing else owns.
    let inherited = unsafe { OwnedFd::from_raw_fd(libc::dup(key.as_raw_fd())) };

    let folders = [inner.as_path(), &shared, &notes];
    let (shown, there) = (shared.display(), root.display());
    let search = format!(
        "cat <&{}; cat {shown}/link; grep -raF {SECRET} {there} /git /tmp /etc /dev/shm",
        inherited.as_raw_fd()
    );
    let (found, _) = ran(LIMITS, &search, &folders).await;
    assert!(!found.contains(SECRET), "{found}");
    let read = format!(
        "cd {shown} && cat code ignored/inner/code && git log --format=%s \
         && git show HEAD:code && ls {there}"
    );
    assert_eq!(
        printed(&read, &folders)
            .await
            .lines()
            .take(7)
            .collect::<Vec<_>>(),
        ["stdout:", "code", "code", "second", "first", "code", "shared"],
    );
    let names = printed("tr '\\0' '\\n' < /proc/1/environ | cut -d= -f1 | sort", &[]).await;
    for name in names.lines().skip(1).take_while(|line| !line.is_empty()) {
        // What systemd adds, `sh` too, and the two Rho sets.
        let known = ["INVOCATION_ID", "OLDPWD", "PATH", "PWD", "XDG_RUNTIME_DIR"];
        assert!(known.contains(&name), "{name} came along");
    }
}

// Covers: a project that can't be checked out is an empty folder or a part of
// itself, isn't named, or keeps the others from being there.
// Owner: OS or process
#[tokio::test]
async fn names_a_project_it_cannot_check_out() {
    if !has_sandbox().await {
        return;
    }
    let (_scratch, root) = scratch();
    let at = |name: &str| root.join(name);
    let good = at("good");
    project(&good, &[]);
    git(&good, &["config", "uploadpack.allowFilter", "true"]);
    project(&at("sha256"), &["--object-format=sha256"]);
    git(&root, &["init", "--quiet", "no-commit"]);
    let source = format!("file://{}", good.display());
    for arguments in [
        &["-C", "good", "worktree", "add", "--quiet", "../worktree"][..],
        &["clone", "--quiet", "--shared", "good", "borrows"],
        &[
            "clone",
            "--quiet",
            "--no-checkout",
            "--filter=blob:none",
            &source,
            "partial",
        ],
    ] {
        git(&root, arguments);
    }
    // As a repository has it that keeps its branches in one file.
    project(&at("reftable"), &[]);
    fs::remove_dir_all(at("reftable/.git/refs/heads")).unwrap();
    fs::write(at("reftable/.git/refs/heads"), "").unwrap();
    project(&at("linked"), &[]);
    fs::rename(at("linked/.git"), at("moved")).unwrap();
    std::os::unix::fs::symlink(at("moved"), at("linked/.git")).unwrap();

    project(&at("linked-head"), &[]);
    let head = at("linked-head/.git/HEAD");
    fs::remove_file(&head).unwrap();
    std::os::unix::fs::symlink("refs/heads/main", head).unwrap();

    for name in [
        "borrows",
        "linked",
        "linked-head",
        "no-commit",
        "partial",
        "reftable",
        "sha256",
        "worktree",
    ] {
        let bad = at(name);
        let script = format!("cat {}/code; ls {}", good.display(), root.display());
        let text = printed(&script, &[&bad, &good]).await;
        let lines: Vec<_> = text.lines().take(3).collect();
        assert_eq!(lines, ["stdout:", "code", "good"], "{name}");
        let said = format!("{} is not here", bad.display());
        assert!(text.contains(&said), "{name}: {text}");
    }

    // One in another, which Git could take for it.
    let damaged = good.join("damaged");
    project(&damaged, &[]);
    fs::write(damaged.join(".git/HEAD"), "").unwrap();
    let script = format!("ls {}", good.display());
    let text = printed(&script, &[&damaged, &good]).await;
    let lines: Vec<_> = text.lines().take(3).collect();
    assert_eq!(lines, ["stdout:", "code", ""], "{text}");
    let said = format!("{} is not here", damaged.display());
    assert!(text.contains(&said), "{text}");
}

// Covers: a command changes a shared folder, or leaves something behind.
// Owner: OS or process
#[tokio::test]
async fn keeps_nothing_it_writes() {
    if !has_sandbox().await {
        return;
    }
    let (_scratch, shared) = scratch();
    project(&shared, &[]);
    let shown = shared.display();
    let changes = format!(
        "cd {shown} && echo after > code && git config user.name a && git config user.email a \
         && git commit --quiet --all --message second && git log --format=%s"
    );
    assert!(printed(&changes, &[&shared]).await.contains("second"));
    assert_eq!(fs::read_to_string(shared.join("code")).unwrap(), "code\n");
    let log = printed(&format!("git -C {shown} log --format=%s"), &[&shared]).await;
    assert!(!log.contains("second"), "{log}");
    for at in [
        "/git/0/HEAD",
        "/git/0/objects/new",
        "/usr/new",
        "/dev/new",
        "/dev/shm/new",
    ] {
        let (text, succeeded) = ran(LIMITS, &format!("echo after > {at}"), &[&shared]).await;
        assert!(!succeeded, "wrote {at}: {text}");
    }

    printed("echo mine > /tmp/left && cat /tmp/left", &[]).await;
    let (_, still_there) = ran(LIMITS, "cat /tmp/left", &[]).await;
    assert!(!still_there);
    assert!(!Path::new("/tmp/left").exists());
}

// Covers: a command gets at a service of this machine, its processes or the
// network.
// Owner: OS or process
#[tokio::test]
async fn reaches_nothing_outside() {
    if !has_sandbox().await {
        return;
    }
    let (_scratch, shared) = scratch();
    let by_file = UnixListener::bind(shared.join("socket")).unwrap();
    let by_port = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    by_file.set_nonblocking(true).unwrap();
    by_port.set_nonblocking(true).unwrap();
    project(&shared, &[]);
    let pipe = shared.join("pipe");
    assert!(HostCommand::new("mkfifo")
        .arg(&pipe)
        .status()
        .unwrap()
        .success());
    // Open, so that a writer would get through rather than wait.
    let _reader = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&pipe)
        .unwrap();

    let port = by_port.local_addr().unwrap().port();
    let script = format!(
        r#"python3 - <<'END'
import ctypes, fcntl, os, socket
def refused(what, call):
    try:
        call()
    except OSError as error:
        print(what, "refused" if error.errno in (1, 13) else "failed")
    else:
        print(what, "ALLOWED")
def system_call(number, *arguments):
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.syscall(ctypes.c_long(number), *arguments) < 0:
        raise OSError(ctypes.get_errno(), "")
def connect():
    socket.socket(socket.AF_UNIX).connect("{shown}/socket")
def write():
    os.write(os.open("{shown}/pipe", os.O_WRONLY | os.O_NONBLOCK), b"x")
keyctl = {{"x86_64": 250, "aarch64": 219}}[os.uname().machine]
refused("unix socket", connect)
refused("pipe", write)
refused("vsock", lambda: socket.socket(40))
refused("netlink", lambda: socket.socket(socket.AF_NETLINK))
refused("lease", lambda: fcntl.fcntl(os.open("/git/0/HEAD", os.O_RDONLY), fcntl.F_SETLEASE, fcntl.F_RDLCK))
refused("delegation", lambda: fcntl.fcntl(os.open("/git/0/HEAD", os.O_RDONLY), 1040, b"\0" * 8))
refused("io_uring", lambda: system_call(425, 1, 0))
refused("keys", lambda: system_call(keyctl, 0, -3, 0))
refused("other numbers", lambda: system_call(0x40000000 + 41, 1, 1, 0))
refused("port", lambda: socket.create_connection(("127.0.0.1", {port}), 5))
refused("network", lambda: socket.create_connection(("192.0.2.1", 80), 5))
print("pair", len(socket.socketpair()))
print("processes", len([name for name in os.listdir("/proc") if name.isdigit()]) < 9)
END"#,
        shown = shared.display(),
    );
    let text = printed(&script, &[&shared]).await;
    let lines: Vec<_> = text
        .lines()
        .skip(1)
        .take_while(|line| !line.is_empty())
        .collect();
    assert_eq!(
        lines,
        [
            // Neither is there.
            "unix socket failed",
            "pipe failed",
            "vsock refused",
            "netlink refused",
            "lease refused",
            "delegation refused",
            "io_uring refused",
            "keys refused",
            "other numbers refused",
            // Nothing listens on the sandbox's own loopback, and there is no way out.
            "port failed",
            "network failed",
            "pair 2",
            "processes True",
        ]
    );
    assert_eq!(by_file.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    assert_eq!(by_port.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

// Covers: a command goes past a limit, or stops at one that isn't named.
// Owner: OS or process
#[tokio::test]
async fn names_the_limit_it_reached() {
    if !has_sandbox().await {
        return;
    }
    let small = Limits {
        // `bash` takes 15 s to give up on starting a process.
        time: Duration::from_secs(60),
        memory_mib: 64,
        tasks: 20,
    };
    let quick = Limits {
        time: Duration::from_secs(1),
        ..LIMITS
    };
    for (limits, script, named) in [
        (small, "head -c 200M /dev/zero > /tmp/file; true", "64 MiB"),
        (
            small,
            "head -c 200M /dev/zero | tail -c 200M | wc -c",
            "64 MiB",
        ),
        (
            small,
            "for i in {1..40}; do sleep 30 & done; true",
            "20 processes",
        ),
        (quick, "sleep 30", "1s"),
    ] {
        let (text, succeeded) = ran(limits, script, &[]).await;
        assert!(!succeeded && text.contains(named), "{script}: {text}");
    }
}

// Covers: what a command started goes on once it ended or was cancelled.
// Owner: OS or process
#[tokio::test]
async fn ends_all_it_started() {
    if !has_sandbox().await {
        return;
    }
    // Lengths no other process sleeps for.
    let own = std::process::id();
    let ended = format!("{own}.25");
    printed(&format!("setsid -f sleep {ended} >/dev/null 2>&1"), &[]).await;
    until(|| !sleeps(&ended)).await;

    let cancelled = format!("{own}.5");
    let script = format!("setsid -f sleep {cancelled}; sleep {cancelled}");
    let cancellation = RunCancellation::default();
    let run = run_within(
        LIMITS,
        &script,
        Vec::new(),
        /*max_output_bytes*/ 64_000,
        &cancellation,
    );
    let cancel = async {
        until(|| sleeps(&cancelled)).await;
        cancellation.cancel();
    };
    let (run, ()) = tokio::join!(run, cancel);
    assert!(matches!(run, Err(AppToolError::Cancelled)), "{run:?}");
    until(|| !sleeps(&cancelled)).await;
}

/// Whether a process of this machine, one in a sandbox too, is `sleep length`.
fn sleeps(length: &str) -> bool {
    let wanted = format!("sleep\0{length}\0").into_bytes();
    fs::read_dir("/proc")
        .unwrap()
        .filter_map(Result::ok)
        .any(|process| fs::read(process.path().join("cmdline")).is_ok_and(|line| line == wanted))
}

async fn until(condition: impl Fn() -> bool) {
    let met = async {
        while !condition() {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), met)
        .await
        .expect("it came to be");
}

// Covers: a command runs without its sandbox when that can't be set up.
// Owner: OS or process
#[tokio::test]
async fn never_runs_without_its_sandbox() {
    // Not in a scope, so no limit is in force.
    let (_scratch, root) = scratch();
    let made = root.join("made");
    let unlimited = HostCommand::new("/bin/sh")
        .args(["-c", &in_scope(LIMITS), "sh", "touch"])
        .arg(&made)
        .output()
        .unwrap();
    assert!(!unlimited.status.success());
    assert!(!made.exists());

    if !has_sandbox().await {
        return;
    }
    // A mount that can't be made.
    let missing = Project {
        folder: root.clone(),
        data: vec!["/nowhere".into()],
    };
    let run = sandboxed(LIMITS, "echo it ran", &[missing])
        .unwrap()
        .output()
        .await
        .unwrap();
    assert!(!run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "");
}
