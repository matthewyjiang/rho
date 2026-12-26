//! The requests a tab's capture keeps.

use super::restart::Restarts;
use super::store::{bounded, cut, now, read, Document, Lost, Origin, TEXT_BYTES};
use super::Redact;
use crate::cdp::network::{
    Headers, LoadingFailed, LoadingFinished, RequestWillBeSent, RequestWillBeSentExtraInfo,
    Response, ResponseReceived, ResponseReceivedExtraInfo, WebSocketClosed, WebSocketCreated,
    WebSocketFrameError, WebSocketFrameEvent, WebSocketFrameReceived, WebSocketFrameSent,
    WebSocketHandshakeResponseReceived, WebSocketWillSendHandshakeRequest,
};
use crate::{Event, PageSession};
use std::collections::{HashMap, VecDeque};

/// How many bytes of requests, with their headers and WebSocket messages, a
/// tab keeps; the oldest go first. It held the last 287 requests of a page
/// that fetched one small file over and over. With the console's bytes, it
/// cost rho 2.4 MB for a tab that logged and fetched for 4.5 minutes, reached
/// after two.
pub const NETWORK_BYTES: usize = 512 * 1024;

/// How many bytes of updates wait for the request they are for, which may
/// come after them. Those of a request already dropped wait in vain, until
/// newer ones push them out. Chosen, not measured: some hundred requests'
/// headers, where the wait is for the next few events.
const EARLY_BYTES: usize = NETWORK_BYTES / 4;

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

/// Why part of a request, such as its end, may have gone unseen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gap {
    /// Capture restarted while it was under way, as
    /// [`RESTART_AFTER`](super::RESTART_AFTER) says.
    Restart,
    /// Events came faster than capture read them while it was under way.
    Lag,
    /// The page that made it was left first, or the frame or worker ended.
    PageLeft,
    /// It redirected, and was no longer or never kept from its beginning.
    Beginning,
}

/// A header, as kept: redacted if long, and cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub name: String,
    pub value: String,
    /// How many bytes the value had, if it was cut to [`TEXT_BYTES`].
    pub cut_from: Option<usize>,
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
    pub request_headers: Vec<Header>,
    pub response_headers: Vec<Header>,
    pub has_body: bool,
    pub failure: Option<Failure>,
    /// Bytes received, headers too, once it finished.
    pub size: Option<u64>,
    /// Milliseconds since the Unix epoch.
    pub started: f64,
    /// Whether its end was seen.
    pub has_ended: bool,
    /// Milliseconds it took, if its beginning and end were both seen.
    pub took: Option<f64>,
    /// Whether this hop redirected, so that its body is gone.
    pub redirected: bool,
    /// Whether capture restarted since it began, so that the browser let go
    /// of its bodies.
    pub bodies_gone: bool,
    pub gap: Option<Gap>,
    /// Whether the browser said it would send the headers really sent and
    /// received, and whether each came.
    has_real_headers: bool,
    saw_sent: bool,
    saw_received: bool,
    pub frames: VecDeque<Frame>,
    pub frames_dropped: u64,
    frame_bytes: usize,
    pub(super) browser_id: String,
    /// The session that can still give its bodies.
    pub(super) session: PageSession,
    loader: String,
    clock: f64,
    changed: u64,
}

impl Request {
    /// How long its body is, when the headers really sent say so.
    pub fn body_length(&self) -> Option<u64> {
        let mut headers = self.request_headers.iter();
        let length = headers.find(|header| header.name.eq_ignore_ascii_case("content-length"))?;
        length.value.parse().ok()
    }

    /// Whether the headers really sent, cookies among them, never came.
    pub fn misses_sent_headers(&self) -> bool {
        self.has_real_headers && !self.saw_sent
    }

    /// Whether the headers really received, `Set-Cookie` among them, never
    /// came.
    pub fn misses_received_headers(&self) -> bool {
        self.has_real_headers && !self.saw_received
    }

    fn end(&mut self, timestamp: f64) {
        self.has_ended = true;
        self.took = (self.clock > 0.0).then_some((timestamp - self.clock) * 1000.0);
    }

