use super::*;

// Covers: an oversized worker frame must fail before allocating or deserializing its body.
// Owner: supervised planner IPC framing.
#[test]
fn planner_frame_rejects_zero_and_oversized_lengths() {
    for requested in [0, PLANNER_REQUEST_FRAME_BYTES + 1] {
        let error = read_frame_sync(
            std::io::Cursor::new(requested.to_be_bytes()),
            PLANNER_REQUEST_FRAME_BYTES,
        )
        .unwrap_err();
        assert!(error.downcast_ref::<WorkflowError>().is_some());
    }
}
