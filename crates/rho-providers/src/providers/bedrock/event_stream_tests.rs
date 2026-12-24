use pretty_assertions::assert_eq;

use super::*;

fn chunk(payload: &str) -> Vec<u8> {
    encode(
        &[(":message-type", "event"), (":event-type", "chunk")],
        payload.as_bytes(),
    )
}

#[test]
fn decodes_messages_split_anywhere() {
    let mut stream = chunk("one");
    stream.extend(chunk("two"));
    // Every split point, including inside the prelude and the checksum.
    for split in 0..=stream.len() {
        let mut decoder = Decoder::default();
        let mut payloads = Vec::new();
        for part in [&stream[..split], &stream[split..]] {
            decoder.push(part);
            while let Some(message) = decoder.next_message().unwrap() {
                assert_eq!(message.header(":event-type"), Some("chunk"));
                payloads.push(String::from_utf8(message.payload).unwrap());
            }
        }
        assert_eq!(
            (payloads, decoder.has_partial_message()),
            (vec!["one".to_owned(), "two".to_owned()], false),
            "split at {split}"
        );
    }
}

#[test]
fn refuses_corrupt_frames() {
    let message = chunk("payload");
    let mut prelude = message.clone();
    prelude[9] ^= 1;
    let mut body = message.clone();
    let last = body.len() - 5;
    body[last] ^= 1;
    let mut length = message.clone();
    length[..4].copy_from_slice(&(u32::MAX).to_be_bytes());
    let prelude_crc = crc32(&length[..8]);
    length[8..12].copy_from_slice(&prelude_crc.to_be_bytes());
    for (name, bytes) in [
        ("prelude checksum", prelude),
        ("message checksum", body),
        ("length", length),
    ] {
        let mut decoder = Decoder::default();
        decoder.push(&bytes);
        assert!(decoder.next_message().is_err(), "{name}");
    }
}

#[test]
fn keeps_string_headers_and_skips_the_others_by_size() {
    let mut headers = Vec::new();
    for (name, kind, value) in [
        ("flag", 0u8, vec![]),
        ("count", 4, vec![0, 0, 0, 7]),
        ("blob", 6, vec![0, 2, 9, 9]),
        (":message-type", 7, vec![0, 5, b'e', b'v', b'e', b'n', b't']),
        ("id", 9, vec![1; 16]),
    ] {
        headers.push(name.len() as u8);
        headers.extend_from_slice(name.as_bytes());
        headers.push(kind);
        headers.extend(value);
    }
    assert_eq!(
        parse_headers(&headers).unwrap(),
        vec![(":message-type".to_owned(), "event".to_owned())]
    );
    assert!(parse_headers(&headers[..headers.len() - 1]).is_err());
}
