//! A connection's host streams: the byte streams its host calls open,
//! which the connection itself reads out to its client
//! (`rho/host/stream/read`) and closes (`rho/host/stream/close`, or when the
//! connection ends). A service only writes them, through the
//! [`HostStreamWriter`] that [`crate::Caller::open_stream`] or
//! [`crate::Caller::open_stream_paced`] hands it.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use base64::Engine as _;
use tokio::sync::{mpsc, watch, Notify, Semaphore, TryAcquireError};

use crate::methods::{
    HostStreamEnd, HostStreamId, HostStreamLimit, HostStreamReadParams, HostStreamReadResponse,
    HOST_STREAM_LIMIT, HOST_STREAM_READS_WAITING, HOST_STREAM_READ_MAX_BYTES,
};
use crate::{ErrorCode, RpcError};

/// How many bytes of a stream the daemon holds that no read took yet;
/// beyond them a write waits. A read answers at most what is held, so one
/// read per round trip carries up to this: it must cover the link's
/// bandwidth-delay product for a stream to fill the link.
//
// rho-ui's study of slow links measured none above 400 KB: in-flight LEO
// wifi (64 Mbit/s down, 50 ms round trip) holds 400 KB in flight, and GEO
// (2 Mbit/s, 760 ms) 190 KB. 1 MiB covers the first 2.6 times, and a
// connection's HOST_STREAM_LIMIT streams hold at most 64 MiB.
const BUFFER_BYTES: usize = 1 << 20;

/// How many bytes of an [`StreamPacing::Interactive`] stream the daemon
/// holds that no read took yet. A person interrupting a program that
/// floods its terminal waits for these to cross the link before the
/// prompt comes back.
//
// Plane wifi carries 0.2 to 0.6 Mbit/s, 25 to 75 KB/s (rho-ui's slow-link
// study), so 64 KiB drain in 0.9 to 2.6 s; 1 MiB would take 14 to 42 s. One
// read per round trip carries at most this, which caps a flood at 1.3 MB/s
// on LEO wifi (50 ms) and 86 KB/s on GEO (760 ms): a terminal draws no
// faster than a person reads, and a plane's link is the slower anyway.
const INTERACTIVE_BUFFER_BYTES: usize = 64 * 1024;

/// How long a read of an [`StreamPacing::Interactive`] stream that waited
/// for its first bytes waits for more, so one burst of output goes in one
/// answer rather than its first piece alone and the rest a round trip
/// later.
//
// Under a pseudo-terminal, read 8 KiB at a time, every burst of `ls -la
// /usr/bin` (206 KB), `cat` of 200 KB and `git log` came within 2.7 ms of
// its first read, and vim, less, htop and `cargo --version` within 0.2 ms
// (5 runs each). A burst a program pauses inside, as `git status` (37 ms)
// or a zsh prompt (31 ms), still goes in two answers.
const INTERACTIVE_LINGER: Duration = Duration::from_millis(5);

/// How a host stream paces what it carries, chosen as it opens
/// ([`crate::Caller::open_stream_paced`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StreamPacing {
    /// What a client reads as fast as its link carries it, as a file: the
    /// daemon holds up to 1 MiB unread, and a read answers as soon as there
    /// are bytes.
    Bulk,
    /// What a person watches as it comes, as a terminal: the daemon holds
    /// up to 64 KiB unread, so an interrupted flood stops soon, and a read
    /// that waited for bytes waits 5 ms more for the rest of their burst.
    Interactive,
}

impl StreamPacing {
    /// How many bytes no read took yet the stream holds before a write
    /// waits.
    fn buffer_bytes(self) -> usize {
        match self {
            Self::Bulk => BUFFER_BYTES,
            Self::Interactive => INTERACTIVE_BUFFER_BYTES,
        }
    }

    /// How long a read that waited for bytes waits for more.
    fn linger(self) -> Duration {
        match self {
            Self::Bulk => Duration::ZERO,
            Self::Interactive => INTERACTIVE_LINGER,
        }
    }
}

