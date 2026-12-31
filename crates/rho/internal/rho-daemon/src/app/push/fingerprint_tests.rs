use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol as wire;

/// An approval to run `command` in `/repo`, as `docs/push.md`'s vector asks
/// it with `cargo test`.
fn run(command: &str) -> wire::Ask {
    wire::Ask::Approval(wire::ApprovalAsk {
        source: wire::ApprovalSource::Rho,
        operation: wire::Operation::RunProcess {
            program: PathBuf::from("/bin/sh"),
            args: Vec::new(),
            shell_command: Some(command.to_owned()),
            cwd: PathBuf::from("/repo"),
        },
        reason: String::new(),
    })
}

// Covers: an ask's fingerprint is the one `docs/push.md`'s vector names for
// the same ask, differs for another ask, and does not depend on the order
// its JSON's keys come in, which `preserve_order` would keep.
// Owner: ask fingerprint (pure).
#[test]
fn an_asks_fingerprint_is_its_sorted_json_hashed() {
    let of = |ask: &wire::Ask| super::of(ask).map(|fingerprint| fingerprint.as_str().to_owned());
    assert_eq!(
        of(&run("cargo test")).as_deref(),
        Some("EcYTbjOkUQSGXUGCQXDDTg")
    );
    assert_ne!(of(&run("rm -rf /")), of(&run("cargo test")));

    let mut reversed = serde_json::Map::new();
    reversed.insert(
        "b".to_owned(),
        serde_json::json!({"z": 1, "a": [{"y": 2, "x": 3}]}),
    );
    reversed.insert("a".to_owned(), serde_json::json!(0));
    assert_eq!(
        serde_json::to_string(&super::sorted(serde_json::Value::Object(reversed))).unwrap(),
        r#"{"a":0,"b":{"a":[{"x":3,"y":2}],"z":1}}"#
    );
}
