use super::*;
use crate::app::daemon_host::machine_test_support::caller_on;
use base64::Engine as _;
use pretty_assertions::assert_eq;
use rho_protocol::HostStreamReadParams;

fn shell() -> Shell {
    Shell {
        id: "test".to_owned(),
        device: Arc::new(Device {
            home: Default::default(),
            name: "phone".into(),
            generation: "first".into(),
        }),
        cwd: HostPath::new("/"),
        opened_at: now(),
        columns: 80,
        rows: 24,
        history: Arc::default(),
        handle: None,
        attached: None,
        expires: None,
        ended: None,
    }
}

// Covers: a stale connection closing after takeover can't detach the new one,
// and a rotated credential with the same device name gets no access.
// Owner: the daemon's kept-shell registry.
#[tokio::test(start_paused = true)]
async fn only_the_current_attachment_controls_the_detached_deadline() {
    let registry = Registry::default();
    let entry = shell();
    let owner = entry.device.clone();
    let params = HostShellAttachParams {
        id: entry.id.clone(),
        offset: 0,
    };
    registry.lock().push(entry);

    let rotated = Arc::new(Device {
        home: owner.home.clone(),
        name: owner.name.clone(),
        generation: "next".into(),
    });
    assert!(registry.list(&rotated).shells.is_empty());
    assert!(registry
        .attach(rotated.clone(), caller_on(3), params.clone())
        .is_err());
    registry.end(&rotated, &params.id);
    let old = caller_on(1);
    let old_id = registry
        .attach(owner.clone(), old.clone(), params.clone())
        .unwrap()
        .shell;
    let pending = old.read_stream(HostStreamReadParams::new(
        old_id.clone(),
        0,
        1u32.try_into().unwrap(),
    ));
    tokio::pin!(pending);
    tokio::select! {biased; _=&mut pending=>panic!("no output yet"), ()=tokio::task::yield_now()=>{}}
    let current = caller_on(2);
    let new_id = registry
        .attach(owner.clone(), current.clone(), params.clone())
        .unwrap()
        .shell;
    registry.lock()[0].history.append(b"x");
    let answer = pending.await.unwrap();
    assert_eq!(
        (answer.data, answer.end),
        (String::new(), Some(HostStreamEnd::Closed))
    );
    old.close_stream(&old_id);
    tokio::time::advance(Duration::from_hours(169)).await;
    assert!(registry.list(&owner).shells[0].attached);
    current.close_stream(&new_id);
    while registry.list(&owner).shells[0].attached {
        tokio::task::yield_now().await;
    }
    tokio::time::advance(Duration::from_hours(167)).await;
    assert_eq!(registry.list(&owner).shells.len(), 1);
    tokio::time::advance(Duration::from_hours(1)).await;
    assert!(registry.attach(owner, current, params).is_err());
}

// Covers: discarded output moves the absolute offset, even between reads;
// reconnecting at an applied offset neither repeats nor loses the last bytes.
// Owner: daemon replay through the protocol's stream reader.
#[tokio::test]
async fn replay_reports_the_first_byte_still_available() {
    let registry = Registry::default();
    let entry = shell();
    let history = entry.history.clone();
    let owner = entry.device.clone();
    let mut params = HostShellAttachParams {
        id: entry.id.clone(),
        offset: 0,
    };
    registry.lock().push(entry);
    let first = caller_on(1);
    let stream = registry
        .attach(owner.clone(), first.clone(), params.clone())
        .unwrap()
        .shell;
    history.append(b"old");
    history.append(&vec![b'x'; BYTES]);
    let read = first
        .read_stream(HostStreamReadParams::new(
            stream.clone(),
            0,
            1u32.try_into().unwrap(),
        ))
        .await
        .unwrap();
    assert_eq!(read.offset, Some(3));
    assert_eq!(read.data, "eA==");
    params.offset = BYTES as u64 + 3;
    first.close_stream(&stream);
    history.append(b"tail");
    history.lock().end = Some(HostStreamEnd::exited(0));
    let next = caller_on(2);
    let attached = registry
        .attach(owner, next.clone(), params.clone())
        .unwrap();
    let read = next
        .read_stream(HostStreamReadParams::new(
            attached.shell,
            params.offset,
            8u32.try_into().unwrap(),
        ))
        .await
        .unwrap();
    assert_eq!(read.offset, Some(params.offset));
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(read.data)
            .unwrap(),
        b"tail"
    );
    assert_eq!(read.end, Some(HostStreamEnd::exited(0)));
}

// Covers: split mode changes and resets before the retained window, not
// modes set by later bytes that the terminal will replay itself.
// Owner: the daemon's retained output boundary.
#[test]
fn lost_prefix_restores_only_known_modes() {
    let entry = shell();
    let prefix = b"\x1b[?1h\x1bc\x1b[?25l\x1b[?1049;1000;1004h\x1b[?1003;2004;9999h";
    entry.history.append(prefix);
    entry.history.append(b"\x1b[?2004l");
    entry.history.append(&vec![b'x'; BYTES - 8 - prefix.len()]);
    for _ in prefix {
        entry.history.append(b"x");
    }
    assert_eq!(
        entry.window(Some(0)).modes,
        Some(vec![1003, 1004, 1049, 2004])
    );
    assert_eq!(entry.window(Some(prefix.len() as u64)).modes, None);
}

// Covers: an outage detaches rather than destroying output or extending the
// deadline. A readable set without the credential still ends the shell.
// Owner: the kept-shell credential sweep.
#[tokio::test(start_paused = true)]
async fn an_unreadable_store_is_not_revocation() {
    let registry = Registry::default();
    let mut tokens = DaemonTokenSet::default();
    let mut entry = shell();
    tokens.rotate(&entry.device.name).unwrap();
    Arc::get_mut(&mut entry.device).unwrap().generation =
        crate::app::http_guard::sha256_hex(tokens.secret_hash("phone").unwrap());
    let owners = [entry.device.clone()];
    let history = entry.history.clone();
    let params = HostShellAttachParams {
        id: entry.id.clone(),
        offset: 0,
    };
    registry.lock().push(entry);
    let caller = caller_on(1);
    let old = registry
        .attach(owners[0].clone(), caller.clone(), params.clone())
        .unwrap();
    history.append(b"x");
    for _ in 0..3 {
        registry.sweep(&owners, None);
        tokio::time::advance(Duration::from_secs(4)).await;
    }
    assert!(!history.stop.is_cancelled());
    assert!(registry
        .with_handle(caller.connection, &old.shell, Handle::clone)
        .is_none());
    assert_eq!(
        registry.lock()[0].expires.unwrap() - Instant::now(),
        LIFETIME - Duration::from_secs(12)
    );
    registry.sweep(&owners, Some(&tokens));
    let resumed = registry
        .attach(owners[0].clone(), caller.clone(), params)
        .unwrap();
    let output = caller
        .read_stream(HostStreamReadParams::new(
            resumed.shell,
            0,
            1u32.try_into().unwrap(),
        ))
        .await
        .unwrap();
    assert_eq!(output.data, "eA==");
    tokens.revoke("phone");
    registry.sweep(&owners, Some(&tokens));
    assert!(history.stop.is_cancelled());
}