/// What a writer hands a stream.
enum Piece {
    /// At most the stream's buffer ([`StreamPacing`]), each byte holding
    /// one of the stream's permits until a read takes it.
    Bytes(Vec<u8>),
    End(HostStreamEnd),
}

/// One connection's open streams.
#[derive(Clone, Default)]
pub(crate) struct HostStreams(Arc<Mutex<Table>>);

/// Shows how many streams are open.
impl std::fmt::Debug for HostStreams {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HostStreams")
            .field("open", &self.table().open.len())
            .finish_non_exhaustive()
    }
}

struct Table {
    /// The number the next stream takes.
    next: u64,
    open: HashMap<HostStreamId, Slot>,
    /// Set once the connection stopped reading: it opens no more streams,
    /// and [`HostStreams::left`] resolves.
    left: watch::Sender<bool>,
}

impl Default for Table {
    fn default() -> Self {
        Self {
            next: 0,
            open: HashMap::new(),
            left: watch::Sender::new(false),
        }
    }
}

/// One open stream, as the connection holds it.
struct Slot {
    /// `None` while a read has it.
    reader: Option<Reader>,
    /// Tells a waiting read the stream closed.
    closed: Arc<Notify>,
    /// How many [queued](HostStreamReadParams::queue) reads wait for the
    /// reader.
    queued: u32,
    /// Tells the queued reads the reader came back, or the stream closed.
    returned: Arc<Notify>,
}

impl Slot {
    fn new(reader: Reader) -> Self {
        Self {
            reader: Some(reader),
            closed: Arc::default(),
            queued: 0,
            returned: Arc::default(),
        }
    }
}

type ReplayRead = dyn Fn(u64, usize) -> Option<(u64, Vec<u8>, Option<HostStreamEnd>)> + Send + Sync;

pub(crate) struct Replay {
    pub changed: Arc<Notify>,
    pub read: Box<ReplayRead>,
    pub consumed: Option<tokio::sync::oneshot::Sender<()>>,
}

/// What reads take from: the writer's pieces, the bytes of those a read
/// did not take whole, and how the stream ended once a piece said so.
struct Reader {
    replay: Option<Replay>,
    pieces: mpsc::UnboundedReceiver<Piece>,
    held: VecDeque<u8>,
    end: Option<HostStreamEnd>,
    /// Hands a read's bytes back to the writer as room to write.
    room: Arc<Semaphore>,
    /// How many bytes reads answered.
    offset: u64,
    pacing: StreamPacing,
    /// Whether a read answered [`Self::end`] already, and the stream stays
    /// only for the reads queued behind it, which answer it too: once none
    /// is left, it goes.
    answered_end: bool,
}

impl Reader {
    /// Whether no read is left to answer the stream: a read answered its
    /// end, and `queued` reads wait behind it.
    fn spent(&self, queued: u32) -> bool {
        self.answered_end && queued == 0
    }
}

impl HostStreams {
    fn table(&self) -> MutexGuard<'_, Table> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Opens a stream paced as `pacing`, unless the connection holds
    /// [`HOST_STREAM_LIMIT`] open or has left.
    pub(crate) fn open(&self, pacing: StreamPacing) -> Result<HostStreamWriter, RpcError> {
        self.open_with(pacing, 0, None)
    }

    pub(crate) fn open_with(
        &self,
        pacing: StreamPacing,
        offset: u64,
        replay: Option<Replay>,
    ) -> Result<HostStreamWriter, RpcError> {
        let mut table = self.table();
        if *table.left.borrow() {
            return Err(RpcError::new(
                ErrorCode::InvalidRequest,
                "the connection is closing, so it opens no stream",
            ));
        }
        if table.open.len() >= HOST_STREAM_LIMIT as usize {
            return Err(RpcError::new(
                ErrorCode::TooManyHostStreams,
                format!(
                    "this connection holds {HOST_STREAM_LIMIT} host streams open, the most it may (HOST_STREAM_LIMIT); read or close one first"
                ),
            )
            .with_data(
                serde_json::to_value(HostStreamLimit::new(HOST_STREAM_LIMIT))
                    .expect("a limit is JSON"),
            ));
        }
        table.next += 1;
        let id = HostStreamId::new(table.next.to_string());
        let (pieces, receiver) = mpsc::unbounded_channel();
        let room = Arc::new(Semaphore::new(pacing.buffer_bytes()));
        let reader = Reader {
            pieces: receiver,
            held: VecDeque::new(),
            end: None,
            room: Arc::clone(&room),
            offset,
            replay,
            pacing,
            answered_end: false,
        };
        table.open.insert(id.clone(), Slot::new(reader));
        Ok(HostStreamWriter {
            id,
            pieces,
            room,
            pacing,
        })
    }

