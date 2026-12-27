//! As `sandbox_tests.rs`. CI's Windows has no such sandbox, so there they are
//! ignored, and a change needs them run on a PC: see `docs/development.md`.

use std::{fs, os::windows::fs::OpenOptionsExt, path::Path, process::Command as HostCommand};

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

// Covers: a command runs without the sandbox where that can't be built.
// Owner: OS or process
#[tokio::test]
async fn never_runs_without_its_sandbox() {
    let why = unavailable().await;
    let (text, succeeded) = ran(LIMITS, "'it ' + 'ran'", &[]).await;
    assert_eq!(
        (succeeded, text.contains("it ran")),
        (why.is_none(), why.is_none()),
        "{why:?}: {text}"
    );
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
        Ok(run) => {
            let text = run.text().replace("\r\n", "\n");
            (text.replacen(HEADER, "", 1), !run.is_failure())
        }
        Err(error) => (error.to_string(), false),
    }
}

async fn printed(script: &str, folders: &[&Path]) -> String {
    let (text, succeeded) = ran(LIMITS, script, folders).await;
    assert!(succeeded, "{script} failed: {text}");
    text
}

/// A folder beside those of the commands, resolved as a channel's are.
fn shared() -> (TempDir, PathBuf) {
    let beside = limits::folders().unwrap().with_extension("tests");
    fs::create_dir_all(&beside).unwrap();
    let folder = tempfile::tempdir_in(beside).unwrap();
    let path = folder.path().canonicalize().unwrap();
    (folder, path)
}

fn git(folder: &Path, arguments: &[&str]) {
    let run = HostCommand::new("git")
        .args(["-c", "user.name=a", "-c", "user.email=a@example.com"])
        // Keeps `code` as it is, also where Git LFS is set up.
        .args(["-c", "filter.lfs.clean=", "-c", "filter.lfs.process="])
        .args(["-c", "filter.lfs.required=false"])
        .args(arguments)
        .current_dir(windows::plain(folder))
        .output()
        .unwrap();
    assert!(run.status.success(), "git {arguments:?}: {run:?}");
}

/// A project in `folder` with one commit, whose file `code` says `code`. Git
/// LFS should have it, which Git for Windows asks for on most machines.
fn project(folder: &Path, init: &[&str]) {
    fs::create_dir_all(folder).unwrap();
    git(folder, &[&["init", "--quiet"], init].concat());
    fs::write(folder.join("code"), "code\n").unwrap();
    fs::write(folder.join(".gitattributes"), "code filter=lfs\n").unwrap();
    git(folder, &["add", "."]);
    git(folder, &["commit", "--quiet", "--message", "first"]);
}

fn junction(at: &Path, to: &Path) {
    let made = HostCommand::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .args([windows::plain(at), windows::plain(to)])
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
}

// Covers: a project's name ends the text it is in, and no command runs.
// Owner: `sandbox/windows.rs`
#[test]
fn powershell_takes_any_name_as_it_is() {
    let name = "Matt\u{2019}s 'a\u{201a} $b `c \u{201b}\u{2018}";
    let script = format!(
        "[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false); {}",
        windows::quoted(name)
    );
    let said = HostCommand::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(said.stdout).unwrap().trim_end(), name);
}

