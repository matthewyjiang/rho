//! What a tab's capture keeps: its latest console entries and requests,
//! within a number of bytes each. It counts what it lets go of.

use super::Redact;
use crate::cdp::log;
use crate::cdp::network::{
    Headers, LoadingFailed, LoadingFinished, RequestWillBeSent, RequestWillBeSentExtraInfo,
    Response, ResponseReceived, ResponseReceivedExtraInfo, WebSocketClosed, WebSocketCreated,
    WebSocketFrameError, WebSocketFrameEvent, WebSocketFrameReceived, WebSocketFrameSent,
    WebSocketHandshakeResponseReceived, WebSocketWillSendHandshakeRequest,
};
use crate::cdp::target::TargetInfo;
use crate::{Event, PageSession};
use serde::Deserialize;
use std::collections::{HashMap, VecDeque};
use std::time::{SystemTime, UNIX_EPOCH};

/// How many bytes of console entries, and of requests with their headers and
/// WebSocket frames, a tab keeps; the oldest go first.
pub const CONSOLE_BYTES: usize = 256 * 1024;
pub const NETWORK_BYTES: usize = 512 * 1024;

/// How many bytes one message, URL, set of headers or WebSocket frame may
/// take; a longer one is redacted, then cut.
pub const TEXT_BYTES: usize = 16 * 1024;

/// A document the tab showed, numbered from 0, the blank one it opens with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    pub number: u64,
    pub url: String,
}

/// Where in the tab something came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// The page, or a frame that shares its process.
    Page,
    /// A cross-site frame, by the URL it opened with.
    Frame(String),
    /// A worker, by its script's URL.
    Worker(String),
}

impl Origin {
    pub(super) fn of(target: &TargetInfo) -> Self {
        if target.kind == "iframe" {
            Self::Frame(target.url.clone())
        } else {
            Self::Worker(target.url.clone())
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug,
    Info,
    Warning,
    Error,
}

impl Level {
    fn of(name: &str) -> Self {
        match name {
            "error" => Self::Error,
            "warning" => Self::Warning,
            "debug" | "verbose" => Self::Debug,
            _ => Self::Info,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A script logged it.
    Console,
    /// An exception no script caught.
    Exception,
    /// A promise rejection none handled. Its text is empty when the reason
    /// could not be read without the page noticing.
    Rejection,
    /// The browser said it, about this, such as `network` or `security`.
    Browser(String),
}

/// A place in a script or page, counted from 1.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Place {
    pub url: String,
    pub line: u32,
    #[serde(default)]
    pub column: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub number: u64,
    pub document: u64,
    pub origin: Origin,
    pub level: Level,
    pub source: Source,
    pub text: String,
    pub at: Option<Place>,
    /// Milliseconds since the Unix epoch.
    pub time: f64,
}

/// A read of the console.
#[derive(Debug, Clone, PartialEq)]
pub struct Console {
    pub entries: Vec<Entry>,
    pub documents: Vec<Document>,
    /// How many entries were let go to stay within [`CONSOLE_BYTES`] since
    /// the tab opened.
    pub dropped: u64,
    /// How many times events came faster than capture read them, and an
    /// unknown number of entries was lost.
    pub lagged: u64,
    /// Read on from here.
    pub next: u64,
}

/// A request's number in its tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RequestId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// Such as `net::ERR_CONNECTION_REFUSED`.
    pub error: String,
    /// Why the browser blocked it, such as `csp` or
    /// `MissingAllowOriginHeader`.
    pub blocked: Option<String>,
}

/// A WebSocket message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub sent: bool,
    /// Its text, or `None` for a binary or control frame.
    pub text: Option<String>,
    /// How long the payload was as the browser reported it.
    pub bytes: usize,
}

/// One request. A redirect's hops are a request each.
#[derive(Debug, Clone)]
pub struct Request {
    pub id: RequestId,
    pub document: u64,
    pub origin: Origin,
    pub method: String,
    pub url: String,
    /// Such as `Document`, `Script`, `Fetch` or `WebSocket`.
    pub kind: String,
    pub status: Option<u16>,
    pub status_text: String,
    pub mime_type: String,
    pub request_headers: Vec<(String, String)>,
    pub response_headers: Vec<(String, String)>,
    pub has_body: bool,
    pub failure: Option<Failure>,
    /// Bytes received, headers too, once it finished.
    pub size: Option<u64>,
    /// Milliseconds since the Unix epoch.
    pub started: f64,
    /// Milliseconds it took, once it ended.
    pub took: Option<f64>,
    /// Whether this hop redirected, so that its body is gone.
    pub redirected: bool,
    pub frames: VecDeque<Frame>,
    pub frames_dropped: u64,
    pub(super) browser_id: String,
    /// The session that can still give its bodies.
    pub(super) session: PageSession,
    loader: String,
    clock: f64,
    changed: u64,
}

impl Request {
    pub fn is_failed(&self) -> bool {
        self.failure.is_some() || self.status.is_some_and(|status| status >= 400)
    }