    /// Answers `rho/host/stream/read`: once `params.stream` has bytes, or
    /// has ended, or closes. A queued read first waits its turn.
    pub(crate) async fn read(
        &self,
        params: HostStreamReadParams,
    ) -> Result<HostStreamReadResponse, RpcError> {
        let HostStreamReadParams {
            stream,
            offset,
            max_bytes,
            queue,
        } = params;
        let mut turn = Turn {
            streams: self,
            stream: &stream,
            queued: false,
        };
        let (reader, closed) = loop {
            let returned = {
                let mut table = self.table();
                let opened = stream
                    .as_str()
                    .parse::<u64>()
                    .is_ok_and(|number| (1..=table.next).contains(&number));
                let Some(slot) = table.open.get_mut(&stream) else {
                    // One of this connection's that ended or closed before
                    // this read's turn, while the client kept reads
                    // queued: no bytes, and no `offset`, which says so.
                    if turn.queued || (queue && opened) {
                        turn.queued = false;
                        return Ok(HostStreamReadResponse::new(
                            String::new(),
                            Some(HostStreamEnd::Closed),
                        ));
                    }
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        format!("this connection has no open host stream {stream}"),
                    ));
                };
                if let Some(reader) = slot.reader.take() {
                    if turn.queued {
                        turn.queued = false;
                        slot.queued -= 1;
                    }
                    break (reader, Arc::clone(&slot.closed));
                }
                if !turn.queued {
                    if !queue || slot.queued + 1 >= HOST_STREAM_READS_WAITING {
                        return Err(RpcError::new(
                            ErrorCode::InvalidParams,
                            format!(
                                "{} reads of host stream {stream} already waiting, the most that may (HOST_STREAM_READS_WAITING is {HOST_STREAM_READS_WAITING}, and only a queued read waits behind another)",
                                slot.queued + 1
                            ),
                        ));
                    }
                    slot.queued += 1;
                    turn.queued = true;
                }
                // Waiting already, so a reader handed back before this
                // read awaits still wakes it.
                let mut returned = Box::pin(Arc::clone(&slot.returned).notified_owned());
                returned.as_mut().enable();
                returned
            };
            returned.await;
        };
        drop(turn);
        // Hands the reader back however this read ends, dropped included.
        let mut taken = Taken {
            streams: self,
            stream: &stream,
            reader: Some(reader),
        };
        let at = taken.reader().offset;
        let behind = queue && offset < at;
        if offset != at && !behind {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "host stream {stream} is at byte {at}, not {offset}: a read the client did not wait for took the bytes between"
                ),
            ));
        }
        let reader = taken.reader();
        if let Some(source) = &mut reader.replay {
            if let Some(end) = reader.end.clone() {
                return Ok(taken.end(String::new(), end).at(at));
            }
            let most = (max_bytes.get() as usize).min(reader.pacing.buffer_bytes());
            loop {
                let changed = source.changed.clone().notified_owned();
                if let Some((start, bytes, end)) = (source.read)(at, most) {
                    // A takeover can close this stream while the shared source
                    // wakes its reader. Don't deliver bytes from the new owner.
                    if !self.is_open(&stream) {
                        return Ok(taken.end(String::new(), HostStreamEnd::Closed).at(at));
                    }
                    reader.offset = start + bytes.len() as u64;
                    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                    return Ok(match end {
                        Some(end) => {
                            if let Some(consumed) = source.consumed.take() {
                                let _ = consumed.send(());
                            }
                            taken.end(data, end)
                        }
                        None => HostStreamReadResponse::new(data, None),
                    }
                    .at(start));
                }
                tokio::select! {
                    biased;
                    () = closed.notified() => return Ok(taken.end(String::new(), HostStreamEnd::Closed).at(at)),
                    () = changed => {}
                }
            }
        }
        // A read that waits for its first bytes then lingers for the rest
        // of their burst ([`StreamPacing`]).
        let waited = reader.held.is_empty() && reader.end.is_none();
        if waited {
            let piece = tokio::select! {
                biased;
                () = closed.notified() => None,
                piece = reader.pieces.recv() => Some(piece),
            };
            match piece {
                Some(piece) => taken.reader().take(piece),
                None => return Ok(taken.end(String::new(), HostStreamEnd::Closed).at(at)),
            }
        }
        let most = max_bytes.get().min(HOST_STREAM_READ_MAX_BYTES) as usize;
        if waited {
            taken.reader().linger(&closed, most).await;
        }
        let reader = taken.reader();
        while reader.held.len() < most && reader.end.is_none() {
            match reader.pieces.try_recv() {
                Ok(piece) => reader.take(Some(piece)),
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => reader.take(None),
            }
        }
        let count = reader.held.len().min(most);
        let bytes: Vec<u8> = reader.held.drain(..count).collect();
        reader.offset += count as u64;
        reader.room.add_permits(count);
        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        if reader.held.is_empty() {
            if let Some(end) = reader.end.take() {
                return Ok(taken.end(data, end).at(at));
            }
        }
        let answer = match taken.put_back() {
            Kept::Open => HostStreamReadResponse::new(data, None),
            Kept::Closed => HostStreamReadResponse::new(data, Some(HostStreamEnd::Closed)),
        };
        Ok(answer.at(at))
    }

    /// Whether `stream` is one of the connection's open streams.
    pub(crate) fn is_open(&self, stream: &HostStreamId) -> bool {
        self.table().open.contains_key(stream)
    }

    /// Answers `rho/host/stream/close`: closes `stream`, if open, which
    /// tells its writer and answers a read waiting on it.
    pub(crate) fn close(&self, stream: &HostStreamId) {
        if let Some(slot) = self.table().open.remove(stream) {
            slot.closed.notify_one();
            slot.returned.notify_waiters();
        }
    }

    /// Closes every stream once the connection stopped reading, and opens
    /// no more, so no stream outlives its connection.
    pub(crate) fn leave(&self) {
        let mut table = self.table();
        table.left.send_replace(true);
        for (_, slot) in table.open.drain() {
            slot.closed.notify_one();
            slot.returned.notify_waiters();
        }
    }
}

