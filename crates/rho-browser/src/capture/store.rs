//! What a tab's capture keeps: its documents, its latest console entries
//! ([`console`](super::console)) and its latest requests
//! ([`requests`](super::requests)), each within a number of bytes. Every
//! text a page supplies is cut where it comes in, so those bytes are all
//! there is, and what is let go of is counted.

use super::console::{Console, Entries, Report};
use super::requests::{Arrival, Gap, Network, Request, RequestId, Requests};
use super::under_way::UnderWay;
use super::Redact;
use crate::cdp::log::{EntryAdded, MessageAdded};
use crate::cdp::page::FrameNavigated;
use crate::cdp::target::TargetInfo;
use crate::cdp::EventKind;
use crate::connection::json;
use crate::{Event, PageSession};
use std::collections::BTreeSet;
use std::time::{SystemTime, UNIX_EPOCH};

/// How many bytes one message, URL, header or WebSocket message may take; a
/// longer one is redacted, then cut. Chosen, not measured: no one of them can
/// take more than a sixteenth of what a tab keeps of its console.
pub const TEXT_BYTES: usize = 16 * 1024;

/// As [`TEXT_BYTES`], for the URL of a frame or worker, which each of its
/// entries and requests repeats.
pub(super) const ORIGIN_BYTES: usize = 1024;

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
    /// A cross-site frame, by the URL it showed then.
    Frame(String),
    /// A worker, by its script's URL.
    Worker(String),
}

impl Origin {
    pub(super) fn of(target: &TargetInfo, redact: Redact) -> Self {
        let url = bounded(target.url.clone(), ORIGIN_BYTES, redact);
        if target.kind == "iframe" {
            Self::Frame(url)
        } else {
            Self::Worker(url)
        }
    }

    pub(super) fn bytes(&self) -> usize {
        match self {
            Self::Page => 0,
            Self::Frame(url) | Self::Worker(url) => url.len(),
        }
    }
}

/// What never reached the store, since the tab opened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Lost {
    /// How many times events came faster than capture read them, and an
    /// unknown number was lost.
    pub lagged: u64,
    /// How many events were not as the protocol describes them.
    pub unreadable: u64,
}

#[derive(Debug)]
pub(super) struct Store {
    redact: Redact,
    /// The current one is last.
    documents: Vec<Document>,
    entries: Entries,
    /// What the tab requested, which also counts towards restarts.
    pub(super) requests: Requests,
    lost: Lost,
}

impl Store {
    pub(super) fn new(redact: Redact) -> Self {
        let blank = Document {
            number: 0,
            url: "about:blank".to_owned(),
        };
        Self {
            redact,
            documents: vec![blank],
            entries: Entries::default(),
            requests: Requests::default(),
            lost: Lost::default(),
        }
    }

    pub(super) fn redact(&self) -> Redact {
        self.redact
    }

    /// Events of `session` were lost.
    pub(super) fn lagged(&mut self, session: &PageSession) {
        self.lost.lagged += 1;
        self.requests.gap(session, Gap::Lag);
        self.requests.may_miss_one_of(self.current());
    }

    /// Takes in `event` from `session`, whose page script's reports start
    /// with `marker`. `last` is the session's last report. A frame's `origin`
    /// follows it to each page it shows: the browser attaches to the frame
    /// before it has any.
    pub(super) fn event(
        &mut self,
        event: &Event,
        session: &PageSession,
        origin: &mut Origin,
        marker: &str,
        last: &mut Option<Report>,
    ) {
        let document = self.current();
        let redact = self.redact;
        let unreadable = &mut self.lost.unreadable;
        if let Some(MessageAdded { message }) = read(event, unreadable) {
            match message.text.strip_prefix(marker) {
                None => self.entries.message(message, document, origin, redact),
                Some(report) => match json::decode::<Report>(report.as_bytes()) {
                    Ok(report) => {
                        if report.is_new(last) {
                            self.entries.exception(report, document, origin, redact);
                        }
                    }
                    Err(_) => *unreadable += 1,
                },
            }
        } else if let Some(EntryAdded { entry }) = read(event, unreadable) {
            self.entries.browser_entry(entry, document, origin, redact);
        } else if let Some(FrameNavigated { frame }) = read(event, unreadable) {
            // The next report is about another document.
            *last = None;
            // A target's id is its root frame's.
            if frame.id.as_str() == session.target_id().as_str() {
                self.requests.new_document(session, &frame.loader_id);
                if let Origin::Frame(url) = origin {
                    *url = bounded(frame.url.clone(), ORIGIN_BYTES, redact);
                }
            }
            if *origin == Origin::Page && frame.parent_id.is_none() {
                self.navigated(frame.url, &frame.loader_id);
            }
        } else {
            let from = Arrival {
                session,
                origin,
                document,
                redact,
            };
            self.requests.event(event, &from, unreadable);
        }
    }