    fn bytes(&self) -> usize {
        let headers = |headers: &[(String, String)]| -> usize {
            headers
                .iter()
                .map(|(name, value)| name.len() + value.len() + 2 * size_of::<String>())
                .sum()
        };
        size_of::<Self>()
            + self.url.len()
            + headers(&self.request_headers)
            + headers(&self.response_headers)
            + self.frames.iter().map(frame_bytes).sum::<usize>()
    }
}

fn frame_bytes(frame: &Frame) -> usize {
    size_of::<Frame>() + frame.text.as_ref().map_or(0, String::len)
}

/// A read of the network.
#[derive(Debug, Clone)]
pub struct Network {
    /// In the order they last changed.
    pub requests: Vec<Request>,
    pub documents: Vec<Document>,
    /// As for [`Console`], for [`NETWORK_BYTES`].
    pub dropped: u64,
    pub lagged: u64,
    pub next: u64,
}

impl Request {
    /// The `after` that reads on from this request.
    pub fn cursor(&self) -> u64 {
        self.changed
    }
}

/// What the page script reported.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(super) struct Report {
    run: f64,
    kind: ReportKind,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    at: Option<Place>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ReportKind {
    Exception,
    Rejection,
}

impl Report {
    /// The report `text` holds, unless it repeats `last` from another run of
    /// the script in the same window: a popup's window keeps the listeners
    /// of the blank document it opened with.
    pub(super) fn parse(text: &str, last: &mut Option<Self>) -> Option<Self> {
        let report: Self = serde_json::from_str(text).ok()?;
        let repeats = last.take().is_some_and(|last| {
            last.run != report.run
                && (last.kind, last.message, last.at)
                    == (report.kind, report.message.clone(), report.at.clone())
        });
        if repeats {
            // Its pair is complete: the next report is a new one.
            return None;
        }
        *last = Some(report.clone());
        Some(report)
    }
}

/// A request's hops, and the headers that came before the hop they are for.
#[derive(Debug, Default)]
struct Hops {
    /// How many hops began.
    begun: usize,
    latest: Option<RequestId>,
    /// The hop each next extra-info event is for.
    next_sent: usize,
    next_received: usize,
    /// Each hop's id, for headers that come late.
    ids: Vec<RequestId>,
    early_sent: HashMap<usize, Headers>,
    early_received: HashMap<usize, Headers>,
}

#[derive(Debug)]
pub(super) struct Store {
    redact: Redact,
    /// Counts entries and requests' changes, so one number says where a read
    /// got to.
    counter: u64,
    documents: Vec<(Document, String)>,
    entries: VecDeque<Entry>,
    entry_bytes: usize,
    entries_dropped: u64,
    requests: VecDeque<Request>,
    request_bytes: usize,
    requests_begun: u64,
    requests_dropped: u64,
    hops: HashMap<String, Hops>,
    lagged: u64,
}

impl Store {
    pub(super) fn new(redact: Redact) -> Self {
        let blank = Document {
            number: 0,
            url: "about:blank".to_owned(),
        };
        Self {
            redact,
            counter: 0,
            documents: vec![(blank, String::new())],
            entries: VecDeque::new(),
            entry_bytes: 0,
            entries_dropped: 0,
            requests: VecDeque::new(),
            request_bytes: 0,
            requests_begun: 0,
            requests_dropped: 0,
            hops: HashMap::new(),
            lagged: 0,
        }
    }

