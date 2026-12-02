use super::jpeg_size;
use base64::Engine;
use pretty_assertions::assert_eq;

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
