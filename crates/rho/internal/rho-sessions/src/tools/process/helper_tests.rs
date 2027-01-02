use super::*;
use crate::tools::process::Snapshot;
use std::process::Stdio;

use super::fixture::Run;

impl Run {
    fn start(
        script: &str,
        limits: ProcessLimits,
        deadline: Option<Duration>,
    ) -> (Self, UnixStream) {
        Self::spawn(script, limits, deadline, |_| false)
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
        let receipt: Receipt = serde_json::from_slice(&saved).unwrap();
        assert_eq!(receipt.command, "fixture");
        receipt.end.unwrap()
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

// Covers: with a disk that hangs, the commands that lost their connection try
// again and hold every worker, or fill the pool that other sessions save on.
// Owner: process helper client.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn commands_on_a_stuck_disk_hold_up_no_other_session() {
    let home = tempfile::tempdir().unwrap();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let released = Mutex::new(released);
    let (looks, mut looking) = tokio::sync::mpsc::unbounded_channel();
    let hangs = move || {
        let _ = looks.send(());
        let _ = released.lock().unwrap().recv();
    };
    *receipts::ON_OPEN.lock().unwrap() = Some((home.path().into(), Arc::new(hangs)));
    let lost: Vec<_> = (0..200)
        .map(|_| {
            let session = rho_sdk::SessionId::new();
            let receipt = Receipt {
                session: session.to_string(),
                id: Uuid::new_v4().to_string(),
                service: true,
                command: "fixture".into(),
                title: None,
                started: SystemTime::now(),
                end: None,
            };
            let binding = Binding::new(home.path(), &session);
            tokio::spawn(async move {
                let recovered = binding.recover(vec![receipt], &[], Arc::default()).await;
                recovered.unwrap().len()
            })
        })
        .collect();
    for _ in 0..2 {
        looking.recv().await.unwrap();
    }

    let (save, saved) = std::sync::mpsc::channel();
    tokio::spawn(async move { tokio::task::spawn_blocking(move || save.send(())).await });
    // Not a wait of the runtime: its timers stop with its workers.
    let saved = saved.recv_timeout(Duration::from_secs(10));
    let mut hung = 2;
    while looking.try_recv().is_ok() {
        hung += 1;
    }
    drop(release);

    saved.expect("another session goes on");
    assert!(hung <= 8, "{hung} calls at once");
    for command in lost {
        assert_eq!(command.await.unwrap(), 1);
    }
}

#[tokio::test]
async fn a_peer_with_the_wrong_uid_is_rejected_before_the_handshake() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let mut owner = Owner::bind(
        home.path(),
        "session".into(),
        Uuid::new_v4(),
        /*service*/ false,
        /*command*/ "fixture".into(),
        /*title*/ None,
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

// Covers: an update loses the processes an older Rho started, which keep their
// files at the top of the home, or leaves that folder there once they are done.
// Owner: process helper client.
#[tokio::test]
async fn an_older_rhos_process_is_found_and_its_folder_goes() {
    timeout(Duration::from_secs(10), async {
        let (run, daemon) = Run::start("printf output; exit 37", ProcessLimits::default(), None);
        drop(daemon);
        let home = run.home.path();
        let old = home.join("process-v1");
        fs::rename(home.join("state/process-v1"), &old).unwrap();

        let manager = reads_the_result(&run, &[]).await;
        let result = manager.poll(&run.id, None, Duration::ZERO).await.unwrap();
        let output: String = result.chunks.into_iter().map(|chunk| chunk.text).collect();
        assert_eq!(output, "output");

        let session = rho_sdk::SessionId::from_string("session").unwrap();
        let inventory = Inventory::scan(home).unwrap();
        inventory.retire(home, &session, &run.id).unwrap();
        let _ = fs::remove_file(old.join(run.socket.file_name().unwrap()));
        Inventory::scan(home).unwrap();
        assert!(!old.exists());
    })
    .await
    .unwrap();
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
