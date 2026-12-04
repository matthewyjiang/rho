//! The zstd codec of a compressed connection ([`crate::Compression::Zstd`]):
//! the client's decoder, which a browser build has too, and what it shares
//! with the daemon's encoder (`zstd_encoder`).

use std::io;

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use zstd::stream::raw::{DParameter, Decoder, InBuffer, Operation, OutBuffer};

use crate::ZSTD_MAX_WINDOW_BYTES;

/// [`ZSTD_MAX_WINDOW_BYTES`] as zstd's window log.
pub(crate) const WINDOW_LOG: u32 = ZSTD_MAX_WINDOW_BYTES.trailing_zeros();

/// How much room each step leaves for its output, at least.
pub(crate) const CHUNK: usize = 64 * 1024;

/// Decodes what a compressed connection's daemon sends.
pub(crate) struct ZstdDecoder {
    raw: Decoder<'static>,
}

impl ZstdDecoder {
    pub(crate) fn new() -> io::Result<Self> {
        let mut raw = Decoder::new()?;
        // A frame whose window is larger fails, rather than holding more.
        raw.set_parameter(DParameter::WindowLogMax(WINDOW_LOG))?;
        Ok(Self { raw })
    }

    /// Decodes from `input` into `out`'s spare room, at least [`CHUNK`]:
    /// how many bytes of `input` it took.
    pub(crate) fn decode(&mut self, input: &[u8], out: &mut Vec<u8>) -> io::Result<usize> {
        let mut input = InBuffer::around(input);
        let start = out.len();
        out.reserve(CHUNK);
        let mut output = OutBuffer::around_pos(out, start);
        self.raw.run(&mut input, &mut output)?;
        Ok(input.pos())
    }
}

/// A reader's decoding of a compressed stream, which it reads as it would
/// a plain one: the decoder, and what it decoded that the reader did not
/// take yet.
pub(crate) struct Decoding {
    decoder: ZstdDecoder,
    decoded: Vec<u8>,
    /// Where in `decoded` what the reader did not take starts.
    start: usize,
}

impl Decoding {
    pub(crate) fn new() -> io::Result<Self> {
        Ok(Self {
            decoder: ZstdDecoder::new()?,
            decoded: Vec::new(),
            start: 0,
        })
    }

    /// [`AsyncBufReadExt::fill_buf`] of what `inner` holds compressed:
    /// decoded bytes the reader did not take, decoding more only once it
    /// took them all; empty at the end of `inner`.
    pub(crate) async fn fill_buf<R: AsyncRead + Unpin>(
        &mut self,
        inner: &mut BufReader<R>,
    ) -> io::Result<&[u8]> {
        while self.start == self.decoded.len() {
            self.decoded.clear();
            self.start = 0;
            // What the decoder held back for room comes before any wait.
            self.decoder.decode(&[], &mut self.decoded)?;
            if !self.decoded.is_empty() {
                break;
            }
            let available = inner.fill_buf().await?;
            if available.is_empty() {
                break;
            }
            let taken = self.decoder.decode(available, &mut self.decoded)?;
            inner.consume(taken);
        }
        Ok(&self.decoded[self.start..])
    }

    /// Marks `amount` decoded bytes taken.
    pub(crate) fn consume(&mut self, amount: usize) {
        self.start += amount;
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
#[path = "zstd_codec_tests.rs"]
mod tests;