    fn update(&mut self, update: Update) {
        match update {
            Update::Sent(headers) => {
                self.saw_sent = true;
                self.request_headers = headers;
            }
            Update::Received(headers) => {
                self.saw_received = true;
                self.response_headers = headers;
            }
            Update::Answered(answer) => {
                self.status = Some(answer.status);
                self.status_text = answer.status_text;
                self.mime_type = answer.mime_type;
                self.has_real_headers = answer.has_extra_info;
                // The real ones are more, and may have come first.
                if !self.saw_received {
                    self.response_headers = answer.headers;
                }
                // After a restart the browser has forgotten the kind and says
                // `Other`; the one its beginning told stays.
                if let Some(kind) = answer.kind.filter(|kind| kind != "Other") {
                    self.kind = kind;
                }
                self.session = answer.session;
            }
            Update::Finished {
                timestamp,
                size,
                session,
            } => {
                self.size = Some(size);
                self.session = session;
                self.end(timestamp);
            }
            Update::Failed { timestamp, failure } => {
                self.failure = Some(failure);
                self.end(timestamp);
            }
        }
    }

    pub fn is_failed(&self) -> bool {
        self.failure.is_some() || self.status.is_some_and(|status| status >= 400)
    }

    fn bytes(&self) -> usize {
        let failure = self.failure.as_ref().map_or(0, |failure| {
            failure.error.len() + failure.blocked.as_ref().map_or(0, String::len)
        });
        size_of::<Self>()
            + self.origin.bytes()
            + self.method.len()
            + self.url.len()
            + self.kind.len()
            + self.status_text.len()
            + self.mime_type.len()
            + failure
            + header_bytes(&self.request_headers)
            + header_bytes(&self.response_headers)
            + self.frame_bytes
    }

    fn blank(from: &Arrival) -> Self {
        Self {
            id: RequestId(0),
            document: from.document,
            origin: from.origin.clone(),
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
            has_ended: false,
            took: None,
            redirected: false,
            bodies_gone: false,
            gap: None,
            has_real_headers: false,
            saw_sent: false,
            saw_received: false,
            frames: VecDeque::new(),
            frames_dropped: 0,
            frame_bytes: 0,
            browser_id: String::new(),
            session: from.session.clone(),
            loader: String::new(),
            clock: 0.0,
            changed: 0,
        }
    }
}

/// How many bytes of messages one WebSocket keeps, so that a busy one does
/// not push out every other request.
pub const SOCKET_BYTES: usize = NETWORK_BYTES / 2;

impl Frame {
    fn kept_bytes(&self) -> usize {
        size_of::<Self>() + self.text.as_ref().map_or(0, String::len)
    }
}

/// A read of the network.
#[derive(Debug, Clone)]
pub struct Network {
    /// In the order they last changed.
    pub requests: Vec<Request>,
    pub documents: Vec<Document>,
    /// As for [`Console`], for [`NETWORK_BYTES`].
    pub dropped: u64,
    pub lost: Lost,
    /// How many times capture restarted. A request that began just then may
    /// be missing.
    pub restarts: u64,
    /// Where the browser refused to turn `Network` back on after a restart,
    /// so that newer requests are missing.
    pub stopped: Option<Origin>,
    pub next: u64,
}

impl Request {
    /// The `after` that reads on from this request.
    pub fn cursor(&self) -> u64 {
        self.changed
    }
}

type Kept = Vec<Header>;

fn header_bytes(headers: &[Header]) -> usize {
    headers
        .iter()
        .map(|header| size_of::<Header>() + header.name.len() + header.value.len())
        .sum()
}

/// Which headers of a hop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Sent,
    Received,
}

/// What an event says of a request that began before.
#[derive(Debug)]
enum Update {
    /// The headers really sent, for the first hop without them.
    Sent(Kept),
    /// The headers really received, likewise.
    Received(Kept),
    Answered(Answer),
    Finished {
        timestamp: f64,
        size: u64,
        session: PageSession,
    },
    Failed {
        timestamp: f64,
        failure: Failure,
    },
}

#[derive(Debug)]
struct Answer {
    status: u16,
    status_text: String,
    mime_type: String,
    headers: Kept,
    kind: Option<String>,
    has_extra_info: bool,
    session: PageSession,
}