impl HostStreams {
    /// Resolves once the connection stopped reading, as it closes.
    pub(crate) fn left(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        let mut left = self.table().left.subscribe();
        async move {
            // An error means the table is gone, with its connection.
            let _ = left.wait_for(|left| *left).await;
        }
    }
}

/// A queued read's place in line, given up as it drops, the read dropped
/// included.
struct Turn<'a> {
    streams: &'a HostStreams,
    stream: &'a HostStreamId,
    /// Whether the read waits in the stream's queue.
    queued: bool,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        if !self.queued {
            return;
        }
        let mut table = self.streams.table();
        let Some(slot) = table.open.get_mut(self.stream) else {
            return;
        };
        slot.queued -= 1;
        let queued = slot.queued;
        if slot
            .reader
            .as_ref()
            .is_some_and(|reader| reader.spent(queued))
        {
            table.open.remove(self.stream);
        }
    }
}

/// A stream's reader while one read has it.
struct Taken<'a> {
    streams: &'a HostStreams,
    stream: &'a HostStreamId,
    /// `None` once handed back or dropped with the stream.
    reader: Option<Reader>,
}

/// Whether a stream was still open when its read handed the reader back.
enum Kept {
    Open,
    Closed,
}

impl Taken<'_> {
    fn reader(&mut self) -> &mut Reader {
        self.reader
            .as_mut()
            .expect("a read has its reader until it ends")
    }

    /// Hands the reader back to the stream's slot, unless the stream
    /// closed meanwhile, which drops it and so tells the writer.
    fn put_back(&mut self) -> Kept {
        let reader = self.reader.take();
        let mut table = self.streams.table();
        let Some(slot) = table.open.get_mut(self.stream) else {
            return Kept::Closed;
        };
        // The last queued read of an ended stream, refused or dropped.
        if reader
            .as_ref()
            .is_some_and(|reader| reader.spent(slot.queued))
        {
            table.open.remove(self.stream);
            return Kept::Closed;
        }
        slot.reader = reader;
        slot.returned.notify_waiters();
        Kept::Open
    }

    /// The read that ends the stream as `end`, after `data`: the stream is
    /// gone, once the reads queued behind this one answered `end` too.
    fn end(mut self, data: String, end: HostStreamEnd) -> HostStreamReadResponse {
        let reader = self.reader.take();
        let mut table = self.streams.table();
        match (table.open.get_mut(self.stream), reader) {
            (Some(slot), Some(mut reader)) if slot.queued > 0 => {
                reader.end = Some(end.clone());
                reader.answered_end = true;
                slot.reader = Some(reader);
                slot.returned.notify_waiters();
            }
            _ => {
                table.open.remove(self.stream);
            }
        }
        HostStreamReadResponse::new(data, Some(end))
    }
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        if self.reader.is_some() {
            self.put_back();
        }
    }
}

