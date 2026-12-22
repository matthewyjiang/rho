#[cfg(not(windows))]
use std::time::Duration;
use std::{collections::VecDeque, io};

use crossterm::event::{Event, EventStream};
#[cfg(windows)]
use futures_util::StreamExt;
use ratatui::layout::Position;

#[cfg(not(windows))]
#[path = "wake_gated_stream.rs"]
mod wake_gated;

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

pub(super) struct TerminalEvents {
    #[cfg(not(windows))]
    stream: wake_gated::WakeGated<EventStream>,
    #[cfg(windows)]
    stream: Option<WindowsStream>,
}

#[cfg(windows)]
enum WindowsStream {
    Vt(windows::Input),
    Legacy(EventStream),
}

impl TerminalEvents {
    pub(super) fn new() -> Self {
        Self {
            #[cfg(not(windows))]
            stream: wake_gated::WakeGated::new(EventStream::new()),
            #[cfg(windows)]
            stream: None,
        }
    }

    pub(super) async fn next(&mut self) -> io::Result<Event> {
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
pub(super) fn cursor_after_reader(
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
pub(super) fn cursor_after_reader(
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