impl Answer {
    fn of(response: Response, kind: Option<String>, has_extra_info: bool, from: &Arrival) -> Self {
        Self {
            status: response.status,
            status_text: bounded(response.status_text, TEXT_BYTES, from.redact),
            mime_type: bounded(response.mime_type, TEXT_BYTES, from.redact),
            headers: kept(response.headers, from.redact),
            kind,
            has_extra_info,
            session: from.session.clone(),
        }
    }
}

impl Update {
    /// Which of a hop's headers these are, if they are headers.
    fn way(&self) -> Option<Way> {
        match self {
            Self::Sent(_) => Some(Way::Sent),
            Self::Received(_) => Some(Way::Received),
            Self::Answered(_) | Self::Finished { .. } | Self::Failed { .. } => None,
        }
    }

    fn bytes(&self) -> usize {
        match self {
            Self::Sent(headers) | Self::Received(headers) => header_bytes(headers),
            Self::Answered(answer) => {
                answer.status_text.len()
                    + answer.mime_type.len()
                    + answer.kind.as_ref().map_or(0, String::len)
                    + header_bytes(&answer.headers)
            }
            Self::Finished { .. } => 0,
            Self::Failed { failure, .. } => {
                failure.error.len() + failure.blocked.as_ref().map_or(0, String::len)
            }
        }
    }
}

/// An update that came before the hop it is for: the browser sends headers
/// first, and a worker's session may be read before its page's.
#[derive(Debug)]
struct Early {
    browser_id: String,
    update: Update,
}

impl Early {
    fn bytes(&self) -> usize {
        size_of::<Self>() + self.browser_id.len() + self.update.bytes()
    }
}

/// The hops of a request the browser knows by one id: itself, and each
/// redirect it took.
#[derive(Debug, Default)]
struct Hops {
    ids: Vec<RequestId>,
    /// How many hops have their headers; the next ones are for the hop
    /// after them.
    sent: usize,
    received: usize,
}

impl Hops {
    fn filled(&mut self, way: Way) -> &mut usize {
        match way {
            Way::Sent => &mut self.sent,
            Way::Received => &mut self.received,
        }
    }
}

/// A tab's latest requests, within [`NETWORK_BYTES`].
#[derive(Debug, Default)]
pub(super) struct Requests {
    /// In the order of their ids, with none missing between.
    kept: VecDeque<Request>,
    bytes: usize,
    begun: u64,
    dropped: u64,
    /// The last document of which one that has not ended may be missing.
    missed_in: Option<u64>,
    /// Counts changes, so one number says where a read got to.
    changes: u64,
    /// How many restarts there were.
    restarted: u64,
    /// The last place where one failed.
    stopped: Option<Origin>,
    restarts: Restarts,
    hops: HashMap<String, Hops>,
    early: VecDeque<Early>,
    early_bytes: usize,
}

/// Where an event came from, and how to store it.
pub(super) struct Arrival<'a> {
    pub(super) session: &'a PageSession,
    pub(super) origin: &'a Origin,
    pub(super) document: u64,
    pub(super) redact: Redact,
}

impl Requests {
    /// The tab shows document `number`, which `loader` loaded: the requests
    /// that loaded it began while it still showed the one before.
    pub(super) fn navigated(&mut self, loader: &str, number: u64) {
        for request in &mut self.kept {
            if request.loader == loader {
                request.document = number;
            }
        }
    }

    pub(super) fn is_restart_due(&self, session: &PageSession) -> bool {
        self.restarts.is_due(session.session_id())
    }

    /// `session` shows a new document, which `loader` loads.
    pub(super) fn new_document(&mut self, session: &PageSession, loader: &str) {
        self.restarts.new_document(session.session_id());
        self.forget(session, Some(loader), Gap::PageLeft);
    }

    /// `Network` restarted in `session`.
    pub(super) fn restarted(&mut self, session: &PageSession) {
        self.restarted += 1;
        self.restarts.restarted(session.session_id());
        self.gap(session, Gap::Restart);
        for request in &mut self.kept {
            request.bodies_gone |= request.session.session_id() == session.session_id();
        }
    }

    /// `Network` could not be turned back on in the session of `origin`.
    pub(super) fn stopped(&mut self, origin: &Origin) {
        self.stopped = Some(origin.clone());
    }

    /// `session` ended.
    pub(super) fn target_gone(&mut self, session: &PageSession) {
        self.restarts.restarted(session.session_id());
        self.gap(session, Gap::PageLeft);
    }

