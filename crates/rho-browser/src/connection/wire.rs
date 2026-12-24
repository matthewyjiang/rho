//! The pipe's two threads. CDP over a pipe is NUL-delimited JSON. Reading
//! and writing use blocking threads so the same code serves Unix fds and
//! Windows anonymous pipes, which Tokio cannot poll.

use super::shared::{Incoming, Reply, Shared};
use super::{json, Event};
use crate::cdp::SessionId;
use crate::CloseReason;
use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::Value;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::sync::{mpsc, Arc};

/// Every message the browser sends: a response has an `id`, an event a
/// `method`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMessage {
    id: Option<u64>,
    /// Kept as text: a large page's answer, such as its accessibility tree,
    /// takes several times its size as a [`Value`].
    result: Option<Box<RawValue>>,
    error: Option<RawError>,
    method: Option<String>,
    #[serde(default)]
    params: Value,
    session_id: Option<SessionId>,
}

#[derive(Deserialize)]
struct RawError {
    code: i64,
    message: String,
}

/// Takes the frame, so that its bytes are freed before a caller decodes the
/// result.
fn parse(frame: Vec<u8>) -> Result<Incoming, String> {
    let raw: RawMessage = json::decode(&frame).map_err(|error| error.to_string())?;
    match (raw.id, raw.method) {
        (Some(id), _) => {
            let reply = match (raw.error, raw.result) {
                (Some(RawError { code, message }), _) => Reply::Error { code, message },
                (None, Some(result)) => Reply::Result(result),
                (None, None) => return Err(format!("response {id} has neither result nor error")),
            };
            Ok(Incoming::Response { id, reply })
        }
        (None, Some(method)) => Ok(Incoming::Event(Event {
            method,
            params: raw.params,
            session: raw.session_id,
        })),
        (None, None) => Err("a message with neither id nor method".to_owned()),
    }
}

/// Reads frames until the pipe ends, then reports why.
pub(super) fn read_loop(reader: impl Read, shared: Arc<Shared>) {
    let mut reader = BufReader::new(reader);
    let reason = loop {
        let mut frame = Vec::new();
        match reader.read_until(0, &mut frame) {
            Ok(0) => break CloseReason::PipeClosed,
            Ok(_) => {
                if frame.pop() != Some(0) {
                    // The pipe ended in the middle of a message.
                    break CloseReason::PipeClosed;
                }
                match parse(frame) {
                    Ok(message) => shared.dispatch(message),
                    Err(detail) => break CloseReason::Malformed(detail.into()),
                }
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => break CloseReason::Io(error.to_string().into()),
        }
    };
    shared.pipe_ended(reason);
}

/// Writes frames until every [`Connection`](super::Connection) is dropped.
/// Dropping the writer then closes the pipe, and the browser exits.
pub(super) fn write_loop(
    mut writer: impl Write,
    frames: mpsc::Receiver<Vec<u8>>,
    shared: Arc<Shared>,
) {
    for frame in frames {
        if let Err(error) = writer.write_all(&frame).and_then(|()| writer.flush()) {
            shared.pipe_ended(CloseReason::Io(error.to_string().into()));
            return;
        }
    }
}