    pub(super) fn lagged(&mut self) {
        self.lagged += 1;
    }

    fn current(&self) -> u64 {
        self.documents.last().expect("never empty").0.number
    }

    /// `text`, redacted and cut if it is longer than [`TEXT_BYTES`].
    fn bounded(&self, text: String) -> String {
        if text.len() <= TEXT_BYTES {
            return text;
        }
        let whole = text.len();
        let mut text = (self.redact)(&text);
        let mut end = TEXT_BYTES.min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        // Not inside a word: part of a secret the redaction does not know,
        // such as one the user gave the session, would slip past the filter
        // that does.
        let in_word = |c: char| c.is_alphanumeric() || "._~+/=-".contains(c);
        if text[end..].starts_with(in_word) {
            end = text[..end].trim_end_matches(in_word).len();
        }
        text.truncate(end);
        text.push_str(&format!(
            " [cut: {whole} bytes, over the {TEXT_BYTES} rho keeps of one]"
        ));
        text
    }

    /// The tab's main frame shows a new document.
    pub(super) fn navigated(&mut self, url: String, loader: String) {
        let document = Document {
            number: self.current() + 1,
            url: self.bounded(url),
        };
        self.documents.push((document, loader));
        self.forget_documents();
    }

    /// Forgets the documents nothing kept belongs to, but the current one.
    fn forget_documents(&mut self) {
        let oldest_entry = self.entries.front().map(|entry| entry.document);
        let oldest_request = self.requests.iter().map(|request| request.document).min();
        let oldest = oldest_entry
            .into_iter()
            .chain(oldest_request)
            .min()
            .unwrap_or_else(|| self.current())
            .min(self.current());
        self.documents
            .retain(|(document, _)| document.number >= oldest);
    }

    pub(super) fn message(&mut self, message: log::Message, origin: &Origin) {
        let at = message.url.filter(|url| !url.is_empty()).map(|url| Place {
            url,
            line: message.line.unwrap_or(1),
            column: message.column,
        });
        let level = Level::of(&message.level);
        self.push(origin, level, Source::Console, message.text, at, now());
    }

    pub(super) fn browser_entry(&mut self, entry: log::Entry, origin: &Origin) {
        let at = entry.url.filter(|url| !url.is_empty()).map(|url| Place {
            url,
            line: entry.line_number.map_or(1, |line| line + 1),
            column: None,
        });
        let level = Level::of(&entry.level);
        let source = Source::Browser(entry.source);
        self.push(origin, level, source, entry.text, at, entry.timestamp);
    }

    pub(super) fn exception(&mut self, report: Report, origin: &Origin) {
        let source = match report.kind {
            ReportKind::Exception => Source::Exception,
            ReportKind::Rejection => Source::Rejection,
        };
        let text = report.message.unwrap_or_default();
        // A script of another origin gives no place.
        let at = report.at.filter(|at| at.line > 0);
        self.push(origin, Level::Error, source, text, at, now());
    }

    fn push(
        &mut self,
        origin: &Origin,
        level: Level,
        source: Source,
        text: String,
        at: Option<Place>,
        time: f64,
    ) {
        self.counter += 1;
        let entry = Entry {
            number: self.counter,
            document: self.current(),
            origin: origin.clone(),
            level,
            source,
            text: self.bounded(text),
            at: at.map(|at| Place {
                url: self.bounded(at.url),
                ..at
            }),
            time,
        };
        self.entry_bytes += entry_bytes(&entry);
        self.entries.push_back(entry);
        while self.entry_bytes > CONSOLE_BYTES {
            let oldest = self.entries.pop_front().expect("they have bytes");
            self.entry_bytes -= entry_bytes(&oldest);
            self.entries_dropped += 1;
        }
    }

