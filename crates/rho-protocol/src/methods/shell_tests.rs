use pretty_assertions::assert_eq;

use super::*;

// Covers: what is typed into a shell, which may be a password at a
// prompt, never shows in its params' debug form, so a daemon or client
// that logs a call does not log the keys.
// Owner: protocol redaction.
#[test]
fn shell_inputs_debug_form_hides_what_was_typed() {
    let params = HostShellInputParams::new(HostStreamId::new("1"), b"hunter2\r");

    assert_eq!(
        format!("{params:?}"),
        "HostShellInputParams { shell: HostStreamId(\"1\"), data_len: 12, .. }"
    );
}
