use pretty_assertions::assert_eq;
use serde_json::json;

use super::{Schedule, ServiceCall};
use crate::methods::{HOST_SHELL_FOREGROUND, HOST_SHELL_INPUT, HOST_SHELL_OPEN, HOST_SHELL_RESIZE};

// Covers: a shell's input, resizes and foreground query are answered by
// the connection's reader in place, before it reads the next request, and
// its open in a task of its own. The order keystrokes and resizes reach a
// shell in depends on it: a call in a task of its own may overtake the one
// read before it.
// Owner: the protocol server's scheduling of host shell calls.
#[test]
fn a_shells_input_resizes_and_foreground_keep_their_place() {
    let calls = [
        (HOST_SHELL_INPUT, json!({"shell": "s1", "data": ""})),
        (
            HOST_SHELL_RESIZE,
            json!({"shell": "s1", "columns": 80, "rows": 24}),
        ),
        (HOST_SHELL_FOREGROUND, json!({"shell": "s1"})),
        (
            HOST_SHELL_OPEN,
            json!({"cwd": "/", "term": "xterm-256color", "columns": 80, "rows": 24}),
        ),
    ];
    let in_place: Vec<(&str, bool)> = calls
        .into_iter()
        .map(|(method, params)| {
            let call = ServiceCall::decode(method, Some(params))
                .unwrap_or_else(|error| panic!("{method} decodes: {error:?}"));
            (method, matches!(call.schedule(), Schedule::InPlace))
        })
        .collect();

    assert_eq!(
        in_place,
        vec![
            (HOST_SHELL_INPUT, true),
            (HOST_SHELL_RESIZE, true),
            (HOST_SHELL_FOREGROUND, true),
            (HOST_SHELL_OPEN, false),
        ]
    );
}