    pub(super) fn console(&self, after: u64) -> Console {
        Console {
            entries: self
                .entries
                .iter()
                .filter(|entry| entry.number > after)
                .cloned()
                .collect(),
            documents: self.documents(),
            dropped: self.entries_dropped,
            lagged: self.lagged,
            next: self.counter,
        }
    }

    fn documents(&self) -> Vec<Document> {
        self.documents
            .iter()
            .map(|(document, _)| document.clone())
            .collect()
    }

    pub(super) fn network(&self, after: u64) -> Network {
        let mut requests: Vec<Request> = self
            .requests
            .iter()
            .filter(|request| request.changed > after)
            .map(|request| self.placed(request))
            .collect();
        requests.sort_by_key(|request| request.changed);
        Network {
            requests,
            documents: self.documents(),
            dropped: self.requests_dropped,
            lagged: self.lagged,
            next: self.counter,
        }
    }

    pub(super) fn request(&self, id: RequestId) -> Option<Request> {
        let request = self.requests.iter().find(|request| request.id == id)?;
        Some(self.placed(request))
    }

    /// `request`, in the document it loaded, if it loaded one: it began
    /// while the tab still showed the one before.
    fn placed(&self, request: &Request) -> Request {
        let loaded = self
            .documents
            .iter()
            .find(|(_, loader)| !loader.is_empty() && *loader == request.loader);
        Request {
            document: loaded.map_or(request.document, |(document, _)| document.number),
            ..request.clone()
        }
    }

    pub(super) fn network_event(&mut self, event: &Event, session: &PageSession, origin: &Origin) {
        if !event.method.starts_with("Network.") {
            return;
        }
        if let Some(Ok(sent)) = event.parse::<RequestWillBeSent>() {
            self.began(sent, session, origin);
        } else if let Some(Ok(extra)) = event.parse::<RequestWillBeSentExtraInfo>() {
            let hops = self.hops.entry(extra.request_id).or_default();
            let hop = hops.next_sent;
            hops.next_sent += 1;
            match hops.ids.get(hop).copied() {
                Some(id) => {
                    let headers = self.headers(extra.headers);
                    self.change(id, |request| request.request_headers = headers);
                }
                None => {
                    hops.early_sent.insert(hop, extra.headers);
                }
            }
        } else if let Some(Ok(extra)) = event.parse::<ResponseReceivedExtraInfo>() {
            let hops = self.hops.entry(extra.request_id).or_default();
            let hop = hops.next_received;
            hops.next_received += 1;
            match hops.ids.get(hop).copied() {
                Some(id) => {
                    let headers = self.headers(extra.headers);
                    self.change(id, |request| request.response_headers = headers);
                }
                None => {
                    hops.early_received.insert(hop, extra.headers);
                }
            }
        } else if let Some(Ok(received)) = event.parse::<ResponseReceived>() {
            let Some(id) = self.latest(&received.request_id) else {
                return;
            };
            self.answered(id, received.response);
            self.change(id, |request| {
                request.session = session.clone();
                if let Some(kind) = received.kind {
                    request.kind = kind;
                }
            });
        } else if let Some(Ok(finished)) = event.parse::<LoadingFinished>() {
            self.change_latest(&finished.request_id, |request| {
                request.size = Some(finished.encoded_data_length.max(0.0) as u64);
                request.took = Some((finished.timestamp - request.clock) * 1000.0);
                request.session = session.clone();
            });
        } else if let Some(Ok(failed)) = event.parse::<LoadingFailed>() {
            self.change_latest(&failed.request_id, |request| {
                request.took = Some((failed.timestamp - request.clock) * 1000.0);
                request.failure = Some(Failure {
                    error: failed.error_text,
                    blocked: failed
                        .blocked_reason
                        .or(failed.cors_error_status.map(|status| status.cors_error)),
                });
            });
        } else {
            self.socket_event(event, session, origin);
        }
    }

