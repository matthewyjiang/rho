//! Shared `\n` splitting for window reads and grep.
//!
//! Content visits match [`super::iter_content_lines`]: a trailing newline does
//! not invent a blank line, and a trailing `\r` is stripped.

use std::{io::Read, ops::ControlFlow};

/// Streaming split of `\n` segments.
pub(super) struct LineSplit {
    pending: Vec<u8>,
    /// Next 1-based content line number.
    line_number: usize,
    pub(super) bytes: usize,
}

impl LineSplit {
    pub(super) fn new() -> Self {
        Self {
            pending: Vec::new(),
            line_number: 1,
            bytes: 0,
        }
    }

    /// Feed a chunk that may contain several `\n`-terminated segments.
    pub(super) fn push<E>(
        &mut self,
        chunk: &[u8],
        mut visit: impl FnMut(usize, &[u8]) -> Result<(), E>,
    ) -> Result<(), E> {
        self.bytes = self.bytes.saturating_add(chunk.len());
        let mut rest = chunk;
        if !self.pending.is_empty() {
            match rest.iter().position(|&byte| byte == b'\n') {
                Some(index) => {
                    self.pending.extend_from_slice(&rest[..index]);
                    self.finish_content_line(&mut visit)?;
                    rest = &rest[index + 1..];
                }
                None => {
                    self.pending.extend_from_slice(rest);
                    return Ok(());
                }
            }
        }
        while let Some(index) = rest.iter().position(|&byte| byte == b'\n') {
            self.consume_line(&rest[..index], &mut visit)?;
            rest = &rest[index + 1..];
        }
        if !rest.is_empty() {
            self.pending.extend_from_slice(rest);
        }
        Ok(())
    }

    /// Visits the unterminated last line, if any, and returns the content
    /// line count. An empty `pending` means an empty file or a trailing
    /// newline, neither of which adds a line.
    pub(super) fn finish<E>(
        mut self,
        mut visit: impl FnMut(usize, &[u8]) -> Result<(), E>,
    ) -> Result<usize, E> {
        if !self.pending.is_empty() {
            self.finish_content_line(&mut visit)?;
        }
        Ok(self.content_lines())
    }

    pub(super) fn content_lines(&self) -> usize {
        if self.bytes == 0 {
            0
        } else {
            self.line_number.saturating_sub(1)
        }
    }

    fn finish_content_line<E>(
        &mut self,
        visit: &mut impl FnMut(usize, &[u8]) -> Result<(), E>,
    ) -> Result<(), E> {
        let pending = std::mem::take(&mut self.pending);
        self.consume_line(&pending, visit)
    }

    fn consume_line<E>(
        &mut self,
        line: &[u8],
        visit: &mut impl FnMut(usize, &[u8]) -> Result<(), E>,
    ) -> Result<(), E> {
        visit(self.line_number, line)?;
        self.line_number = self.line_number.saturating_add(1);
        Ok(())
    }
}

pub(super) fn decode_content_line(bytes: &[u8]) -> Result<&str, ()> {
    let line = std::str::from_utf8(bytes).map_err(|_| ())?;
    Ok(line.strip_suffix('\r').unwrap_or(line))
}

/// Streaming content-line visit matching [`super::iter_content_lines`].
///
/// BOM-marked UTF-16 is decoded before looking for binary data. Otherwise
/// returns an error when `max_bytes` is exceeded, a NUL appears in the first
/// `sniff_bytes`, or a visited line is not UTF-8 text. `visit` may stop the
/// scan early with [`ControlFlow::Break`].
pub(crate) fn read_searchable_lines(
    mut reader: impl Read,
    max_bytes: u64,
    sniff_bytes: usize,
    mut visit: impl FnMut(usize, &str) -> ControlFlow<()>,
) -> std::io::Result<()> {
    let mut split = LineSplit::new();
    let mut buf = [0_u8; 64 * 1024];
    let mut sniff_remaining = sniff_bytes;
    let mut visiting = true;
    let mut bytes = 0_u64;
    loop {
        let mut n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let decoded;
        let chunk = if bytes == 0 {
            while n < 3 {
                let more = reader.read(&mut buf[n..])?;
                if more == 0 {
                    break;
                }
                n += more;
            }
            match &buf[..n] {
                first @ ([0xff, 0xfe, ..] | [0xfe, 0xff, ..]) => {
                    decoded = read_utf16(first, &mut reader, max_bytes)?;
                    decoded.as_bytes()
                }
                [0xef, 0xbb, 0xbf, rest @ ..] => rest,
                other => other,
            }
        } else {
            &buf[..n]
        };
        if sniff_remaining > 0 {
            let sniff = &chunk[..sniff_remaining.min(chunk.len())];
            if sniff.contains(&0) {
                return Err(std::io::Error::other("binary data"));
            }
            sniff_remaining = sniff_remaining.saturating_sub(sniff.len());
        }
        bytes += n as u64;
        if bytes > max_bytes {
            return Err(std::io::Error::other(format!(
                "read {bytes} bytes, over the {max_bytes}-byte limit"
            )));
        }
        split
            .push(chunk, |line_number, line| {
                if visiting {
                    let decoded = decode_content_line(line)?;
                    if visit(line_number, decoded).is_break() {
                        visiting = false;
                    }
                }
                Ok::<(), ()>(())
            })
            .map_err(|()| std::io::Error::other("invalid UTF-8"))?;
        if !visiting {
            return Ok(());
        }
    }
    split
        .finish(|line_number, line| {
            if visiting {
                let decoded = decode_content_line(line)?;
                if visit(line_number, decoded).is_break() {
                    visiting = false;
                }
            }
            Ok::<(), ()>(())
        })
        .map_err(|()| std::io::Error::other("invalid UTF-8"))?;
    Ok(())
}

fn read_utf16(first: &[u8], reader: impl Read, max_bytes: u64) -> std::io::Result<String> {
    let mut bytes = first.to_vec();
    reader
        .take((max_bytes + 1).saturating_sub(bytes.len() as u64))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(std::io::Error::other(format!(
            "read {} bytes, over the {max_bytes}-byte limit",
            bytes.len()
        )));
    }
    if !bytes.len().is_multiple_of(2) {
        return Err(std::io::Error::other("incomplete UTF-16 code unit"));
    }
    let decode = if first[0] == 0xff {
        u16::from_le_bytes
    } else {
        u16::from_be_bytes
    };
    char::decode_utf16(bytes[2..].as_chunks::<2>().0.iter().copied().map(decode))
        .collect::<Result<String, _>>()
        .map_err(std::io::Error::other)
}
