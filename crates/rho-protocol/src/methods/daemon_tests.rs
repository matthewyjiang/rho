use pretty_assertions::assert_eq;
use serde_json::json;

use super::{HelloAnswer, HelloResponse};
use crate::{DaemonId, DaemonIdentity};

// Covers: the daemon's identity rides beside the hello's flattened answer
// without touching what an older client reads (`daemon` stays the
// process), and a newer client reads an older daemon's answer as naming
// none.
// Owner: protocol wire compatibility.
#[test]
fn the_hello_identity_is_read_across_versions() {
    let process = json!({"version": "3.16.0", "pid": 7, "build": "b1"});
    let old_hello = json!({"protocol": {"major": 0, "minor": 1}, "daemon": process});
    let mut new_hello = old_hello.clone();
    new_hello["identity"] = json!({
        "id": "67e55044-10b1-426f-9247-bb680e5fe0c8",
        "name": "workstation",
    });

    let old_reader: HelloResponse = serde_json::from_value(new_hello.clone()).unwrap();
    assert_eq!(
        old_reader,
        serde_json::from_value::<HelloResponse>(old_hello.clone()).unwrap()
    );
    let new_reader: HelloAnswer = serde_json::from_value(new_hello).unwrap();
    assert_eq!(
        new_reader.identity,
        Some(DaemonIdentity::new(
            DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap(),
            "workstation"
        ))
    );
    let from_old_daemon: HelloAnswer = serde_json::from_value(old_hello).unwrap();
    assert_eq!(from_old_daemon.identity, None);
}
