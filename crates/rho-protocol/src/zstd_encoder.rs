//! The daemon's zstd encoder ([`crate::Compression::Zstd`]), which
//! compresses each message it writes, flushed so the client decodes it
//! whole. Only a daemon encodes, so a browser build leaves it out.

use std::io;

use zstd::stream::raw::{CParameter, Encoder, InBuffer, Operation, OutBuffer};

use crate::{
    jsonrpc::CompressionContext,
    zstd_codec::{CHUNK, WINDOW_LOG},
};

/// The compression level: zstd's default, which the study measured at
/// 2.5 ms of CPU per MB and 2.7 to 7.7 times smaller on recorded streams.
pub(crate) const LEVEL: i32 = 3;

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
