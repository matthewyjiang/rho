//! The binary event-stream framing `InvokeModelWithResponseStream` answers
//! with.
//!
//! Each message is a 12-byte prelude (total length, headers length, and a
//! CRC32 of those eight bytes), the headers, the payload, and a CRC32 of
//! everything before it. Only string headers are kept; the others are
//! skipped by their declared size.

use crate::model::ModelError;

const PRELUDE_LEN: usize = 12;
const MIN_MESSAGE_LEN: usize = PRELUDE_LEN + 4;
/// Bedrock chunks are small; this only bounds a corrupt length field.
const MAX_MESSAGE_LEN: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Message {
    headers: Vec<(String, String)>,
    pub(super) payload: Vec<u8>,
}

impl Message {
    pub(super) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// Buffers response bytes and yields whole messages.
#[derive(Default)]
pub(super) struct Decoder {
    buffer: Vec<u8>,
}

impl Decoder {
    pub(super) fn push(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    /// The next complete message, or `None` until more bytes arrive.
    pub(super) fn next_message(&mut self) -> Result<Option<Message>, ModelError> {
        if self.buffer.len() < PRELUDE_LEN {
            return Ok(None);
        }
        let total = read_u32(&self.buffer, 0) as usize;
        let headers_len = read_u32(&self.buffer, 4) as usize;
        if crc32(&self.buffer[..8]) != read_u32(&self.buffer, 8) {
            return Err(invalid("prelude checksum mismatch"));
        }
        if !(MIN_MESSAGE_LEN..=MAX_MESSAGE_LEN).contains(&total)
            || headers_len > total - MIN_MESSAGE_LEN
        {
            return Err(invalid("message length out of range"));
        }
        if self.buffer.len() < total {
            return Ok(None);
        }
        let frame: Vec<u8> = self.buffer.drain(..total).collect();
        if crc32(&frame[..total - 4]) != read_u32(&frame, total - 4) {
            return Err(invalid("message checksum mismatch"));
        }
        let headers = parse_headers(&frame[PRELUDE_LEN..PRELUDE_LEN + headers_len])?;
        let payload = frame[PRELUDE_LEN + headers_len..total - 4].to_vec();
        Ok(Some(Message { headers, payload }))
    }

    /// True when bytes of an unfinished message remain.
    pub(super) fn has_partial_message(&self) -> bool {
        !self.buffer.is_empty()
    }
}

fn parse_headers(mut bytes: &[u8]) -> Result<Vec<(String, String)>, ModelError> {
    let mut headers = Vec::new();
    while !bytes.is_empty() {
        let name_len = usize::from(bytes[0]);
        let name = take(&mut bytes, 1 + name_len)?;
        let name = String::from_utf8_lossy(&name[1..]).into_owned();
        let kind = take(&mut bytes, 1)?[0];
        let size = match kind {
            // true, false
            0 | 1 => 0,
            // byte, short, int, long, timestamp, uuid
            2 => 1,
            3 => 2,
            4 => 4,
            5 | 8 => 8,
            9 => 16,
            // byte array, string: a two-byte length first
            6 | 7 => {
                let len = take(&mut bytes, 2)?;
                usize::from(u16::from_be_bytes([len[0], len[1]]))
            }
            _ => return Err(invalid("unknown header type")),
        };
        let value = take(&mut bytes, size)?;
        if kind == 7 {
            headers.push((name, String::from_utf8_lossy(value).into_owned()));
        }
    }
    Ok(headers)
}

fn take<'a>(bytes: &mut &'a [u8], len: usize) -> Result<&'a [u8], ModelError> {
    if bytes.len() < len {
        return Err(invalid("header runs past its message"));
    }
    let (head, rest) = bytes.split_at(len);
    *bytes = rest;
    Ok(head)
}

fn read_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    crc.sum()
}

fn invalid(problem: &str) -> ModelError {
    ModelError::InvalidResponse(format!("Bedrock event stream: {problem}"))
}

/// Encodes one message, for tests that serve a stream.
#[cfg(test)]
pub(super) fn encode(headers: &[(&str, &str)], payload: &[u8]) -> Vec<u8> {
    let mut header_bytes = Vec::new();
    for (name, value) in headers {
        header_bytes.push(name.len() as u8);
        header_bytes.extend_from_slice(name.as_bytes());
        header_bytes.push(7);
        header_bytes.extend_from_slice(&(value.len() as u16).to_be_bytes());
        header_bytes.extend_from_slice(value.as_bytes());
    }
    let total = (MIN_MESSAGE_LEN + header_bytes.len() + payload.len()) as u32;
    let mut message = Vec::new();
    message.extend_from_slice(&total.to_be_bytes());
    message.extend_from_slice(&(header_bytes.len() as u32).to_be_bytes());
    let prelude_crc = crc32(&message);
    message.extend_from_slice(&prelude_crc.to_be_bytes());
    message.extend_from_slice(&header_bytes);
    message.extend_from_slice(payload);
    let message_crc = crc32(&message);
    message.extend_from_slice(&message_crc.to_be_bytes());
    message
}

#[cfg(test)]
#[path = "event_stream_tests.rs"]
mod tests;