// Covers: a project on a network drive keeps all commands from running, or a
// local one isn't taken.
// Owner: `sandbox/windows.rs`
#[test]
fn takes_projects_only_from_local_folders() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let app = root.join("app");
    project(&app, &[]);
    let elsewhere = |folder: &str| Project {
        folder: folder.into(),
        data: vec!["HEAD".into(), "objects".into()],
    };
    let refused =
        Err("It has to be in a folder of a drive with a letter, and not on a network.".to_owned());
    for (project, prepared) in [
        (elsewhere(r"\\?\UNC\server\share\app"), refused.clone()),
        (elsewhere(r"\\server\share\app"), refused.clone()),
        (elsewhere(r"\\?\C:\"), refused),
        (
            projects(vec![app.clone()]).remove(0),
            Ok(windows::plain(&app).join(r".git\objects")),
        ),
    ] {
        let at = project.folder.display().to_string();
        let to = root.join("checkout");
        assert_eq!(windows::prepare(&project, &to), prepared, "{at}");
    }
}

// Covers: a command reads what its channel may not, or not what it may, or the
// bot can't read what went wrong.
// Owner: OS or process
#[tokio::test]
#[ignore = "needs the sandbox of a Windows 11 PC, which CI has not"]
async fn reads_only_what_it_was_given() {
    let (_shared, root) = shared();
    let app = root.join("app");
    project(&app, &[]);
    git(&app, &["config", "http.extraheader", SECRET]);
    let hidden = [
        root.join("key"),
        app.join(".env"),
        app.join("code"),
        app.join(".git/hooks/hook"),
        app.join(".git/config"),
    ];
    for hidden in &hidden[..4] {
        fs::write(hidden, SECRET).unwrap();
    }
    let mut search = String::new();
    for hidden in &hidden {
        let shown = windows::plain(hidden);
        search += &format!("[IO.File]::ReadAllText('{}')\n", shown.display());
    }
    let home = std::env::var("USERPROFILE").unwrap();
    search += &format!("[IO.Directory]::GetFileSystemEntries('{home}').Count\n'searched'");
    let (found, _) = ran(LIMITS, &search, &[&app]).await;
    assert!(!found.contains(SECRET), "{found}");
    assert_eq!(found.lines().nth(1), Some("searched"), "{found}");
    let read = "Get-Content app/code; git -C app log --format=%s; git -C app status --short";
    let text = printed(read, &[&app]).await;
    let lines: Vec<_> = text.lines().take(4).collect();
    assert_eq!(lines, ["stdout:", "code", "first", ""], "{text}");
    let wrong = "Write-Error 'went wrong'; cmd /c 'echo said so 1>&2'; [Console]::Out.Write('Ü')";
    let text = printed(wrong, &[]).await;
    for said in ["went wrong", "said so", "Ü"] {
        assert!(text.contains(said) && !text.contains("CLIXML"), "{text}");
    }
    let names = printed("(Get-ChildItem Env:).Name", &[]).await;
    for name in names.lines().skip(1).take_while(|line| !line.is_empty()) {
        let own = [
            "PATH",
            "PSModulePath",
            "TEMP",
            "TMP",
            "GIT_CONFIG_NOSYSTEM",
            "PSExecutionPolicyPreference",
        ];
        assert!(
            own.contains(&name) || windows::KNOWN.contains(&name),
            "{name} came along"
        );
    }
}

// Covers: a project that can't be checked out is an empty folder or a part of
// itself, isn't named, or keeps the others from being there.
// Owner: OS or process
#[tokio::test]
#[ignore = "needs the sandbox of a Windows 11 PC, which CI has not"]
async fn names_a_project_it_cannot_check_out() {
    let (_shared, root) = shared();
    let at = |name: &str| root.join(name);
    let good = at("good");
    project(&good, &[]);
    project(&at("sha256"), &["--object-format=sha256"]);
    git(&root, &["init", "--quiet", "no-commit"]);
    git(&good, &["worktree", "add", "--quiet", "../worktree"]);
    git(&root, &["clone", "--quiet", "--shared", "good", "borrows"]);
    project(&at("reftable"), &[]);
    fs::remove_dir_all(at("reftable/.git/refs/heads")).unwrap();
    fs::write(at("reftable/.git/refs/heads"), "").unwrap();
    project(&at("linked"), &[]);
    fs::rename(at("linked/.git"), at("moved")).unwrap();
    junction(&at("linked/.git"), &at("moved"));
    project(&at("locked"), &[]);
    let _locked = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .share_mode(0)
        .open(at("locked/.git/refs/heads/locked"))
        .unwrap();
    // As one whose name another has too.
    fs::create_dir_all(at("bad/good/.git")).unwrap();

    for (name, checkout) in [
        ("borrows", "good"),
        ("linked", "good"),
        ("locked", "good"),
        ("no-commit", "good"),
        ("reftable", "good"),
        ("sha256", "good"),
        ("worktree", "good"),
        ("bad/good", "good-2"),
    ] {
        let bad = windows::plain(&at(name));
        let text = printed("(Get-ChildItem).Name", &[&bad, &windows::plain(&good)]).await;
        let lines: Vec<_> = text.lines().take(3).collect();
        assert_eq!(lines, ["stdout:", checkout, ""], "{name}: {text}");
        let said = format!(
            "{} is not here",
            bad.display().to_string().replace('/', "\\")
        );
        assert!(text.replace('/', "\\").contains(&said), "{name}: {text}");
    }
}

// Covers: a command changes a shared folder, or leaves something behind.
// Owner: OS or process
#[tokio::test]
#[ignore = "needs the sandbox of a Windows 11 PC, which CI has not"]
async fn keeps_nothing_it_writes() {
    let (_shared, root) = shared();
    let app = root.join("app");
    project(&app, &[]);
    let changes = "Set-Content app/code after; git -C app config user.name a; \
                   git -C app config user.email a; git -C app commit --quiet --all --message second; \
                   git -C app log --format=%s";
    assert!(printed(changes, &[&app]).await.contains("second"));
    assert_eq!(fs::read_to_string(app.join("code")).unwrap(), "code\n");
    let log = printed("git -C app log --format=%s", &[&app]).await;
    assert!(!log.contains("second"), "{log}");
    for at in [
        app.join(".git/HEAD"),
        app.join(".git/objects/new"),
        root.join("new"),
    ] {
        let at = windows::plain(&at);
        let write = format!("[IO.File]::WriteAllText('{}', 'after')", at.display());
        let (text, _) = ran(LIMITS, &write, &[&app]).await;
        let now = fs::read_to_string(&at).unwrap_or_default();
        assert!(!now.contains("after"), "wrote {}: {text}", at.display());
    }

    // Locked, so that it isn't deleted easily, and with a way to elsewhere.
    let kept = root.join("kept");
    fs::write(&kept, "").unwrap();
    let leave = format!(
        "[void](mkdir left); Set-Content left/file mine; attrib +r +s +h left/file; \
         cmd /d /c mklink /J left\\out '{}' >$null 2>$null; \
         icacls left /deny '*S-1-1-0:(OI)(CI)(DE,DC)' >$null 2>$null; $PWD.Path",
        windows::plain(&root).display()
    );
    let (text, _) = ran(LIMITS, &leave, &[]).await;
    let left = Path::new(text.lines().nth(1).unwrap());
    assert!(left.is_absolute() && !left.exists(), "{text}");
    assert!(kept.exists());
}

// Covers: a command gets at a service of this machine, its processes or the
// network.
// Owner: OS or process
#[tokio::test]
#[ignore = "needs the sandbox of a Windows 11 PC, which CI has not"]
async fn reaches_nothing_outside() {
    let by_port = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    by_port.set_nonblocking(true).unwrap();
    let pipe = format!("rho-sandbox-test-{}", std::process::id());
    let _by_pipe = tokio::net::windows::named_pipe::ServerOptions::new()
        .create(format!(r"\\.\pipe\{pipe}"))
        .unwrap();
    let script = format!(
        "function refused($what, $call) {{ try {{ [void](& $call); \"$what ALLOWED\" }} catch {{ \"$what refused\" }} }}
         refused port {{ [Net.Sockets.TcpClient]::new().Connect('127.0.0.1', {port}) }}
         refused network {{ [Net.Sockets.TcpClient]::new().Connect('1.1.1.1', 443) }}
         refused pipe {{ [IO.Pipes.NamedPipeClientStream]::new('.', '{pipe}', 'InOut').Connect(1000) }}
         refused process {{ [Diagnostics.Process]::GetProcessById({own}).Kill() }}",
        port = by_port.local_addr().unwrap().port(),
        own = std::process::id(),
    );
    let text = printed(&script, &[]).await;
    let lines: Vec<_> = text.lines().skip(1).take(4).collect();
    assert_eq!(
        lines,
        [
            "port refused",
            "network refused",
            "pipe refused",
            "process refused"
        ],
        "{text}"
    );
    let reached = by_port.accept().unwrap_err().kind();
    assert_eq!(reached, std::io::ErrorKind::WouldBlock);
}

/// Starts a process that sleeps for `seconds` and isn't waited for.
fn sleeper(seconds: &str) -> String {
    format!(
        "$start = [Diagnostics.ProcessStartInfo]::new('powershell.exe', '-NoProfile -Command Start-Sleep {seconds}'); \
         $start.UseShellExecute = $false; [void][Diagnostics.Process]::Start($start)"
    )
}

// Covers: a command goes past a limit, stops at one that isn't named, or stops
// below it.
// Owner: OS or process
#[tokio::test]
#[ignore = "needs the sandbox of a Windows 11 PC, which CI has not"]
async fn names_the_limit_it_reached() {
    let small = Limits {
        time: Duration::from_secs(60),
        memory_mib: 512,
        tasks: 8,
    };
    let quick = Limits {
        time: Duration::from_secs(3),
        ..LIMITS
    };
    let many = format!(
        "foreach ($i in 1..12) {{ {} }}; Start-Sleep 30",
        sleeper("30")
    );
    for (limits, script, named) in [
        (
            small,
            "$all = [byte[]]::new(700MB); Start-Sleep 30",
            "512 MiB",
        ),
        (small, many.as_str(), "8 processes"),
        (quick, "Start-Sleep 30", "3s"),
    ] {
        let (text, succeeded) = ran(limits, script, &[]).await;
        assert!(!succeeded && text.contains(named), "{script}: {text}");
    }
    let (text, succeeded) = ran(small, "Start-Sleep 1", &[]).await;
    assert!(succeeded, "{text}");
}

// Covers: what a command started goes on once it ended, was cancelled, or Rho
// is gone; or its folder stays.
// Owner: OS or process
#[tokio::test]
#[ignore = "needs the sandbox of a Windows 11 PC, which CI has not"]
async fn ends_all_it_started() {
    // Lengths no other process sleeps for.
    let own = std::process::id();
    let ended = format!("{own}1");
    printed(&sleeper(&ended), &[]).await;
    until(|| !sleeps(&ended)).await;

    // Each marks its folder, which has to go too.
    let marked = |seconds: &str| {
        let sleeper = sleeper(seconds);
        format!("Set-Content {seconds} here; {sleeper}; Start-Sleep 60")
    };
    let folder_of = |seconds: &str| {
        let all = fs::read_dir(limits::folders().unwrap()).unwrap();
        let mut all = all.map(|folder| folder.unwrap().path());
        all.find(|folder| folder.join(seconds).exists())
    };

    let cancelled = format!("{own}2");
    let started = async {
        until(|| sleeps(&cancelled)).await;
        assert!(folder_of(&cancelled).is_some());
    };
    test_session::cancel_once(started, marked(&cancelled)).await;
    until(|| !sleeps(&cancelled) && folder_of(&cancelled).is_none()).await;

    // All that the helper sees of Rho's end is that of its input.
    let orphaned = format!("{own}3");
    let request = Request {
        command: marked(&orphaned),
        projects: Vec::new(),
        limits: LIMITS,
    };
    let (mut helper, rho_is_there) = start(&request).unwrap();
    let mut helper = helper.spawn().unwrap();
    until(|| sleeps(&orphaned)).await;
    let folder = folder_of(&orphaned).unwrap();
    drop(rho_is_there);
    helper.wait().await.unwrap();
    assert!(!sleeps(&orphaned) && !folder.exists());
}

/// Whether a process of this machine, one in a sandbox too, sleeps that long.
fn sleeps(seconds: &str) -> bool {
    let script = format!(
        "@(Get-CimInstance Win32_Process | Where-Object {{ $_.ProcessId -ne $PID -and $_.CommandLine -like '*Start-Sleep {seconds}' }}).Count"
    );
    let count = HostCommand::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .unwrap();
    String::from_utf8_lossy(&count.stdout).trim() != "0"
}

async fn until(condition: impl Fn() -> bool) {
    let met = async {
        while !condition() {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(60), met)
        .await
        .expect("it came to be");
}
