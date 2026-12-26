#[cfg(not(windows))]
use std::time::Duration;
use std::{collections::VecDeque, future::Future, io};

use crossterm::event::{Event, EventStream};
#[cfg(windows)]
use futures_util::StreamExt;
use ratatui::layout::Position;
#[cfg(not(windows))]
use tokio::time::Instant;

#[cfg(not(windows))]
#[path = "wake_gated_stream.rs"]
mod wake_gated;

#[cfg(not(windows))]
#[path = "lost_paste.rs"]
mod lost_paste;

#[cfg(windows)]
#[path = "windows_input.rs"]
mod windows;
#[cfg(windows)]
pub(super) use windows::VtInput;

#[cfg(any(windows, test))]
#[path = "windows_input_parser.rs"]
mod parser;
#[cfg(all(test, not(windows)))]
#[path = "windows_input_records.rs"]
mod windows_records;

pub(crate) struct TerminalEvents {
    /// Events [`Self::hold_during`] took, which [`Self::next`] returns first.
    held: VecDeque<io::Result<Event>>,
    /// Input read before the stream started, which goes first.
    read_ahead: VecDeque<io::Result<Event>>,
    #[cfg(not(windows))]
    stream: wake_gated::WakeGated<EventStream>,
    #[cfg(not(windows))]
    lost_paste: lost_paste::LostPaste,
    #[cfg(windows)]
    stream: Option<WindowsStream>,
}

#[cfg(windows)]
enum WindowsStream {
    Vt(windows::Input),
    Legacy(EventStream),
}

impl TerminalEvents {
    pub(crate) fn new() -> Self {
        Self::after(VecDeque::new())
    }

    /// Continues after `read_ahead`, input that was read without this reader.
    pub(crate) fn after(read_ahead: VecDeque<io::Result<Event>>) -> Self {
        Self {
            held: VecDeque::new(),
            read_ahead,
            #[cfg(not(windows))]
            stream: wake_gated::WakeGated::new(EventStream::new()),
            #[cfg(not(windows))]
            lost_paste: lost_paste::LostPaste::default(),
            #[cfg(windows)]
            stream: None,
        }
    }

    /// Stops reading and returns what is left of the input it began with.
    /// Callers suspend right after handling a key or click other than Esc,
    /// when `lost_paste` holds nothing.
    pub(crate) fn into_read_ahead(mut self) -> VecDeque<io::Result<Event>> {
        self.held.append(&mut self.read_ahead);
        self.held
    }

    /// Runs `work`, and reads input meanwhile, so what was typed before it
    /// ended is known then: [`Self::has_held`] until [`Self::next`] returned
    /// it all.
    pub(crate) async fn hold_during<T>(&mut self, work: impl Future<Output = T>) -> T {
        tokio::pin!(work);
        loop {
            tokio::select! {
                // Input that is already there came before the end.
                biased;
                event = self.read_next() => {
                    let failed = event.is_err();
                    self.held.push_back(event);
                    if failed {
                        return work.await;
                    }
                }
                done = &mut work => return done,
            }
        }
    }

    pub(crate) fn has_held(&self) -> bool {
        !self.held.is_empty()
    }

    /// The next event. Dropping the future loses no input.
    pub(crate) async fn next(&mut self) -> io::Result<Event> {
        match self.held.pop_front() {
            Some(event) => event,
            None => self.read_next().await,
        }
    }

    #[cfg(not(windows))]
    async fn read_next(&mut self) -> io::Result<Event> {
        loop {
            if let Some(event) = self.lost_paste.pop() {
                return Ok(event);
            }
            let Some(deadline) = self.lost_paste.deadline(Instant::now()) else {
                let event = self.read().await?;
                self.lost_paste.push(event);
                continue;
            };
            tokio::select! {
                // Input that is already there is no pause, however late.
                biased;
                event = self.read() => self.lost_paste.push(event?),
                () = tokio::time::sleep_until(deadline) => self.lost_paste.pause(),
            }
        }
    }

    #[cfg(windows)]
    async fn read_next(&mut self) -> io::Result<Event> {
        self.read().await
    }

    async fn read(&mut self) -> io::Result<Event> {
        if let Some(event) = self.read_ahead.pop_front() {
            return event;
        }
        #[cfg(not(windows))]
        {
            event_result(self.stream.next().await)
        }
        #[cfg(windows)]
        {
            // Keyboard modes may be acquired after this object is constructed.
            // Do not start either console reader until the first request.
            if self.stream.is_none() {
                self.stream = Some(match windows::Input::start()? {
                    Some(input) => WindowsStream::Vt(input),
                    None => WindowsStream::Legacy(EventStream::new()),
                });
            }
            match self.stream.as_mut().expect("initialized above") {
                WindowsStream::Vt(input) => input.next().await,
                WindowsStream::Legacy(stream) => event_result(stream.next().await),
            }
        }
    }
}

/// Asks the terminal where the cursor is after a [`TerminalEvents`] was
/// dropped. Input that is already waiting moves to `read_ahead`. `None` when
/// the terminal does not say.
///
/// Dropping an `EventStream` wakes its thread. An idle thread never takes that
/// wake-up, so the next read does: the cursor query would fail at once, and
/// its late reply would answer the next query with an old position.
#[cfg(not(windows))]
pub(crate) fn cursor_after_reader(
    read_ahead: &mut VecDeque<io::Result<Event>>,
) -> Option<Position> {
    // Tripwire: `poll` returns at once, on waiting input or on the wake-up
    // this drop leaves. It only waits if a stream dropped earlier takes both
    // wake-ups, which clears them too. Same bound as crossterm's cursor query.
    const LIMIT: Duration = Duration::from_secs(2);
    // After bytes that decode to no event, such as a stray paste end, crossterm
    // reads again without a timeout, which would block until the next key.
    let _nonblocking = crate::stdio::NonblockingStdin::acquire().ok()?;
    drop(EventStream::new());
    while crossterm::event::poll(LIMIT).ok()? {
        read_ahead.push_back(crossterm::event::read());
    }
    crossterm::cursor::position().ok().map(Position::from)
}

/// Windows answers from the console, not from input.
#[cfg(windows)]
pub(crate) fn cursor_after_reader(
    _read_ahead: &mut VecDeque<io::Result<Event>>,
) -> Option<Position> {
    crossterm::cursor::position().ok().map(Position::from)
}

fn event_result(event: Option<io::Result<Event>>) -> io::Result<Event> {
    event.unwrap_or_else(|| Err(stream_ended_error()))
}

fn stream_ended_error() -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, "terminal event stream ended")
}
