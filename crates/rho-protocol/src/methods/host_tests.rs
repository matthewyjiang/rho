use serde_json::json;

use super::*;

// Covers: the largest read the daemon answers, with the longest ending
// that says why it failed, still fits one JSON-RPC message, so a client
// never meets a line it must refuse; the message is cut on a character
// boundary.
// Owner: protocol wire contract.
#[test]
fn the_largest_stream_read_fits_one_message() {
    let data = "A".repeat(HOST_STREAM_READ_MAX_BYTES.div_ceil(3) as usize * 4);
    let end = HostStreamEnd::failed("fatal: é".repeat(HOST_STREAM_FAILURE_MAX_BYTES));
    let HostStreamEnd::Failed { message } = &end else {
        unreachable!("failed() makes a failure");
    };
    assert!(message.len() <= HOST_STREAM_FAILURE_MAX_BYTES);
    let message = json!({
        "jsonrpc": "2.0",
        "id": i64::MAX,
        "result": HostStreamReadResponse::new(data, Some(end)),
    });
    let line = serde_json::to_string(&message).unwrap();
    assert!(
        line.len() < MAX_LINE_BYTES,
        "{} bytes exceed the {MAX_LINE_BYTES}-byte limit",
        line.len()
    );
}