    /// Notes on every request under way in `session`, all its hops, that
    /// something of it may go unseen.
    pub(super) fn gap(&mut self, session: &PageSession, gap: Gap) {
        self.forget(session, /*kept*/ None, gap);
    }

    /// As [`Requests::gap`], for every request but `kept`.
    fn forget(&mut self, session: &PageSession, kept: Option<&str>, gap: Gap) {
        let session = session.session_id();
        for browser_id in self.restarts.forget_under_way(session, kept) {
            let hops = self.hops.get(&browser_id).map(|hops| hops.ids.clone());
            for id in hops.unwrap_or_default() {
                self.change(id, |request| request.gap = Some(gap));
            }
        }
    }

    /// Those kept, oldest first.
    pub(super) fn iter(&self) -> impl Iterator<Item = &Request> {
        self.kept.iter()
    }

    /// A request of `document` that has not ended was dropped, or may have
    /// begun among events that were lost.
    pub(super) fn may_miss_one_of(&mut self, document: u64) {
        // One of an earlier document may be dropped later.
        self.missed_in = self.missed_in.max(Some(document));
    }

    /// Whether one of `document` that has not ended may be missing.
    pub(super) fn misses_some_of(&self, document: u64) -> bool {
        self.missed_in == Some(document) || self.stopped.is_some()
    }

