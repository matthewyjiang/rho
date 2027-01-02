use serde_json::json;

use super::*;

// Covers: the largest read the daemon answers, with the longest ending
// that carries words for people (why it failed, or a shell's signal),
// still fits one JSON-RPC message, so a client never meets a line it must
// refuse; the words are cut on a character boundary.
// Owner: protocol wire contract.
#[test]
fn the_largest_stream_read_fits_one_message() {
    let data = "A".repeat(HOST_STREAM_READ_MAX_BYTES.div_ceil(3) as usize * 4);
    let long = "fatal: é".repeat(HOST_STREAM_END_WORDS_MAX_BYTES);
    for end in [
        HostStreamEnd::failed(long.clone()),
        HostStreamEnd::signaled(long.clone()),
    ] {
        let (HostStreamEnd::Failed { message: words } | HostStreamEnd::Signaled { signal: words }) =
            &end
        else {
            unreachable!("both carry words");
        };
        assert!(words.len() <= HOST_STREAM_END_WORDS_MAX_BYTES);
        let message = json!({
            "jsonrpc": "2.0",
            "id": i64::MAX,
            "result": HostStreamReadResponse::new(data.clone(), Some(end.clone())),
        });
        let line = serde_json::to_string(&message).unwrap();
        assert!(
            line.len() < MAX_LINE_BYTES,
            "{} bytes exceed the {MAX_LINE_BYTES}-byte limit",
            line.len()
        );
    }
}
