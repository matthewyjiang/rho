//! A client beside a daemon of rho 3.34 or earlier, which checks nothing.

use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        MeshListResponse, SharedSettings, SharedStatus, SharedUnavailable, CONFIG_SCHEMA, HELLO,
        MESH_LIST, SHARED_GET, SHARED_SET, SHARED_STOP,
    },
    Client, ClientHello, ClientInfo, ErrorCode, Message, MessageReader, MessageWriter, Response,
    RpcError, SettingChange, SettingKey, SettingValue, PROTOCOL_VERSION,
};
use serde_json::json;

use super::{
    labels::MODE,
    tests::{item, restorable, view, TIMEOUT},
    *,
};

/// A client of a daemon that names no feature and whose setup is `now`, with
/// the calls it gets that change something. It refuses those.
async fn beside(now: &View) -> (Client, Arc<Mutex<Vec<String>>>) {
    let (ours, theirs) = tokio::io::duplex(1024 * 1024);
    let calls = Arc::new(Mutex::new(Vec::new()));
    let (seen, setup) = (Arc::clone(&calls), json!(now.setup));
    let mesh = json!(MeshListResponse::new(now.this_machine.clone(), Vec::new()));
    tokio::spawn(async move {
        let (read, write) = tokio::io::split(theirs);
        let (mut reader, mut writer) = (MessageReader::new(read), MessageWriter::new(write));
        while let Ok(Some(line)) = reader.read_line().await {
            let Ok(Message::Request(request)) = Message::parse(&line) else {
                panic!("expected a request: {line:?}");
            };
            let outcome = match request.method.as_str() {
                HELLO => Ok(json!({
                    "protocol": PROTOCOL_VERSION,
                    "daemon": {"version": "3.34.0", "pid": 1, "build": "test"},
                })),
                SHARED_GET => Ok(setup.clone()),
                CONFIG_SCHEMA => Ok(json!(rho_sessions::config::agent_schema())),
                MESH_LIST => Ok(mesh.clone()),
                other => {
                    seen.lock().unwrap().push(other.to_owned());
                    Err(RpcError::new(ErrorCode::ConfigConflict, "refused"))
                }
            };
            let id = Some(request.id);
            let answer = Message::Response(Response { id, outcome });
            if writer.write(&answer).await.is_err() {
                return;
            }
        }
    });
    let hello = ClientHello::frontend(ClientInfo {
        name: "test".into(),
        version: "0".into(),
    });
    let (client, _, _) = Client::handshake(ours, hello).await.unwrap();
    (client, calls)
}

fn calls(seen: &Mutex<Vec<String>>) -> Vec<String> {
    seen.lock().unwrap().clone()
}

/// A machine in `mode` that can restore; whether syncing settled that mode.
fn in_mode(mode: &str, settled_here: bool) -> View {
    let value = vec![SettingChange::Set {
        key: SettingKey::new(MODE),
        value: SettingValue::Text(mode.to_owned()),
    }];
    let mut mode = item(MODE, Some(value), vec![], SharedStatus::Following);
    if !settled_here {
        mode.local.as_mut().unwrap().revision = None;
    }
    restorable(view(vec![mode]))
}

// Covers: a restore is said to bring Bypass back only where it can: not on a
// machine that is in Bypass, or whose mode syncing never settled. While the
// settings can't be read, it may.
// Owner: the client's stand-in for the daemon's checks.
#[test]
fn a_restore_names_bypass_only_where_it_may_come_back() {
    let mut unreadable = restorable(view(vec![]));
    unreadable.setup.settings = SharedSettings::Unavailable {
        reason: SharedUnavailable::Saving,
    };
    let said = [
        in_mode("supervised", /*settled_here*/ true),
        in_mode("bypass", /*settled_here*/ true),
        in_mode("supervised", /*settled_here*/ false),
        unreadable,
    ]
    .map(|view| view.restore().unwrap().len());
    assert_eq!(said, [1, 0, 0, 1]);
}

// Covers: a restore that was said to allow nothing isn't asked of a daemon
// that checks nothing once Bypass may come back, as after a stricter mode
// arrived. One that still can't loosen the mode is.
// Owner: the client's stand-in for the daemon's checks.
#[tokio::test]
async fn a_restore_beside_an_older_daemon_reads_the_mode_again() {
    let how = Stop {
        restore: true,
        ..Stop::default()
    };
    for (now, asked) in [("bypass", vec![SHARED_STOP]), ("supervised", vec![])] {
        let (client, seen) = beside(&in_mode(now, /*settled_here*/ true)).await;
        let answer = stop(&client, &in_mode("bypass", /*settled_here*/ true), how).await;
        assert_eq!(calls(&seen), asked, "{now}");
        assert_eq!(
            matches!(answer, Err(SyncError::RestoreChanged)),
            asked.is_empty()
        );
    }
}

// Covers: the first change shared of a setting isn't asked of a daemon that
// checks nothing once the value here isn't the one the person saw, though no
// count tells. The one they saw is.
// Owner: the client's stand-in for the daemon's checks.
#[tokio::test]
async fn a_change_for_all_beside_an_older_daemon_reads_the_value_again() {
    let minutes = |value: u64| SettingChange::Set {
        key: SettingKey::new(TIMEOUT),
        value: SettingValue::Integer(value),
    };
    let not_shared = |value: u64| {
        let here = Some(vec![minutes(value)]);
        view(vec![item(TIMEOUT, here, vec![], SharedStatus::Separate)])
    };
    let seen = not_shared(60);
    let setting = seen.settings().unwrap().remove(0);
    let change = Decision::ForAll(minutes(90));
    for (now, asked) in [(60, vec![SHARED_SET]), (70, vec![])] {
        let (client, sent) = beside(&not_shared(now)).await;
        let answer = decide(&client, &seen, &setting, &change).await;
        assert_eq!(calls(&sent), asked, "{now}");
        assert_eq!(matches!(answer, Err(SyncError::Changed)), asked.is_empty());
    }
}