    pub(super) fn documents(&self) -> impl Iterator<Item = u64> + '_ {
        self.kept.iter().map(|request| request.document)
    }

    pub(super) fn read(&self, after: u64, documents: Vec<Document>, lost: Lost) -> Network {
        let mut requests: Vec<Request> = self
            .kept
            .iter()
            .filter(|request| request.changed > after)
            .cloned()
            .collect();
        requests.sort_by_key(|request| request.changed);
        Network {
            requests,
            documents,
            dropped: self.dropped,
            lost,
            restarts: self.restarted,
            stopped: self.stopped.clone(),
            next: self.changes,
        }
    }

    /// Why the last hop of the request `loader` loads its document with failed.
    pub(super) fn document_failure(&self, loader: &str) -> Option<String> {
        let mut newest_first = self.kept.iter().rev();
        let request = newest_first.find(|request| request.loader == loader)?;
        Some(request.failure.as_ref()?.error.clone())
    }

    pub(super) fn get(&self, id: RequestId) -> Option<Request> {
        self.kept.iter().find(|request| request.id == id).cloned()
    }

    /// Takes in `event` if it is about the network. Counts one it cannot
    /// read in `unreadable`.
    pub(super) fn event(&mut self, event: &Event, from: &Arrival, unreadable: &mut u64) {
        let lost = unreadable;
        if !event.method.starts_with("Network.") {
            return;
        }
        if let Some(sent) = read::<RequestWillBeSent>(event, lost) {
            self.began(sent, from);
        } else if let Some(extra) = read::<RequestWillBeSentExtraInfo>(event, lost) {
            let headers = kept(extra.headers, from.redact);
            self.update(extra.request_id, Update::Sent(headers));
        } else if let Some(extra) = read::<ResponseReceivedExtraInfo>(event, lost) {
            let headers = kept(extra.headers, from.redact);
            self.update(extra.request_id, Update::Received(headers));
        } else if let Some(received) = read::<ResponseReceived>(event, lost) {
            let answer = Answer::of(
                received.response,
                received.kind,
                received.has_extra_info,
                from,
            );
            self.update(received.request_id, Update::Answered(answer));
        } else if let Some(finished) = read::<LoadingFinished>(event, lost) {
            let update = Update::Finished {
                timestamp: finished.timestamp,
                size: finished.encoded_data_length.max(0.0) as u64,
                session: from.session.clone(),
            };
            self.update(finished.request_id, update);
        } else if let Some(failed) = read::<LoadingFailed>(event, lost) {
            let cors = failed.cors_error_status.map(|status| status.cors_error);
            let failure = Failure {
                error: bounded(failed.error_text, TEXT_BYTES, from.redact),
                blocked: failed.blocked_reason.or(cors),
            };
            let update = Update::Failed {
                timestamp: failed.timestamp,
                failure,
            };
            self.update(failed.request_id, update);
        } else {
            self.socket_event(event, from, lost);
        }
    }

    fn socket_event(&mut self, event: &Event, from: &Arrival, lost: &mut u64) {
        if let Some(created) = read::<WebSocketCreated>(event, lost) {
            let request = Request {
                method: "GET".to_owned(),
                url: bounded(created.url, TEXT_BYTES, from.redact),
                kind: "WebSocket".to_owned(),
                started: now(),
                ..Request::blank(from)
            };
            self.add(created.request_id, request);
        } else if let Some(sent) = read::<WebSocketWillSendHandshakeRequest>(event, lost) {
            let headers = kept(sent.request.headers, from.redact);
            self.change_latest(&sent.request_id, |request| {
                request.request_headers = headers;
                request.started = sent.wall_time * 1000.0;
                request.clock = sent.timestamp;
            });
        } else if let Some(received) = read::<WebSocketHandshakeResponseReceived>(event, lost) {
            let answer = Answer::of(
                received.response,
                /*kind*/ None,
                /*has_extra_info*/ false,
                from,
            );
            self.update(received.request_id, Update::Answered(answer));
        } else if let Some(WebSocketFrameSent(frame)) = read(event, lost) {
            self.frame(frame, /*sent*/ true, from.redact);
        } else if let Some(WebSocketFrameReceived(frame)) = read(event, lost) {
            self.frame(frame, /*sent*/ false, from.redact);
        } else if let Some(error) = read::<WebSocketFrameError>(event, lost) {
            self.change_latest(&error.request_id, |request| {
                request.failure = Some(Failure {
                    error: bounded(error.error_message, TEXT_BYTES, from.redact),
                    blocked: None,
                });
            });
        } else if let Some(closed) = read::<WebSocketClosed>(event, lost) {
            self.restarts.ended(&closed.request_id);
            self.change_latest(&closed.request_id, |request| request.end(closed.timestamp));
        }
    }

    fn frame(&mut self, event: WebSocketFrameEvent, sent: bool, redact: Redact) {
        const TEXT: f64 = 1.0;
        let payload = event.response.payload_data;
        let frame = Frame {
            sent,
            bytes: payload.len(),
            text: (event.response.opcode == TEXT).then(|| bounded(payload, TEXT_BYTES, redact)),
        };
        self.change_latest(&event.request_id, |request| {
            request.frame_bytes += frame.kept_bytes();
            request.frames.push_back(frame);
            while request.frame_bytes > SOCKET_BYTES {
                let oldest = request.frames.pop_front().expect("they have bytes");
                request.frame_bytes -= oldest.kept_bytes();
                request.frames_dropped += 1;
            }
        });
    }

    fn began(&mut self, sent: RequestWillBeSent, from: &Arrival) {
        if let Some(response) = sent.redirect_response {
            if self.latest(&sent.request_id).is_none() {
                // Kept again, so that the headers of this hop do not land on
                // the next one.
                let request = Request {
                    method: "?".to_owned(),
                    url: bounded(response.url.clone(), TEXT_BYTES, from.redact),
                    kind: sent.kind.clone().unwrap_or_else(|| "Other".to_owned()),
                    started: sent.wall_time * 1000.0,
                    gap: Some(Gap::Beginning),
                    ..Request::blank(from)
                };
                self.add(sent.request_id.clone(), request);
            }
            let has_extra_info = sent.redirect_has_extra_info;
            let answer = Answer::of(response, /*kind*/ None, has_extra_info, from);
            if let Some(id) = self.latest(&sent.request_id) {
                self.change(id, |request| {
                    request.update(Update::Answered(answer));
                    request.redirected = true;
                    request.end(sent.timestamp);
                });
            }
            if !has_extra_info {
                if let Some(hops) = self.hops.get_mut(&sent.request_id) {
                    hops.sent = hops.sent.max(hops.ids.len());
                    hops.received = hops.received.max(hops.ids.len());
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
            method: bounded(sent.request.method, TEXT_BYTES, from.redact),
            url: bounded(sent.request.url, TEXT_BYTES, from.redact),
            kind: sent.kind.unwrap_or_else(|| "Other".to_owned()),
            request_headers: kept(sent.request.headers, from.redact),
            has_body: sent.request.has_post_data,
            started: sent.wall_time * 1000.0,
            clock: sent.timestamp,
            loader,
            ..Request::blank(from)
        };
        self.add(sent.request_id, request);
    }

    fn add(&mut self, browser_id: String, mut request: Request) {
        self.begun += 1;
        self.changes += 1;
        request.id = RequestId(self.begun);
        request.changed = self.changes;
        let hops = self.hops.entry(browser_id.clone()).or_default();
        hops.ids.push(request.id);
        self.restarts
            .began(&browser_id, request.session.session_id());
        request.browser_id = browser_id.clone();
        self.bytes += request.bytes();
        self.kept.push_back(request);
        self.make_room();
        if self
            .early
            .iter()
            .any(|early| early.browser_id == browser_id)
        {
            let (waiting, others): (VecDeque<_>, _) = std::mem::take(&mut self.early)
                .into_iter()
                .partition(|early| early.browser_id == browser_id);
            self.early = others;
            for early in waiting {
                self.early_bytes -= early.bytes();
                // What is for a later hop waits again.
                self.update(early.browser_id, early.update);
            }
        }
    }

    /// Applies `update` to the hop of `browser_id` it is for, now or once
    /// that begins.
    fn update(&mut self, browser_id: String, update: Update) {
        match &update {
            Update::Answered(answer) => {
                self.restarts
                    .went_on(&browser_id, answer.session.session_id());
            }
            Update::Finished { .. } | Update::Failed { .. } => self.restarts.ended(&browser_id),
            Update::Sent(_) | Update::Received(_) => {}
        }
        let hop = self.hops.get_mut(&browser_id).and_then(|hops| {
            let Some(way) = update.way() else {
                return hops.ids.last().copied();
            };
            let hop = *hops.filled(way);
            if hop < hops.ids.len() {
                *hops.filled(way) += 1;
            }
            hops.ids.get(hop).copied()
        });
        if let Some(id) = hop {
            self.change(id, |request| request.update(update));
            return;
        }
        let early = Early { browser_id, update };
        self.early_bytes += early.bytes();
        self.early.push_back(early);
        while self.early_bytes > EARLY_BYTES {
            let oldest = self.early.pop_front().expect("they have bytes");
            self.early_bytes -= oldest.bytes();
        }
    }

    fn latest(&self, browser_id: &str) -> Option<RequestId> {
        self.hops.get(browser_id)?.ids.last().copied()
    }

    fn change_latest(&mut self, browser_id: &str, change: impl FnOnce(&mut Request)) {
        if let Some(id) = self.latest(browser_id) {
            self.change(id, change);
        }
    }

    /// Changes request `id`, if it is still kept.
    fn change(&mut self, id: RequestId, change: impl FnOnce(&mut Request)) {
        let Some(first) = self.kept.front().map(|request| request.id.0) else {
            return;
        };
        let index = id.0.checked_sub(first).map(|index| index as usize);
        let Some(request) = index.and_then(|index| self.kept.get_mut(index)) else {
            return;
        };
        self.changes += 1;
        self.bytes -= request.bytes();
        change(request);
        request.changed = self.changes;
        self.bytes += request.bytes();
        self.make_room();
    }

    fn make_room(&mut self) {
        while self.bytes > NETWORK_BYTES {
            let oldest = self.kept.pop_front().expect("they have bytes");
            self.bytes -= oldest.bytes();
            self.dropped += 1;
            if oldest.is_under_way() {
                self.may_miss_one_of(oldest.document);
            }
            if self.latest(&oldest.browser_id) == Some(oldest.id) {
                self.hops.remove(&oldest.browser_id);
            }
        }
    }
}

fn kept(headers: Headers, redact: Redact) -> Kept {
    headers
        .into_iter()
        .map(|(name, value)| {
            let value = match value {
                serde_json::Value::String(value) => value,
                other => other.to_string(),
            };
            let whole = value.len();
            Header {
                name: bounded(name, TEXT_BYTES, redact),
                value: cut(value, TEXT_BYTES, redact),
                // Noted apart, as the value is redacted again by its name.
                cut_from: (whole > TEXT_BYTES).then_some(whole),
            }
        })
        .collect()
}

#[cfg(test)]
#[path = "requests_tests.rs"]
mod tests;
