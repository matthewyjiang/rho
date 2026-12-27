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

/// No test. Rho starts its own program as the helper, which is this one here.
#[test]
fn is_the_helper() {
    if std::env::args().nth(1).as_deref() == Some(HELPER) {
        std::process::exit(helper().into());
    }
}

/// What the tests' program prints before that.
const HEADER: &str = "\nrunning 1 test\n";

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
        Ok(run) => (run.text().replacen(HEADER, "", 1), !run.is_failure()),
        Err(error) => (error.to_string(), false),
    }
}

async fn printed(script: &str, folders: &[&Path]) -> String {
    let (text, succeeded) = ran(LIMITS, script, folders).await;
    assert!(succeeded, "{script} failed: {text}");
    text
}

/// A folder outside of `/tmp`, which the sandbox has one of its own of. Its path
/// is short, as a socket's has to be.
fn scratch() -> (TempDir, PathBuf) {
    let folder = tempfile::Builder::new()
        .prefix("shared")
        .tempdir_in("/var/tmp")
        .unwrap();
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
    let inner = shared.join("ignored/shared");
    let notes = root.join("notes");
    for folder in [&shared, &inner] {
        project(folder, &[]);
        git(folder, &["config", "http.extraheader", SECRET]);
        fs::write(folder.join(".git/hooks/hook"), SECRET).unwrap();
    }
    fs::create_dir(&notes).unwrap();
    // Neither committed nor in a project.
    let hidden = [
        root.join("key"),
        shared.join(".env"),
        shared.join("ignored/file"),
        shared.join("code"),
        notes.join("note"),
        shared.join(".git/config"),
    ];
    for hidden in &hidden[..5] {
        fs::write(hidden, SECRET).unwrap();
    }
    std::os::unix::fs::symlink(root.join("key"), shared.join("link")).unwrap();
    git(&shared, &["add", "link"]);
    git(&shared, &["commit", "--quiet", "--message", "second"]);

    // Without close-on-exec, as what started Rho may have left it one.
    let key = fs::File::open(root.join("key")).unwrap();
    // SAFETY: `dup` returns a new descriptor, which nothing else owns.
    let inherited = unsafe { OwnedFd::from_raw_fd(libc::dup(key.as_raw_fd())) };

    let folders = [shared.as_path(), &inner, &notes];
    let mut search = format!(
        "cat <&{}; cat shared/link; grep -raF {SECRET} . {}",
        inherited.as_raw_fd(),
        root.display()
    );
    for hidden in &hidden {
        search += &format!("; cat '{}'", hidden.display());
    }
    let (found, _) = ran(LIMITS, &search, &folders).await;
    assert!(!found.contains(SECRET), "{found}");
    let read = "cat shared/code shared-2/code && git -C shared log --format=%s \
                && git -C shared show HEAD:code";
    assert_eq!(
        printed(read, &folders)
            .await
            .lines()
            .take(6)
            .collect::<Vec<_>>(),
        ["stdout:", "code", "code", "second", "first", "code"],
    );
    let names = "{ env; tr '\\0' '\\n' </proc/1/environ; } 2>/dev/null | cut -d= -f1 | sort -u";
    let names = printed(names, &[]).await;
    for name in names.lines().skip(1).take_while(|line| !line.is_empty()) {
        // The shells add some of these.
        let known = [
            "HOME", "LANG", "OLDPWD", "PATH", "PWD", "SHLVL", "TMPDIR", "_",
        ];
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
        let text = printed("cat good/code; ls -d */", &[&bad, &good]).await;
        let lines: Vec<_> = text.lines().take(4).collect();
        assert_eq!(lines, ["stdout:", "code", "good/", ""], "{name}");
        let said = format!("{} is not here", bad.display());
        assert!(text.contains(&said), "{name}: {text}");
    }

    // Nor does another project pass for it.
    let bad = at("bad/good");
    fs::create_dir_all(bad.join(".git")).unwrap();
    let text = printed("ls -d */", &[&bad, &good]).await;
    assert_eq!(text.lines().nth(1), Some("good-2/"), "{text}");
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
    let changes = "cd ./* && echo after > code && git config user.name a \
                   && git config user.email a && git commit --quiet --all --message second \
                   && git log --format=%s";
    assert!(printed(changes, &[&shared]).await.contains("second"));
    assert_eq!(fs::read_to_string(shared.join("code")).unwrap(), "code\n");
    let log = printed("cd ./* && git log --format=%s", &[&shared]).await;
    assert!(!log.contains("second"), "{log}");
    let data = shared.join(".git");
    for at in [
        &data.join("HEAD"),
        &data.join("objects/new"),
        Path::new("/usr/new"),
    ] {
        let write = format!("echo after > '{}'", at.display());
        let (text, succeeded) = ran(LIMITS, &write, &[&shared]).await;
        assert!(!succeeded, "wrote {}: {text}", at.display());
    }

    // Locked, so that it isn't deleted easily.
    let leave = "mkdir left && echo mine > left/file && chmod 0 left && pwd";
    let text = printed(leave, &[]).await;
    let left = Path::new(text.lines().nth(1).unwrap()).join("left");
    assert!(!left.exists(), "{}", left.display());
    let (_, still_there) = ran(LIMITS, "ls left", &[]).await;
    assert!(!still_there);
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
import os, socket
def refused(what, call):
    try:
        call()
    except OSError:
        print(what, "refused")
    else:
        print(what, "ALLOWED")
def connect():
    socket.socket(socket.AF_UNIX).connect("{shown}/socket")
def write():
    os.write(os.open("{shown}/pipe", os.O_WRONLY | os.O_NONBLOCK), b"x")
refused("unix socket", connect)
refused("pipe", write)
refused("vsock", lambda: socket.socket(40).connect((2, 22)))
refused("port", lambda: socket.create_connection(("127.0.0.1", {port}), 5))
refused("network", lambda: socket.create_connection(("192.0.2.1", 80), 5))
refused("process", lambda: os.kill({own}, 0))
print("pair", len(socket.socketpair()))
END"#,
        shown = shared.display(),
        own = std::process::id(),
    );
    let text = printed(&script, &[&shared]).await;
    let lines: Vec<_> = text.lines().skip(1).take(7).collect();
    assert_eq!(
        lines,
        [
            "unix socket refused",
            "pipe refused",
            "vsock refused",
            "port refused",
            "network refused",
            "process refused",
            "pair 2",
        ],
        "{text}"
    );
    assert_eq!(by_file.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    assert_eq!(by_port.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

// Covers: a command goes past a limit, stops at one that isn't named, or stops
// below it.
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
    let file = "dd if=/dev/zero of=file bs=1048576 count=200";
    for (limits, script, named) in [
        (
            small,
            "perl -e '$_ = \"x\" x (200 << 20); sleep 30'",
            "64 MiB",
        ),
        // On macOS the one limit of a file, which `dd` names.
        (
            small,
            file,
            if cfg!(target_os = "macos") {
                "File too large"
            } else {
                "64 MiB"
            },
        ),
        (
            small,
            "for i in {1..40}; do sleep 30 & done; wait",
            "20 processes",
        ),
        (quick, "sleep 30", "1s"),
    ] {
        let (text, succeeded) = ran(limits, script, &[]).await;
        assert!(!succeeded && text.contains(named), "{script}: {text}");
    }
    // Nor do other programs count, which macOS runs many of in sandboxes.
    let (text, succeeded) = ran(small, "sleep 1", &[]).await;
    assert!(succeeded, "{text}");
}

// Covers: what a command started goes on once it ended, was cancelled, or Rho
// is gone; or its folder stays after a cancel.
// Owner: OS or process
#[tokio::test]
async fn ends_all_it_started() {
    if !has_sandbox().await {
        return;
    }
    // Lengths no other process sleeps for, in a session of its own.
    let own = std::process::id();
    let detached = |length: &str| {
        format!("perl -MPOSIX -e 'fork and exit; setsid; exec \"sleep\", \"{length}\"'")
    };
    let ended = format!("{own}.25");
    let script = format!("{} >/dev/null 2>&1", detached(&ended));
    printed(&script, &[]).await;
    until(|| !sleeps(&ended)).await;

    let cancelled = format!("{own}.5");
    let script = format!(
        "touch {cancelled}; {}; sleep {cancelled}",
        detached(&cancelled)
    );
    // On Linux its folder is one that only the sandbox has. On macOS it is made
    // by the script in the one that the helper deletes.
    let folders = |at: &Path| {
        let all = fs::read_dir(at).into_iter().flatten().flatten();
        all.map(|folder| folder.path())
    };
    let has_folder = || {
        let ours = folders(&std::env::temp_dir());
        ours.filter(|folder| folder.to_string_lossy().contains("/rho-sandbox-"))
            .flat_map(|folder| folders(&folder))
            .any(|folder| folder.join(&cancelled).exists())
    };
    let started = async {
        until(|| sleeps(&cancelled)).await;
        assert_eq!(has_folder(), cfg!(target_os = "macos"));
    };
    test_session::cancel_once(started, script).await;
    until(|| !sleeps(&cancelled) && !has_folder()).await;

    // All that the helper sees of Rho's end is that of its input. On Linux the
    // command tries to keep that from it, through what the first process has.
    let hold = if cfg!(target_os = "linux") {
        "exec 9>/proc/1/fd/0; "
    } else {
        ""
    };
    let orphaned = format!("{own}.75");
    let request = Request {
        command: format!("{hold}{}; sleep {orphaned}", detached(&orphaned)),
        projects: Vec::new(),
        limits: LIMITS,
    };
    let (mut helper, rho_is_there) = start(&request).unwrap();
    let mut helper = helper.spawn().unwrap();
    until(|| sleeps(&orphaned)).await;
    drop(rho_is_there);
    until(|| !sleeps(&orphaned)).await;
    helper.wait().await.unwrap();
}

/// Whether a process of this machine, one in a sandbox too, is `sleep length`.
fn sleeps(length: &str) -> bool {
    let all = HostCommand::new("ps")
        .args(["-Ao", "args"])
        .output()
        .unwrap();
    let all = String::from_utf8_lossy(&all.stdout);
    all.lines().any(|line| line == format!("sleep {length}"))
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

// Covers: a command runs without its sandbox or its limits when those can't be
// set up.
// Owner: OS or process
#[tokio::test]
async fn never_runs_without_its_sandbox() {
    let request = |data: &[&str]| Request {
        command: "echo it ran".to_owned(),
        projects: vec![Project {
            folder: "/nowhere".into(),
            data: data.iter().map(PathBuf::from).collect(),
        }],
        limits: LIMITS,
    };
    // Not in a scope, so no limit is in force. On macOS the helper needs none.
    #[cfg(target_os = "linux")]
    {
        let mut unlimited = Command::new(std::env::current_exe().unwrap());
        unlimited.arg(HELPER);
        let (input, mut rho) = std::io::pipe().unwrap();
        serde_json::to_writer(&mut rho, &request(&[])).unwrap();
        rho.write_all(b"\n").unwrap();
        let run = unlimited.stdin(input).output().await.unwrap();
        assert!(!run.status.success());
        assert_eq!(String::from_utf8_lossy(&run.stdout), HEADER);
    }

    if !has_sandbox().await {
        return;
    }
    let request = request(&["/nowhere/.git/HEAD"]);
    let (mut helper, _rho_is_there) = start(&request).unwrap();
    // Linux can't show the command that data. On macOS, which would only not
    // let it read any, there is no place for its folder.
    if cfg!(target_os = "macos") {
        helper.env("TMPDIR", "/nowhere");
    }
    let run = helper.output().await.unwrap();
    assert!(!run.status.success(), "{run:?}");
    assert_eq!(String::from_utf8_lossy(&run.stdout), HEADER);
}
