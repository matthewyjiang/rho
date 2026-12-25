use super::{jpeg_size, Fit, Order, Screencast, NO_ACTIVE_PAGE};
use crate::cdp::TargetId;
use crate::{CdpError, Connection};
use base64::Engine;
use pretty_assertions::assert_eq;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};

/// `segments` after a JPEG's start-of-image marker, base64-encoded.
fn jpeg(segments: &[&[u8]]) -> String {
    let mut bytes = vec![0xFF, 0xD8];
    for segment in segments {
        bytes.extend_from_slice(segment);
    }
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// A segment with `marker` and `body`, its length counting itself.
fn segment(marker: u8, body: &[u8]) -> Vec<u8> {
    let length = u16::try_from(body.len() + 2).unwrap().to_be_bytes();
    [&[0xFF, marker], &length[..], body].concat()
}

// Covers: a frame's size is the one its JPEG states in its start-of-frame
// segment, found past the segments before it, baseline or progressive; an
// image that states none, or is no JPEG, has no size. A wrong size would
// draw the frame stretched, or map a person's clicks to the wrong place.
// Owner: screencast frame decoding
#[test]
fn a_frames_size_is_the_one_its_jpeg_states() {
    let app0 = segment(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    let quantization = segment(0xDB, &[0; 65]);
    // Precision 8, height 500, width 800, then components.
    let baseline = segment(0xC0, &[8, 0x01, 0xF4, 0x03, 0x20, 3]);
    let progressive = segment(0xC2, &[8, 0x00, 0xFA, 0x01, 0x90, 3]);
    let cases = [
        (
            "baseline, after app and table segments",
            jpeg(&[&app0, &quantization, &baseline]),
            Some((800, 500)),
        ),
        (
            "progressive",
            jpeg(&[&app0, &progressive]),
            Some((400, 250)),
        ),
        ("no start of frame", jpeg(&[&app0, &quantization]), None),
        (
            "a segment longer than the image",
            jpeg(&[&[0xFF, 0xE0, 0xFF, 0xFF, 0]]),
            None,
        ),
        (
            "not a JPEG",
            base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\n"),
            None,
        ),
        ("not base64", "%%%".to_owned(), None),
    ];
    for (case, image, expected) in cases {
        assert_eq!(jpeg_size(&image), expected, "{case}");
    }
}

// Covers: a frame that comes after one drawn later is skipped, and the frames
// of a browser that does not say when it drew them never are. Without it a
// page that came to rest is left showing the picture before its last, or an
// older browser's view freezes.
// Owner: screencast frame order
#[test]
fn a_frame_drawn_before_the_last_one_is_skipped() {
    let cases = [
        (
            "swapped",
            vec![Some(1.0), Some(3.0), Some(2.0), Some(4.0)],
            vec![true, true, false, true],
        ),
        (
            "two late, then the same time again",
            vec![Some(3.0), Some(1.0), Some(2.0), Some(3.0)],
            vec![true, false, false, true],
        ),
        (
            "a frame without a time keeps the newest",
            vec![Some(3.0), None, Some(2.0)],
            vec![true, true, false],
        ),
        ("no times", vec![None, None], vec![true, true]),
    ];
    for (case, drawn, expected) in cases {
        let mut order = Order::default();
        let taken: Vec<_> = drawn.into_iter().map(|at| order.take(at)).collect();
        assert_eq!(taken, expected, "{case}");
    }
}

/// Starts a screencast of a browser that refuses its first `refusals` starts
/// with `message`, and returns the error, how many starts the browser got, and
/// whether the session was detached.
async fn start_refused(refusals: usize, message: &'static str) -> (Option<CdpError>, usize, bool) {
    let (requests, to_browser) = std::io::pipe().unwrap();
    let (from_browser, mut replies) = std::io::pipe().unwrap();
    let connection = Connection::spawn(from_browser, to_browser).unwrap();
    let browser = std::thread::spawn(move || {
        let (mut starts, mut detached) = (0, false);
        // Ends as the connection closes its pipe.
        for frame in BufReader::new(requests).split(0) {
            let request: Value = serde_json::from_slice(&frame.unwrap()).unwrap();
            let id = &request["id"];
            let mut send = |message: Value| {
                replies
                    .write_all(format!("{message}\0").as_bytes())
                    .unwrap();
            };
            match request["method"].as_str().unwrap() {
                "Target.attachToTarget" => {
                    send(json!({
                        "method": "Target.attachedToTarget",
                        "params": {
                            "sessionId": "S1",
                            "targetInfo": { "targetId": "T1", "type": "page", "title": "", "url": "" },
                            "waitingForDebugger": false,
                        },
                    }));
                    send(json!({ "id": id, "result": { "sessionId": "S1" } }));
                }
                "Page.startScreencast" => {
                    starts += 1;
                    send(if starts <= refusals {
                        json!({ "id": id, "sessionId": "S1", "error": { "code": -32000, "message": message } })
                    } else {
                        json!({ "id": id, "sessionId": "S1", "result": {} })
                    });
                }
                "Target.detachFromTarget" => {
                    detached = true;
                    send(json!({ "id": id, "result": {} }));
                }
                other => panic!("unexpected {other}"),
            }
        }
        (starts, detached)
    });
    let fit = Fit {
        max_width: 640,
        max_height: 400,
    };
    let started = Screencast::start(&connection, &TargetId::from("T1"), fit, 60).await;
    let error = started.err();
    drop(connection);
    let (starts, detached) = browser.join().unwrap();
    (error, starts, detached)
}

// Covers: a screencast refused because the browser is swapping the tab's page
// starts once the page is there, any other refusal fails it at once, and a
// swap that never ends fails it in the end; what failed leaves no session.
// Otherwise a watch fails that would have worked a moment later, or a client
// waits without end.
// Owner: screencast start
#[tokio::test(start_paused = true)]
async fn only_a_page_being_swapped_in_is_waited_for() {
    let (error, starts, detached) = start_refused(3, NO_ACTIVE_PAGE).await;
    assert_eq!((error, starts, detached), (None, 4, false));

    let (error, starts, detached) = start_refused(3, "Internal error").await;
    let refused = CdpError::Protocol {
        method: "Page.startScreencast".to_owned(),
        code: -32000,
        message: "Internal error".to_owned(),
    };
    assert_eq!((error, starts, detached), (Some(refused), 1, true));

    // Far more refusals than the limit has room for, yet not endless, so that
    // a lost limit fails the test instead of hanging it.
    let (error, _, detached) = start_refused(10_000, NO_ACTIVE_PAGE).await;
    assert!(
        matches!(error, Some(CdpError::Protocol { .. })),
        "{error:?}"
    );
    assert!(detached);
}
