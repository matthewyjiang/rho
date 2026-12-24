use pretty_assertions::assert_eq;
use tokio::io::{duplex, AsyncWriteExt};
use zstd::stream::raw::{CParameter, Encoder};

use super::*;
use crate::{
    jsonrpc::CompressionContext, zstd_encoder::ZstdEncoder, FrameError, MessageReader,
    MAX_LINE_BYTES,
};

/// What `decoder` makes of `stream`, fed in `piece`-byte pieces.
fn decoded(decoder: &mut ZstdDecoder, stream: &[u8], piece: usize) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    for chunk in stream.chunks(piece) {
        let mut taken = 0;
        while taken < chunk.len() {
            taken += decoder.decode(&chunk[taken..], &mut out)?;
        }
    }
    // What the decoder still holds once the input ran out.
    loop {
        let before = out.len();
        decoder.decode(&[], &mut out)?;
        if out.len() == before {
            return Ok(out);
        }
    }
}

// Covers: each message the encoder writes decodes whole as soon as its
// bytes arrive, however the stream is cut, including those an ended frame
// sealed off between them, so a client never waits on a later message to
// read an earlier one.
// Owner: protocol zstd codec.
#[test]
fn each_message_decodes_as_soon_as_it_arrives() {
    let messages: Vec<Vec<u8>> = (0..40)
        .map(|n| {
            format!(
                "{{\"n\":{n},\"text\":\"{}\"}}\n",
                "repeated text ".repeat(n)
            )
            .into_bytes()
        })
        .collect();
    let mut encoder = ZstdEncoder::new().unwrap();
    let mut stream = Vec::new();
    let mut ends = Vec::new();
    for (n, message) in messages.iter().enumerate() {
        // Every fifth message goes in a frame of its own.
        let context = if n % 5 == 0 {
            CompressionContext::Sealed
        } else {
            CompressionContext::Shared
        };
        stream.extend(encoder.message(message, context).unwrap());
        ends.push(stream.len());
    }

    for piece in [1, 7, 4096] {
        let mut decoder = ZstdDecoder::new().unwrap();
        let mut start = 0;
        let mut each = Vec::new();
        for end in &ends {
            each.push(decoded(&mut decoder, &stream[start..*end], piece).unwrap());
            start = *end;
        }
        assert_eq!(each, messages, "in pieces of {piece}");
    }
}

// Covers: a frame that declares a window past ZSTD_MAX_WINDOW_BYTES fails
// to decode instead of holding that much, so a daemon cannot make a client
// keep more than the protocol allows.
// Owner: protocol zstd codec.
#[test]
fn a_frame_with_a_larger_window_fails() {
    let mut raw = Encoder::new(/*level: zstd's default*/ 0).unwrap();
    raw.set_parameter(CParameter::WindowLog(WINDOW_LOG + 1))
        .unwrap();
    raw.set_parameter(CParameter::ContentSizeFlag(false))
        .unwrap();
    let mut stream = Vec::new();
    let line = b"{}\n".repeat(1000);
    let mut input = InBuffer::around(&line);
    stream.reserve(CHUNK);
    let mut output = OutBuffer::around(&mut stream);
    raw.run(&mut input, &mut output).unwrap();
    while raw.finish(&mut output, true).unwrap() > 0 {}

    let mut decoder = ZstdDecoder::new().unwrap();
    assert!(decoded(&mut decoder, &stream, 4096).is_err());
}

/// What a reader that switched to zstd reads from `stream`, arriving at
/// most `piece` bytes at a time.
async fn read_lines(stream: Vec<u8>, piece: usize) -> Result<Vec<Vec<u8>>, FrameError> {
    let (mut write, read) = duplex(piece);
    let sending = tokio::spawn(async move {
        // The reader may stop first, on a line it refuses.
        let _ = write.write_all(&stream).await;
    });
    let mut reader = MessageReader::new(read);
    reader.decompress().unwrap();
    let mut lines = Vec::new();
    let read = loop {
        match reader.read_line().await {
            Ok(Some(line)) => lines.push(line),
            Ok(None) => break Ok(lines),
            Err(error) => break Err(error),
        }
    };
    drop(reader);
    sending.await.unwrap();
    read
}

// Covers: a reader that switched to zstd returns each line whole however
// the stream arrives, a few bytes at a time or all at once, including a
// line that decodes to more than one step's room, a sealed frame, and a
// stream that ends inside a frame right after a whole line; and a line
// over MAX_LINE_BYTES once decoded fails, as a plain one does.
// Owner: protocol zstd codec.
#[tokio::test]
async fn a_decompressing_reader_returns_whole_lines() {
    let lines = vec![
        b"{\"first\":1}".to_vec(),
        b"x".repeat(4 * CHUNK),
        b"{\"sealed\":true}".to_vec(),
        b"{\"last\":3}".to_vec(),
    ];
    let mut encoder = ZstdEncoder::new().unwrap();
    let mut stream = Vec::new();
    for (n, line) in lines.iter().enumerate() {
        let context = if n == 2 {
            CompressionContext::Sealed
        } else {
            CompressionContext::Shared
        };
        stream.extend(
            encoder
                .message(&[line.as_slice(), b"\n"].concat(), context)
                .unwrap(),
        );
    }
    // The last frame is never ended: the stream stops inside it.
    for piece in [3, 64 * 1024] {
        assert_eq!(
            read_lines(stream.clone(), piece).await.unwrap(),
            lines,
            "pieces of {piece}"
        );
    }

    let mut encoder = ZstdEncoder::new().unwrap();
    let huge = [b"x".repeat(MAX_LINE_BYTES + 1), b"\n".to_vec()].concat();
    let stream = encoder.message(&huge, CompressionContext::Shared).unwrap();
    assert!(matches!(
        read_lines(stream, 64 * 1024).await,
        Err(FrameError::LineTooLong { .. })
    ));
}
