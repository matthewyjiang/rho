//! The zstd codec of a compressed connection ([`crate::Compression::Zstd`]):
//! the daemon's encoder, which compresses each message it writes, flushed
//! so the client decodes it whole, and the client's decoder.

use std::io;

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use zstd::stream::raw::{CParameter, DParameter, Decoder, Encoder, InBuffer, Operation, OutBuffer};

use crate::{jsonrpc::CompressionContext, ZSTD_MAX_WINDOW_BYTES};

/// The compression level: zstd's default, which the study measured at
/// 2.5 ms of CPU per MB and 2.7 to 7.7 times smaller on recorded streams.
const LEVEL: i32 = 3;

/// [`ZSTD_MAX_WINDOW_BYTES`] as zstd's window log.
const WINDOW_LOG: u32 = ZSTD_MAX_WINDOW_BYTES.trailing_zeros();

/// How much room each step leaves for its output, at least.
const CHUNK: usize = 64 * 1024;

/// Compresses the messages a connection sends, each flushed whole.
pub(crate) struct ZstdEncoder {
    raw: Encoder<'static>,
    /// Whether a frame is open, which [`Self::end_frame`] ends.
    in_frame: bool,
}

impl ZstdEncoder {
    pub(crate) fn new() -> io::Result<Self> {
        let mut raw = Encoder::new(LEVEL)?;
        raw.set_parameter(CParameter::WindowLog(WINDOW_LOG))?;
        // The peer reads each message as it arrives, so a frame's size is
        // never known up front, and its header always names its window.
        raw.set_parameter(CParameter::ContentSizeFlag(false))?;
        raw.set_parameter(CParameter::ChecksumFlag(false))?;
        Ok(Self {
            raw,
            in_frame: false,
        })
    }

    /// `line`, one message, compressed in `context`: flushed so the peer
    /// decodes it without waiting for more, and when sealed, in a frame of
    /// its own.
    pub(crate) fn message(
        &mut self,
        line: &[u8],
        context: CompressionContext,
    ) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        match context {
            CompressionContext::Shared => self.write(line, &mut out)?,
            CompressionContext::Sealed => {
                self.end_frame(&mut out)?;
                self.write(line, &mut out)?;
                self.end_frame(&mut out)?;
            }
        }
        Ok(out)
    }

    /// Appends `bytes` to `out` compressed, flushed so the peer decodes
    /// them without waiting for more.
    fn write(&mut self, bytes: &[u8], out: &mut Vec<u8>) -> io::Result<()> {
        self.in_frame = true;
        let mut input = InBuffer::around(bytes);
        while input.pos() < bytes.len() {
            self.step(out, |raw, output| raw.run(&mut input, output))?;
        }
        while self.step(out, |raw, output| raw.flush(output))? > 0 {}
        Ok(())
    }

    /// Appends to `out` the end of the open frame, if any, so what is
    /// written next shares no compression context with what came before.
    fn end_frame(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        if !std::mem::take(&mut self.in_frame) {
            return Ok(());
        }
        while self.step(out, |raw, output| raw.finish(output, true))? > 0 {}
        Ok(())
    }

    /// Runs one step of `operation` into `out`'s spare room, at least
    /// [`CHUNK`], returning what it returns.
    fn step(
        &mut self,
        out: &mut Vec<u8>,
        operation: impl FnOnce(&mut Encoder<'static>, &mut OutBuffer<'_, Vec<u8>>) -> io::Result<usize>,
    ) -> io::Result<usize> {
        let start = out.len();
        out.reserve(CHUNK);
        let mut output = OutBuffer::around_pos(out, start);
        operation(&mut self.raw, &mut output)
    }
}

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

#[cfg(test)]
#[path = "zstd_codec_tests.rs"]
mod tests;