impl Reader {
    /// Waits up to the stream's linger ([`StreamPacing`]) for more of a
    /// burst whose first bytes just came, until the stream ends or closes,
    /// the read could answer no more, or the writer has no room left.
    async fn linger(&mut self, closed: &Notify, most: usize) {
        let linger = self.pacing.linger();
        if linger.is_zero() {
            return;
        }
        // Past the buffer the writer waits for this read, so none comes.
        let most = most.min(self.pacing.buffer_bytes());
        let deadline = tokio::time::Instant::now() + linger;
        while self.held.len() < most && self.end.is_none() {
            let piece = tokio::select! {
                biased;
                // The read then finds the stream closed as it hands the
                // reader back, and says so.
                () = closed.notified() => return,
                () = tokio::time::sleep_until(deadline) => return,
                piece = self.pieces.recv() => piece,
            };
            self.take(piece);
        }
    }

    /// Takes in what the writer handed over, `None` once it is gone.
    fn take(&mut self, piece: Option<Piece>) {
        match piece {
            Some(Piece::Bytes(bytes)) => self.held.extend(bytes),
            Some(Piece::End(end)) => self.end = Some(end),
            None => {
                self.end = Some(HostStreamEnd::failed(
                    "the daemon stopped writing the stream without ending it",
                ));
            }
        }
    }
}

/// Writes one host stream, which a host call opened with
/// [`crate::Caller::open_stream`] or [`crate::Caller::open_stream_paced`]
/// and named in its answer.
///
/// Dropping it before it ends the stream ([`Self::finish`],
/// [`Self::truncate`], [`Self::fail`], or a shell's [`Self::exited`] and
/// [`Self::signaled`]) ends the stream as failed.
pub struct HostStreamWriter {
    id: HostStreamId,
    pieces: mpsc::UnboundedSender<Piece>,
    /// How many more bytes the stream may hold that no read took.
    room: Arc<Semaphore>,
    pacing: StreamPacing,
}

/// The stream's client closed it, or left: stop the work feeding it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the client closed the host stream")]
pub struct HostStreamClosed;

/// Why [`HostStreamWriter::try_write`] handed over nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TryWriteError {
    /// The stream has no room for all of the bytes: it holds as much as it
    /// may that no read took.
    #[error("the host stream holds as much as it may unread")]
    Full,
    /// The client closed the stream, or left.
    #[error("the client closed the host stream")]
    Closed,
}