    fn socket_event(&mut self, event: &Event, session: &PageSession, origin: &Origin) {
        if let Some(Ok(created)) = event.parse::<WebSocketCreated>() {
            self.add(
                created.request_id,
                Request {
                    method: "GET".to_owned(),
                    url: self.bounded(created.url),
                    kind: "WebSocket".to_owned(),
                    started: now(),
                    ..self.blank(session, origin)
                },
            );
        } else if let Some(Ok(sent)) = event.parse::<WebSocketWillSendHandshakeRequest>() {
            let headers = self.headers(sent.request.headers);
            self.change_latest(&sent.request_id, |request| {
                request.request_headers = headers;
                request.started = sent.wall_time * 1000.0;
                request.clock = sent.timestamp;
            });
        } else if let Some(Ok(received)) = event.parse::<WebSocketHandshakeResponseReceived>() {
            if let Some(id) = self.latest(&received.request_id) {
                self.answered(id, received.response);
            }
        } else if let Some(Ok(WebSocketFrameSent(frame))) = event.parse::<WebSocketFrameSent>() {
            self.frame(frame, /*sent*/ true);
        } else if let Some(Ok(WebSocketFrameReceived(frame))) =
            event.parse::<WebSocketFrameReceived>()
        {
            self.frame(frame, /*sent*/ false);
        } else if let Some(Ok(error)) = event.parse::<WebSocketFrameError>() {
            let message = self.bounded(error.error_message);
            self.change_latest(&error.request_id, |request| {
                request.failure = Some(Failure {
                    error: message,
                    blocked: None,
                });
            });
        } else if let Some(Ok(closed)) = event.parse::<WebSocketClosed>() {
            self.change_latest(&closed.request_id, |request| {
                if request.clock > 0.0 {
                    request.took = Some((closed.timestamp - request.clock) * 1000.0);
                }
            });
        }
    }

    fn frame(&mut self, event: WebSocketFrameEvent, sent: bool) {
        const TEXT: f64 = 1.0;
        let payload = event.response.payload_data;
        let frame = Frame {
            sent,
            bytes: payload.len(),
            text: (event.response.opcode == TEXT).then(|| self.bounded(payload)),
        };
        self.change_latest(&event.request_id, |request| {
            request.frames.push_back(frame);
            // One socket keeps at most half of the tab's bytes, so a busy one
            // does not push out every other request.
            let mut bytes: usize = request.frames.iter().map(frame_bytes).sum();
            while bytes > NETWORK_BYTES / 2 {
                let oldest = request.frames.pop_front().expect("they have bytes");
                bytes -= frame_bytes(&oldest);
                request.frames_dropped += 1;
            }
        });
    }

    fn began(&mut self, sent: RequestWillBeSent, session: &PageSession, origin: &Origin) {
        if let Some(response) = sent.redirect_response {
            if let Some(id) = self.latest(&sent.request_id) {
                self.answered(id, response);
                self.change(id, |request| {
                    request.redirected = true;
                    request.took = Some((sent.timestamp - request.clock) * 1000.0);
                });
            }
            if !sent.redirect_has_extra_info {
                if let Some(hops) = self.hops.get_mut(&sent.request_id) {
                    hops.next_sent = hops.next_sent.max(hops.begun);
                    hops.next_received = hops.next_received.max(hops.begun);
                }
            }
        }
        // The request that loads a document has its loader's id.
        let loader = if sent.request_id == sent.loader_id {
            sent.loader_id
        } else {
            String::new()
        };
        let request = Request {
            method: sent.request.method,
            url: self.bounded(sent.request.url),
            kind: sent.kind.unwrap_or_else(|| "Other".to_owned()),
            request_headers: self.headers(sent.request.headers),
            has_body: sent.request.has_post_data,
            started: sent.wall_time * 1000.0,
            clock: sent.timestamp,
            loader,
            ..self.blank(session, origin)
        };
        self.add(sent.request_id, request);
    }

