//! Request-local line window for large UTF-8 reads.
//!
//! The scan walks the file once in 256 KiB chunks and keeps only the selected
//! window. Reads still finish the file so the footer can report `of {total}`.

use std::{borrow::Cow, path::Path};

use tokio::io::AsyncReadExt;

use super::{
    line_split::{decode_content_line, LineSplit},
    TextWindow,
};

use crate::document::MAX_DOCUMENT_INPUT_BYTES;
use crate::{
    seen_files::{FileVersion, SeenFiles},
    tool::ToolError,
};

/// Failures while scanning a UTF-8 window.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ScanError {
    InvalidUtf8,
    Message(String),
}

impl From<String> for ScanError {
    fn from(message: String) -> Self {
        Self::Message(message)
    }
}

impl ScanError {
    fn into_tool_error(self, path: &Path) -> ToolError {
        match self {
            Self::InvalidUtf8 => ToolError::Message(format!(
                "could not read '{}' as UTF-8 text: invalid utf-8 sequence",
                path.display()
            )),
            Self::Message(message) => ToolError::Message(message),
        }
    }
}

/// Chunk size used for the sequential scan.
pub(crate) const CHUNK_SIZE: usize = 256 * 1024;

struct Utf8Check {
    pending: Vec<u8>,
}

impl Utf8Check {
    fn new() -> Self {
        Self {
            pending: Vec::new(),
        }
    }

    fn push(&mut self, chunk: &[u8]) -> Result<(), ()> {
        if self.pending.is_empty() {
            return self.take(chunk);
        }
        let needed = match self.pending.first().copied() {
            Some(first) => utf8_width(first).saturating_sub(self.pending.len()),
            None => 0,
        };
        if needed == 0 {
            return Err(());
        }
        let take = needed.min(chunk.len());
        self.pending.extend_from_slice(&chunk[..take]);
        if self.pending.len() < utf8_width(self.pending[0]) {
            return Ok(());
        }
        std::str::from_utf8(&self.pending).map_err(|_| ())?;
        self.pending.clear();
        self.take(&chunk[take..])
    }

    fn take(&mut self, bytes: &[u8]) -> Result<(), ()> {
        match std::str::from_utf8(bytes) {
            Ok(_) => Ok(()),
            Err(error) if error.error_len().is_none() => {
                let rest = &bytes[error.valid_up_to()..];
                if rest.len() > 3 {
                    return Err(());
                }
                self.pending.extend_from_slice(rest);
                Ok(())
            }
            Err(_) => Err(()),
        }
    }

    fn finish(&self) -> Result<(), ()> {
        if self.pending.is_empty() {
            Ok(())
        } else {
            Err(())
        }
    }
}

fn utf8_width(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first & 0xE0 == 0xC0 {
        2
    } else if first & 0xF0 == 0xE0 {
        3
    } else if first & 0xF8 == 0xF0 {
        4
    } else {
        0
    }
}

fn decode_line(bytes: &[u8]) -> Result<String, String> {
    decode_content_line(bytes)
        .map(str::to_string)
        .map_err(|()| "invalid utf-8 sequence".into())
}

pub(crate) fn validate_window(
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<(usize, Option<usize>), String> {
    if offset == Some(0) {
        return Err("offset must be greater than 0".into());
    }
    if limit == Some(0) {
        return Err("limit must be greater than 0".into());
    }
    Ok((offset.unwrap_or(1), limit))
}

struct WindowScan {
    split: LineSplit,
    utf8: Utf8Check,
    start: usize,
    want: Option<usize>,
    selected: Vec<Cow<'static, str>>,
}

impl WindowScan {
    fn new(start: usize, limit: Option<usize>) -> Self {
        Self {
            split: LineSplit::new(),
            utf8: Utf8Check::new(),
            start,
            want: limit,
            selected: Vec::new(),
        }
    }

    fn push(&mut self, chunk: &[u8]) -> Result<(), ScanError> {
        self.utf8.push(chunk).map_err(|()| ScanError::InvalidUtf8)?;
        let start = self.start;
        let want = self.want;
        let selected = &mut self.selected;
        self.split.push(chunk, |line_number, line| {
            if in_window(line_number, start, want, selected.len()) {
                selected.push(Cow::Owned(decode_line(line)?));
            }
            Ok(())
        })
    }

    fn finish(self) -> Result<TextWindow<'static>, ScanError> {
        self.utf8.finish().map_err(|()| ScanError::InvalidUtf8)?;
        let mut selected = self.selected;
        let start = self.start;
        let want = self.want;
        let total = self.split.finish(|line_number, line| {
            if in_window(line_number, start, want, selected.len()) {
                selected.push(Cow::Owned(decode_line(line)?));
            }
            Ok::<(), ScanError>(())
        })?;
        Ok(TextWindow::new(start, selected, total)?)
    }
}

fn in_window(line_number: usize, start: usize, want: Option<usize>, selected: usize) -> bool {
    line_number >= start
        && match want {
            Some(limit) => selected < limit,
            None => true,
        }
}

/// In-memory chunked scan, compared against the split view in tests.
#[cfg(test)]
pub(crate) fn scan_window_bytes(
    bytes: &[u8],
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<TextWindow<'static>, ScanError> {
    let (start, limit) = validate_window(offset, limit)?;
    let mut scan = WindowScan::new(start, limit);
    for chunk in bytes.chunks(CHUNK_SIZE) {
        scan.push(chunk)?;
    }
    scan.finish()
}

/// Paginate a large on-disk UTF-8 file without retaining every prefix. `seen`
/// records the whole file, also when it turns out not to be UTF-8 text, but
/// not when the window is past its end: another read can show it.
pub(crate) async fn read_text_window(
    path: &Path,
    source_len: u64,
    offset: Option<usize>,
    limit: Option<usize>,
    seen: &SeenFiles,
) -> Result<TextWindow<'static>, ToolError> {
    let (start, limit) = validate_window(offset, limit).map_err(ToolError::Message)?;
    if source_len > MAX_DOCUMENT_INPUT_BYTES as u64 {
        return Err(ToolError::Message(format!(
            "document '{}' is {source_len} bytes; the input limit is {MAX_DOCUMENT_INPUT_BYTES} bytes",
            path.display()
        )));
    }
    let mut file = tokio::fs::File::open(path).await?;
    let mut scan = Ok(WindowScan::new(start, limit));
    let mut version = FileVersion::EMPTY;
    let mut total = 0_usize;
    let mut buf = vec![0_u8; CHUNK_SIZE];
    loop {
        let read = file.read(&mut buf).await?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(read);
        if total > MAX_DOCUMENT_INPUT_BYTES {
            return Err(ToolError::Message(format!(
                "document '{}' is larger than the {MAX_DOCUMENT_INPUT_BYTES} byte input limit",
                path.display()
            )));
        }
        version.push(&buf[..read]);
        scan = scan.and_then(|mut scan| scan.push(&buf[..read]).map(|()| scan));
    }
    let window = scan.and_then(WindowScan::finish);
    match &window {
        Ok(_) | Err(ScanError::InvalidUtf8) => seen.saw(path, version),
        Err(ScanError::Message(_)) => {}
    }
    window.map_err(|error| error.into_tool_error(path))
}
