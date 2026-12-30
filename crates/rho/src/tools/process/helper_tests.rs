use super::*;
use crate::tools::process::Snapshot;
use std::process::Stdio;

struct Run {
    home: tempfile::TempDir,
    socket: PathBuf,
    id: String,
    helper: tokio::task::JoinHandle<io::Result<()>>,
}

impl Run {
    fn start(
        script: &str,
        limits: ProcessLimits,
        deadline: Option<Duration>,
    ) -> (Self, UnixStream) {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let id = Uuid::new_v4();
        let owner = Owner::bind(home.path(), "session".into(), id, /*service*/ true).unwrap();
        let socket = owner.socket.clone();
        let mut command = Command::new("/bin/sh");
        command
            .env_clear()
            .env("HOME", home.path())
            .env("RHO_HOME", home.path())
            .env("XDG_RUNTIME_DIR", home.path())
            .current_dir(home.path())
            .args(["-c", script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        rho_tools::process_session::start_in_own_session(command.as_std_mut());
        let (daemon, initial) = UnixStream::pair().unwrap();
        let helper =
            tokio::spawn(owner.run(command, deadline, limits, initial, crate::daemon::runs_for));
        (
            Self {
                home,
                socket,
                id: id.to_string(),
                helper,
            },
            daemon,
        )
    }

    async fn connect(&self, home: &Path, version: u8) -> UnixStream {
        let meta = home.metadata().unwrap();
        let mut stream = UnixStream::connect(&self.socket).await.unwrap();
        let hello = (version, (meta.dev(), meta.ino()), "session", &self.id);
        let bytes = serde_json::to_vec(&hello).unwrap();
        stream.write_all(&bytes).await.unwrap();
        stream
    }

    async fn finish(self, mut daemon: UnixStream) -> End {
        daemon.write_u8(ACK).await.unwrap();
        self.helper.await.unwrap().unwrap();
        let saved = fs::read(self.socket.with_extension("json")).unwrap();
        assert!(!String::from_utf8_lossy(&saved).contains("secret"));
        serde_json::from_slice::<Receipt>(&saved)
            .unwrap()
            .end
            .unwrap()
    }
}

async fn next(daemon: &mut UnixStream) -> Snapshot {
    let mut bytes = vec![0; daemon.read_u64().await.unwrap() as usize];
    daemon.read_exact(&mut bytes).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

thread_local! {
    static FORKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

extern "C" fn count_fork() {
    FORKS.with(|forks| forks.set(forks.get() + 1));
}

// Covers: each background command forks the daemon, whose threads stand still
// while its page tables are copied.
// Owner: process helper start.
#[test]
fn a_helper_starts_without_a_fork() {
    // SAFETY: the handler only counts, on the thread that forks.
    let counts = unsafe { libc::pthread_atfork(Some(count_fork), None, None) };
    assert_eq!(counts, 0);
    let home = tempfile::tempdir().unwrap();
    // This program is the test runner, which finds no test of that name.
    let started = client::helper_command(&std::env::current_exe().unwrap(), home.path())
        .args(["--exact", "none"])
        .stdin(Stdio::null())
        .status();
    assert_eq!((started.unwrap().success(), FORKS.get()), (true, 0));
}

#[tokio::test]
async fn a_peer_with_the_wrong_uid_is_rejected_before_the_handshake() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let mut owner = Owner::bind(
        home.path(),
        "session".into(),
        Uuid::new_v4(),
        /*service*/ false,
    )
    .unwrap();
    // Use the real credentials of a Unix socket against a different expected uid.
    owner.uid = owner.uid.wrapping_add(1);
    let _peer = UnixStream::connect(&owner.socket).await.unwrap();
    assert_eq!(
        Owner::accept(&owner.listener, owner.uid, &[])
            .await
            .unwrap_err()
            .kind(),
        io::ErrorKind::PermissionDenied
    );
}

#[tokio::test]
async fn reconnect_continues_at_the_cursor_and_collects_the_real_exit() {
    timeout(Duration::from_secs(10), async {
        let (run, mut daemon) = Run::start(
            "printf secret; while [ ! -e go ]; do sleep 0.01; done; printf after >&2; exit 37",
            ProcessLimits::default(),
            None,
        );
        let first = loop {
            let view = next(&mut daemon).await;
            if !view.chunks.is_empty() {
                break view;
            }
        };
        assert_eq!(first.chunks[0].text, "secret");
        drop(daemon);
        let other = tempfile::tempdir_in("/tmp").unwrap();
        for (home, version) in [(other.path(), VERSION), (run.home.path(), VERSION + 1)] {
            let mut rejected = run.connect(home, version).await;
            assert!(rejected.read_u8().await.is_err());
        }
        let mut daemon = run.connect(run.home.path(), VERSION).await;
        // Finish the reconnect only after the exit. Publishing it must not drop the stream.
        fs::write(run.home.path().join("go"), []).unwrap();
        let path = run.socket.with_extension("json");
        while serde_json::from_slice::<Receipt>(&fs::read(&path).unwrap())
            .unwrap()
            .end
            .is_none()
        {
            tokio::task::yield_now().await;
        }
        daemon.write_u64(first.next_cursor).await.unwrap();
        let mut output = String::new();
        loop {
            let view = next(&mut daemon).await;
            for chunk in view.chunks {
                output.push_str(&chunk.text);
            }
            if !view.state.is_live() {
                break;
            }
        }
        assert_eq!(output, "after");
        assert_eq!(run.finish(daemon).await.code, Some(37));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn explicit_stop_ends_a_connected_command_without_expiring_it() {
    timeout(Duration::from_secs(10), async {
        let (run, mut daemon) = Run::start("exec sleep 60", ProcessLimits::default(), None);
        assert_eq!(next(&mut daemon).await.state, State::Running);
        daemon.write_u8(STOP).await.unwrap();
        assert_eq!(next(&mut daemon).await.state, State::Terminated);
        let end = run.finish(daemon).await;
        assert!(!end.expired);
        assert!(end.signal.is_some());
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn disconnect_keeps_the_command_deadline_and_records_which_timer_won() {
    for (deadline, expected) in [
        (None, State::Terminated),
        (Some(Duration::from_millis(50)), State::TimedOut),
    ] {
        timeout(Duration::from_secs(10), async {
            let limits = ProcessLimits {
                retention: Duration::from_millis(250),
                ..ProcessLimits::default()
            };
            let (run, daemon) = Run::start("exec sleep 60", limits, deadline);
            drop(daemon);
            run.helper.await.unwrap().unwrap();
            let saved = fs::read(run.socket.with_extension("json")).unwrap();
            let end = serde_json::from_slice::<Receipt>(&saved)
                .unwrap()
                .end
                .unwrap();
            assert_eq!(end.state, expected);
            assert_eq!(end.expired, deadline.is_none());
        })
        .await
        .unwrap();
    }
}

// Covers: a command of a session the daemon can't open is stopped as if no
// daemon ran. One too old to know of helpers doesn't count.
// Owner: process helper supervision.
#[tokio::test]
async fn a_running_daemon_keeps_a_command_nobody_connects_to() {
    use crate::daemon::{acquire_lock, DaemonPaths};
    for (version, state) in [
        (env!("CARGO_PKG_VERSION"), State::Exited),
        ("0.0.1", State::Terminated),
    ] {
        let limits = ProcessLimits {
            retention: Duration::from_millis(100),
            ..ProcessLimits::default()
        };
        let (run, daemon) = Run::start("while [ ! -e go ]; do sleep 0.01; done", limits, None);
        let home = run.home.path().canonicalize().unwrap();
        let paths = DaemonPaths::resolve(&home, |_| None).unwrap();
        let _lock = acquire_lock(&paths).unwrap();
        let record = serde_json::json!({
            "pid": 1, "version": version, "protocol": rho_protocol::PROTOCOL_VERSION,
            "started_at": 0, "socket": "",
        });
        fs::write(&paths.info_file, record.to_string()).unwrap();
        drop(daemon);
        // timing-ok: the limit has to pass several times
        tokio::time::sleep(Duration::from_secs(1)).await;
        fs::write(home.join("go"), []).unwrap();
        run.helper.await.unwrap().unwrap();
        let saved = fs::read(run.socket.with_extension("json")).unwrap();
        let end = serde_json::from_slice::<Receipt>(&saved).unwrap().end;
        assert_eq!(end.unwrap().state, state, "{version}");
    }
}

#[tokio::test]
async fn a_failed_receipt_write_keeps_the_exit_until_storage_recovers() {
    timeout(Duration::from_secs(10), async {
        let (run, mut daemon) = Run::start(
            "while [ ! -e go ]; do sleep 0.01; done; printf secret; exit 37",
            ProcessLimits::default(),
            None,
        );
        let path = run.socket.with_extension("json");
        fs::rename(&path, path.with_extension("original")).unwrap();
        fs::create_dir(&path).unwrap();
        fs::write(run.home.path().join("go"), []).unwrap();
        let mut output = String::new();
        loop {
            let view = next(&mut daemon).await;
            for chunk in view.chunks {
                output.push_str(&chunk.text);
            }
            if !view.state.is_live() {
                assert_eq!(view.exit_code, Some(37));
                assert!(view.terminal_detail.is_some());
                break;
            }
        }
        assert_eq!(output, "secret");
        fs::remove_dir(&path).unwrap();
        while !path.is_file() {
            // timing-ok: poll interval of a tripwire wait
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(run.finish(daemon).await.code, Some(37));
    })
    .await
    .unwrap();
}

/// A daemon that connects to `run`, whose conversation has `consumed`, once it
/// read the result.
async fn reads_the_result(run: &Run, consumed: &[String]) -> super::super::ProcessManager {
    let manager = super::super::ProcessManager::new(ProcessLimits::default());
    let session = rho_sdk::SessionId::from_string("session").unwrap();
    let receipts = Inventory::scan(run.home.path()).unwrap();
    let receipts = receipts.read(run.home.path(), &session).unwrap();
    manager
        .bind_helpers(run.home.path(), &session, receipts, consumed)
        .await
        .unwrap();
    super::super::manager::ended(&manager.get(&run.id).unwrap()).await;
    manager
}

// Covers: a daemon that ends after it read a command's result, but before the
// conversation was saved with it, takes the output with it.
// Owner: process helper client.
#[tokio::test]
async fn a_result_stays_with_the_helper_until_the_conversation_has_it() {
    timeout(Duration::from_secs(10), async {
        let (run, daemon) = Run::start("printf output; exit 37", ProcessLimits::default(), None);
        drop(daemon);
        let read = async || {
            let manager = reads_the_result(&run, &[]).await;
            let result = manager.poll(&run.id, None, Duration::ZERO).await.unwrap();
            let output: String = result.chunks.into_iter().map(|chunk| chunk.text).collect();
            (manager, (output, result.exit_code))
        };

        let (unsaved, first) = read().await;
        unsaved.detach_helpers();
        let (saved, second) = read().await;
        let whole = ("output".to_owned(), Some(37));
        assert_eq!((first, second), (whole.clone(), whole));

        saved.helper_results_saved(std::slice::from_ref(&run.id));
        run.helper.await.unwrap().unwrap();
    })
    .await
    .unwrap();
}

// Covers: a restart disconnects before the last save, so that save's results
// count as settled, their receipts go, and no daemon ends their helpers.
// Owner: process helper client.
#[tokio::test]
async fn the_next_daemon_ends_a_helper_the_last_save_missed() {
    timeout(Duration::from_secs(10), async {
        let (run, daemon) = Run::start("exit 37", ProcessLimits::default(), None);
        drop(daemon);
        let consumed = std::slice::from_ref(&run.id);
        let restarting = reads_the_result(&run, &[]).await;
        restarting.detach_helpers();
        restarting.helper_results_saved(consumed);
        tokio::task::yield_now().await;
        assert!(!restarting.kept_summaries()[0].told);

        let next = reads_the_result(&run, consumed).await;
        run.helper.await.unwrap().unwrap();
        loop {
            let changed = next.notified_owned();
            if next.kept_summaries()[0].told {
                break;
            }
            changed.await;
        }
    })
    .await
    .unwrap();
}
