//! The requests a tab's capture keeps.

use super::store::{bounded, now, read, Document, Lost, Origin, TEXT_BYTES};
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

/// How many bytes of headers wait for the request they are for, which the
/// browser may announce after them. Headers of a request already dropped
/// wait in vain, until newer ones push them out.
const EARLY_BYTES: usize = NETWORK_BYTES;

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

/// Whether capture restarted since a request began, as
/// [`RESTART_AFTER`](super::RESTART_AFTER) says. The browser has let go of
/// its bodies then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restarted {
    No,
    /// After it had ended.
    Since,
    /// While it was under way, so that something about it, such as its end,
    /// may have gone unseen.
    Meanwhile,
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
    pub restarted: Restarted,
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

    fn headers(&mut self, way: Way) -> &mut Kept {
        match way {
            Way::Sent => &mut self.request_headers,
            Way::Received => &mut self.response_headers,
        }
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
            took: None,
            redirected: false,
            restarted: Restarted::No,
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
    pub next: u64,
}

impl Request {
    /// The `after` that reads on from this request.
    pub fn cursor(&self) -> u64 {
        self.changed
    }
}

/// Headers as kept: redacted if long, and cut.
type Kept = Vec<(String, String)>;

fn header_bytes(headers: &[(String, String)]) -> usize {
    headers
        .iter()
        .map(|(name, value)| name.len() + value.len() + 2 * size_of::<String>())
        .sum()
}

/// Which headers of a hop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Sent,
    Received,
}

/// Headers that came before the hop they are for.
#[derive(Debug)]
struct Early {
    browser_id: String,
    way: Way,
    headers: Kept,
}

impl Early {
    fn bytes(&self) -> usize {
        size_of::<Self>() + self.browser_id.len() + header_bytes(&self.headers)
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
    /// Counts changes, so one number says where a read got to.
    changes: u64,
    restarts: u64,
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

    pub(super) fn restarted(&mut self, session: &PageSession) {
        self.restarts += 1;
        for request in &mut self.kept {
            if request.session.session_id() != session.session_id() {
                continue;
            }
            if request.took.is_none() {
                request.restarted = Restarted::Meanwhile;
            } else if request.restarted == Restarted::No {
                request.restarted = Restarted::Since;
            }
        }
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
            restarts: self.restarts,
            next: self.changes,
        }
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
            self.extra(extra.request_id, Way::Sent, extra.headers, from.redact);
        } else if let Some(extra) = read::<ResponseReceivedExtraInfo>(event, lost) {
            self.extra(extra.request_id, Way::Received, extra.headers, from.redact);
        } else if let Some(received) = read::<ResponseReceived>(event, lost) {
            let Some(id) = self.latest(&received.request_id) else {
                return;
            };
            self.answered(id, received.response, from.redact);
            self.change(id, |request| {
                request.session = from.session.clone();
                if let Some(kind) = received.kind {
                    request.kind = kind;
                }
            });
        } else if let Some(finished) = read::<LoadingFinished>(event, lost) {
            self.change_latest(&finished.request_id, |request| {
                request.size = Some(finished.encoded_data_length.max(0.0) as u64);
                request.took = Some((finished.timestamp - request.clock) * 1000.0);
                request.session = from.session.clone();
            });
        } else if let Some(failed) = read::<LoadingFailed>(event, lost) {
            let cors = failed.cors_error_status.map(|status| status.cors_error);
            self.change_latest(&failed.request_id, |request| {
                request.took = Some((failed.timestamp - request.clock) * 1000.0);
                request.failure = Some(Failure {
                    error: bounded(failed.error_text, TEXT_BYTES, from.redact),
                    blocked: failed.blocked_reason.or(cors),
                });
            });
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
            if let Some(id) = self.latest(&received.request_id) {
                self.answered(id, received.response, from.redact);
            }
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
            self.change_latest(&closed.request_id, |request| {
                if request.clock > 0.0 {
                    request.took = Some((closed.timestamp - request.clock) * 1000.0);
                }
            });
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
            if let Some(id) = self.latest(&sent.request_id) {
                self.answered(id, response, from.redact);
                self.change(id, |request| {
                    request.redirected = true;
                    request.took = Some((sent.timestamp - request.clock) * 1000.0);
                });
            }
            if !sent.redirect_has_extra_info {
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
        let hop = hops.ids.len();
        hops.ids.push(request.id);
        for way in [Way::Sent, Way::Received] {
            let filled = hops.filled(way);
            if *filled != hop {
                continue;
            }
            let waiting = self
                .early
                .iter()
                .position(|early| early.way == way && early.browser_id == browser_id);
            if let Some(early) = waiting.and_then(|index| self.early.remove(index)) {
                self.early_bytes -= early.bytes();
                *filled += 1;
                *request.headers(way) = early.headers;
            }
        }
        request.browser_id = browser_id;
        self.bytes += request.bytes();
        self.kept.push_back(request);
        self.make_room();
    }

    /// The headers really sent or received, for the first hop of
    /// `browser_id` that has none yet, now or once it begins.
    fn extra(&mut self, browser_id: String, way: Way, headers: Headers, redact: Redact) {
        let headers = kept(headers, redact);
        if let Some(hops) = self.hops.get_mut(&browser_id) {
            let hop = *hops.filled(way);
            if let Some(id) = hops.ids.get(hop).copied() {
                *hops.filled(way) += 1;
                self.change(id, |request| *request.headers(way) = headers);
                return;
            }
        }
        let early = Early {
            browser_id,
            way,
            headers,
        };
        self.early_bytes += early.bytes();
        self.early.push_back(early);
        while self.early_bytes > EARLY_BYTES {
            let oldest = self.early.pop_front().expect("they have bytes");
            self.early_bytes -= oldest.bytes();
        }
    }

    fn answered(&mut self, id: RequestId, response: Response, redact: Redact) {
        let headers = kept(response.headers, redact);
        self.change(id, |request| {
            request.status = Some(response.status);
            request.status_text = bounded(response.status_text, TEXT_BYTES, redact);
            request.mime_type = bounded(response.mime_type, TEXT_BYTES, redact);
            // The extra info has all of them, and may have come first.
            if request.response_headers.is_empty() {
                request.response_headers = headers;
            }
        });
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
            let name = bounded(name, TEXT_BYTES, redact);
            (name, bounded(value, TEXT_BYTES, redact))
        })
        .collect()
}

#[cfg(test)]
#[path = "requests_tests.rs"]
mod tests;