    fn current(&self) -> u64 {
        self.documents.last().expect("never empty").number
    }

    /// The tab's main frame shows a new document. Forgets those nothing kept
    /// belongs to.
    fn navigated(&mut self, url: String, loader: &str) {
        let number = self.current() + 1;
        self.requests.navigated(loader, number);
        let used: BTreeSet<u64> = self
            .entries
            .documents()
            .chain(self.requests.documents())
            .collect();
        self.documents
            .retain(|document| used.contains(&document.number));
        self.documents.push(Document {
            number,
            url: bounded(url, ORIGIN_BYTES, self.redact),
        });
    }

    pub(super) fn console(&self, after: u64) -> Console {
        self.entries.read(after, self.documents.clone(), self.lost)
    }

    pub(super) fn network(&self, after: u64) -> Network {
        self.requests.read(after, self.documents.clone(), self.lost)
    }

    pub(super) fn under_way(&self) -> UnderWay {
        UnderWay::of(&self.requests, self.current())
    }

    pub(super) fn document_failure(&self, loader: &str) -> Option<String> {
        self.requests.document_failure(loader)
    }

    pub(super) fn request(&self, id: RequestId) -> Option<Request> {
        self.requests.get(id)
    }
}

/// `event` as an `E`, or `None` when it is another event, or not as the
/// protocol describes an `E`, which counts in `unreadable`.
pub(super) fn read<E: EventKind>(event: &Event, unreadable: &mut u64) -> Option<E> {
    match event.parse::<E>()? {
        Ok(event) => Some(event),
        Err(error) => {
            tracing::debug!(%error, "capture could not read an event");
            *unreadable += 1;
            None
        }
    }
}

/// `text`, redacted and cut if it is longer than `limit` bytes, which it
/// then says.
pub(super) fn bounded(text: String, limit: usize, redact: Redact) -> String {
    let whole = text.len();
    let mut text = cut(text, limit, redact);
    if whole > limit {
        text.push_str(&format!(
            " [cut: {whole} bytes, over the {limit} rho keeps of one]"
        ));
    }
    text
}

/// As [`bounded`], for a caller that notes the cut itself.
pub(super) fn cut(text: String, limit: usize, redact: Redact) -> String {
    if text.len() <= limit {
        return text;
    }
    let mut text = redacted_for(&text, limit, redact).text;
    text.truncate(whole_words(&text, limit));
    text
}

/// What [`redacted_for`] returns.
pub struct Redacted {
    pub text: String,
    /// Whether the end was left out.
    pub is_cut: bool,
}

/// `text` redacted, for a caller that then shows at most `limit` bytes of
/// it. Only the start of a far longer text is redacted and returned, so that
/// a huge one costs no more than a long one.
pub fn redacted_for(text: &str, limit: usize, redact: Redact) -> Redacted {
    /// How much is redacted, as a multiple of `limit`: masks are shorter
    /// than what they hide, so more than `limit` is needed to fill it.
    const REDACTED: usize = 4;
    /// How much of the end is left out when only the start was redacted.
    /// The secret there may be cut short of what gives it away, as the `@`
    /// after a URL's password does. Tags and URLs longer than this are rare.
    const UNSURE: usize = 1024;
    let end = whole_words(text, REDACTED * limit);
    let mut redacted = redact(&text[..end]);
    let is_cut = end < text.len();
    if is_cut {
        let sure = redacted.len().saturating_sub(UNSURE);
        redacted.truncate(whole_words(&redacted, sure));
    }
    Redacted {
        text: redacted,
        is_cut,
    }
}

/// Where to cut `text` so that at most `limit` bytes stay and no word is cut
/// in two: part of a secret would no longer be known as one.
pub fn whole_words(text: &str, limit: usize) -> usize {
    if text.len() <= limit {
        return text.len();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let in_word = |c: char| c.is_alphanumeric() || "._~+/=-".contains(c);
    if text[end..].starts_with(in_word) {
        text[..end].trim_end_matches(in_word).len()
    } else {
        end
    }
}

pub(super) fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64() * 1000.0)
}