    fn blank(&self, session: &PageSession, origin: &Origin) -> Request {
        Request {
            id: RequestId(0),
            document: self.current(),
            origin: origin.clone(),
            method: String::new(),
            url: String::new(),
            kind: String::new(),
            status: None,
            status_text: String::new(),
            mime_type: String::new(),
            request_headers: Vec::new(),
            response_headers: Vec::new(),
            has_body: false,
            failure: None,
            size: None,
            started: 0.0,
            took: None,
            redirected: false,
            frames: VecDeque::new(),
            frames_dropped: 0,
            browser_id: String::new(),
            session: session.clone(),
            loader: String::new(),
            clock: 0.0,
            changed: 0,
        }
    }

    fn add(&mut self, browser_id: String, mut request: Request) {
        self.requests_begun += 1;
        self.counter += 1;
        request.id = RequestId(self.requests_begun);
        request.changed = self.counter;
        let hops = self.hops.entry(browser_id.clone()).or_default();
        let hop = hops.begun;
        hops.begun += 1;
        hops.ids.push(request.id);
        hops.latest = Some(request.id);
        let sent = hops.early_sent.remove(&hop);
        let received = hops.early_received.remove(&hop);
        if let Some(headers) = sent {
            request.request_headers = self.headers(headers);
        }
        if let Some(headers) = received {
            request.response_headers = self.headers(headers);
        }
        request.browser_id = browser_id;
        self.request_bytes += request.bytes();
        self.requests.push_back(request);
        self.make_room();
    }

    fn answered(&mut self, id: RequestId, response: Response) {
        let headers = self.headers(response.headers);
        self.change(id, |request| {
            request.status = Some(response.status);
            request.status_text = response.status_text;
            request.mime_type = response.mime_type;
            // The extra info has all of them, and may have come first.
            if request.response_headers.is_empty() {
                request.response_headers = headers;
            }
        });
    }

    fn headers(&self, headers: Headers) -> Vec<(String, String)> {
        headers
            .into_iter()
            .map(|(name, value)| {
                let value = match value {
                    serde_json::Value::String(value) => value,
                    other => other.to_string(),
                };
                (name, self.bounded(value))
            })
            .collect()
    }

    fn latest(&self, browser_id: &str) -> Option<RequestId> {
        self.hops.get(browser_id)?.latest
    }

    fn change_latest(&mut self, browser_id: &str, change: impl FnOnce(&mut Request)) {
        if let Some(id) = self.latest(browser_id) {
            self.change(id, change);
        }
    }

    /// Changes request `id`, if it is still kept.
    fn change(&mut self, id: RequestId, change: impl FnOnce(&mut Request)) {
        // They are kept in the order of their ids, with none missing between.
        let Some(first) = self.requests.front().map(|request| request.id.0) else {
            return;
        };
        let index = id.0.checked_sub(first).map(|index| index as usize);
        let Some(request) = index.and_then(|index| self.requests.get_mut(index)) else {
            return;
        };
        self.counter += 1;
        self.request_bytes -= request.bytes();
        change(request);
        request.changed = self.counter;
        self.request_bytes += request.bytes();
        self.make_room();
    }

    fn make_room(&mut self) {
        while self.request_bytes > NETWORK_BYTES {
            let oldest = self.requests.pop_front().expect("they have bytes");
            self.request_bytes -= oldest.bytes();
            self.requests_dropped += 1;
            let done = |hops: &Hops| hops.latest.is_none_or(|latest| latest <= oldest.id);
            if self.hops.get(&oldest.browser_id).is_some_and(done) {
                self.hops.remove(&oldest.browser_id);
            }
        }
    }
}

fn entry_bytes(entry: &Entry) -> usize {
    size_of::<Entry>() + entry.text.len() + entry.at.as_ref().map_or(0, |at| at.url.len())
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64() * 1000.0)
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