impl HostStreamWriter {
    /// The stream, as the call that opened it names it in its answer.
    pub fn id(&self) -> &HostStreamId {
        &self.id
    }

    /// Hands the reads `bytes`, waiting while the stream holds as much as
    /// its [`StreamPacing`] lets it that the reads did not take yet: 1 MiB,
    /// or 64 KiB for an interactive stream.
    ///
    /// # Errors
    ///
    /// [`HostStreamClosed`] once the client closed the stream or left.
    pub async fn write(&mut self, bytes: Vec<u8>) -> Result<(), HostStreamClosed> {
        for piece in bytes.chunks(self.pacing.buffer_bytes()) {
            let permits = u32::try_from(piece.len()).expect("a piece fits the stream's buffer");
            tokio::select! {
                room = self.room.acquire_many(permits) => {
                    // The read that takes these bytes gives the room back.
                    room.expect("the stream's room is never closed").forget();
                }
                () = self.pieces.closed() => return Err(HostStreamClosed),
            }
            self.pieces
                .send(Piece::Bytes(piece.to_vec()))
                .map_err(|_| HostStreamClosed)?;
        }
        Ok(())
    }

    /// Hands the reads `bytes` without waiting, all of them or none: for a
    /// writer that must not be held up by a client that stops reading, and
    /// drops what finds no room instead.
    ///
    /// # Errors
    ///
    /// [`TryWriteError::Full`] when the stream has no room for all of
    /// `bytes` now, which then takes none of its room;
    /// [`TryWriteError::Closed`] once the client closed the stream or left.
    pub fn try_write(&mut self, bytes: Vec<u8>) -> Result<(), TryWriteError> {
        if self.pieces.is_closed() {
            return Err(TryWriteError::Closed);
        }
        if bytes.is_empty() {
            return Ok(());
        }
        // More than the stream ever holds never fits, which keeps each
        // piece to its buffer.
        let permits = u32::try_from(bytes.len())
            .ok()
            .filter(|_| bytes.len() <= self.pacing.buffer_bytes())
            .ok_or(TryWriteError::Full)?;
        match self.room.try_acquire_many(permits) {
            // The read that takes these bytes gives the room back.
            Ok(room) => room.forget(),
            Err(TryAcquireError::NoPermits) => return Err(TryWriteError::Full),
            Err(TryAcquireError::Closed) => unreachable!("the stream's room is never closed"),
        }
        self.pieces
            .send(Piece::Bytes(bytes))
            .map_err(|_| TryWriteError::Closed)
    }

    /// Ends the stream: it carried everything.
    pub fn finish(self) {
        self.end(HostStreamEnd::Done);
    }

    /// Ends the stream at the most bytes its call asked for, with more
    /// left.
    pub fn truncate(self) {
        self.end(HostStreamEnd::Truncated);
    }

    /// Ends the stream as failed partway, because of `message`, cut to
    /// [`crate::HOST_STREAM_END_WORDS_MAX_BYTES`].
    pub fn fail(self, message: impl Into<String>) {
        self.end(HostStreamEnd::failed(message));
    }

    /// Ends a shell's stream: the shell exited with `code`.
    pub fn exited(self, code: u32) {
        self.end(HostStreamEnd::exited(code));
    }

    /// Ends a shell's stream: a signal killed the shell, which `signal`
    /// describes for people, cut to
    /// [`crate::HOST_STREAM_END_WORDS_MAX_BYTES`].
    pub fn signaled(self, signal: impl Into<String>) {
        self.end(HostStreamEnd::signaled(signal));
    }

    fn end(self, end: HostStreamEnd) {
        // Fails only once the client closed the stream; then nobody hears
        // how it ended.
        let _ = self.pieces.send(Piece::End(end));
    }

    /// Resolves once the client closed the stream or left, so work that
    /// writes nothing for a while, such as a clone, stops all the same.
    pub async fn closed(&self) {
        self.pieces.closed().await;
    }
}

#[cfg(test)]
#[path = "host_streams_tests.rs"]
mod tests;
