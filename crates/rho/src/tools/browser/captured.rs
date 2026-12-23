//! `read_console` and `read_network`: what a tab logged and requested since
//! it opened, with credentials hidden and everything left out named.

use super::calls::Reply;
use super::redact;
use super::tabs::{answer, execution, OpenTab};
use super::text::{self, one_line};
use rho_browser::capture::{
    Console, Document, Entry, Frame, Level, Network, Origin, Place, Request, RequestId, Source,
    TabCapture, CONSOLE_BYTES, NETWORK_BYTES, REPLAY_LIMIT, TEXT_BYTES,
};
use rho_browser::cdp::runtime::ExceptionThrown;
use rho_sdk::tool::ToolError;

/// Which console entries to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ConsoleFilter {
    /// This level and worse.
    pub(super) level: Level,
    pub(super) text: Option<String>,
    pub(super) after: u64,
    pub(super) stacks: bool,
}

/// Which requests to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum NetworkQuery {
    List {
        failed: bool,
        kind: Option<String>,
        text: Option<String>,
        after: u64,
    },
    One(RequestId),
}

/// How much of a reply is left for its last notes, such as where to read on.
const NOTES_BYTES: usize = 1024;

/// How long one message or URL may be in a list. The request or a narrower
/// filter does not show more of a message, so it is as long as capture
/// keeps, and a URL's rest is in its request's own reply.
const LISTED_URL: usize = 300;

/// What the tab logged, oldest first, as `filter` asks.
pub(super) async fn console(
    open: &mut OpenTab,
    filter: &ConsoleFilter,
    limit: usize,
) -> Result<Reply, ToolError> {
    let capture = captured(open)?;
    let stacks = if filter.stacks {
        let read = answer(capture.stacks()).await;
        Some(read.map_err(|error| execution(format!("could not read the stacks: {error}")))?)
    } else {
        None
    };
    let console = capture.console(filter.after);
    let url = open.url().await;
    let mut body = console_text(
        &console,
        filter,
        limit / if stacks.is_some() { 2 } else { 1 },
    );
    if let Some((thrown, replayed)) = &stacks {
        let left = limit.saturating_sub(body.len() + NOTES_BYTES);
        body.push_str("\n\n");
        body.push_str(&stacks_text(thrown, *replayed, left));
    }
    Ok(Reply::text(text::framed(&url, &body)))
}

/// The tab's requests, or one of them, as `query` asks.
pub(super) async fn network(
    open: &mut OpenTab,
    query: &NetworkQuery,
    limit: usize,
) -> Result<Reply, ToolError> {
    let capture = captured(open)?;
    let url = open.url().await;
    let body = match query {
        NetworkQuery::List { after, .. } => network_text(&capture.network(*after), query, limit),
        NetworkQuery::One(id) => {
            let request = capture.request(*id).ok_or_else(|| {
                execution(format!(
                    "There is no request {}. rho keeps the latest {NETWORK_BYTES} bytes of a tab's requests; list them with read_network.",
                    id.0
                ))
            })?;
            one_request(&capture, &request, limit).await
        }
    };
    Ok(Reply::text(text::framed(&url, &body)))
}

fn captured(open: &OpenTab) -> Result<TabCapture, ToolError> {
    open.capture.clone().ok_or_else(|| {
        execution("This tab's console and network were not captured: the browser did not start capture. Open a new tab to try again.")
    })
}

/// Lines within a number of bytes, which stop at the first that does not
/// fit.
struct Lines {
    text: String,
    limit: usize,
    /// The document the last line belongs to.
    document: Option<u64>,
}

impl Lines {
    fn new(limit: usize) -> Self {
        Self {
            text: String::new(),
            limit: limit.saturating_sub(NOTES_BYTES),
            document: None,
        }
    }

    /// Adds `line`, of `document`, under a heading when the last line was of
    /// another, or returns `false` when it does not fit.
    fn push(&mut self, document: u64, documents: &[Document], line: &str) -> bool {
        let heading = if self.document == Some(document) {
            String::new()
        } else {
            let url = documents
                .iter()
                .find(|known| known.number == document)
                .map_or_else(String::new, |known| shown(&known.url, LISTED_URL));
            let last = documents.last().is_some_and(|last| last.number == document);
            let current = if last { ", the current one" } else { "" };
            format!("Document {document}{current}: {url}\n")
        };
        if self.text.len() + heading.len() + line.len() + 1 > self.limit {
            return false;
        }
        self.document = Some(document);
        self.text.push_str(&heading);
        self.text.push_str(line);
        self.text.push('\n');
        true
    }
}

fn console_text(console: &Console, filter: &ConsoleFilter, limit: usize) -> String {
    let mut lines = Lines::new(limit);
    let mut hidden = 0;
    let mut next = console.next;
    let mut unshown = 0;
    let mut cut = false;
    for entry in &console.entries {
        let line = entry_line(entry);
        if entry.level < filter.level || !matches(&line, filter.text.as_deref()) {
            hidden += 1;
        } else if cut || !lines.push(entry.document, &console.documents, &line) {
            if !cut {
                next = entry.number - 1;
            }
            cut = true;
            unshown += 1;
        }
    }
    if lines.text.is_empty() && !cut {
        lines.text.push_str("No console entries match.\n");
    }
    notes(
        &mut lines.text,
        &Missing {
            what: "entries",
            dropped: console.dropped,
            kept: CONSOLE_BYTES,
            lagged: console.lagged,
            hidden,
            unshown,
            limit,
            next,
        },
    );
    lines.text
}

/// What a read leaves out.
struct Missing {
    what: &'static str,
    dropped: u64,
    /// The bytes a tab keeps.
    kept: usize,
    lagged: u64,
    /// How many the filters hide.
    hidden: usize,
    /// How many did not fit in the reply.
    unshown: usize,
    limit: usize,
    next: u64,
}

fn notes(text: &mut String, missing: &Missing) {
    let what = missing.what;
    if missing.dropped > 0 {
        text.push_str(&format!(
            "[{} older {what} were dropped since the tab opened: rho keeps the latest {} bytes of them for a tab.]\n",
            missing.dropped, missing.kept
        ));
    }
    if missing.lagged > 0 {
        text.push_str(&format!(
            "[Events were lost {} times: they came faster than rho read them, more than {} waiting. An unknown number of {what} is missing.]\n",
            missing.lagged,
            rho_browser::EVENT_BUFFER
        ));
    }
    if missing.hidden > 0 {
        text.push_str(&format!(
            "[{} more {what} do not match the filters.]\n",
            missing.hidden
        ));
    }
    if missing.unshown > 0 {
        text.push_str(&format!(
            "[Cut at {} bytes, the most one read returns: {} more {what} match. Read on with after: {}.]",
            missing.limit, missing.unshown, missing.next
        ));
    } else {
        text.push_str(&format!(
            "[For only what is new, use after: {}.]",
            missing.next
        ));
    }
}

/// Whether `line`, as shown, has `wanted` in it: secrets stay hidden from a
/// search as well.
fn matches(line: &str, wanted: Option<&str>) -> bool {
    wanted.is_none_or(|wanted| line.to_lowercase().contains(&wanted.to_lowercase()))
}

/// Page-supplied `text`, redacted, on one line of at most `limit`
/// characters. A line break shows as `\n`, so no text can pass for a line
/// of its own.
fn shown(text: &str, limit: usize) -> String {
    let redacted = redact::text(text)
        .replace("\r\n", "\\n")
        .replace(['\n', '\r'], "\\n")
        .replace('\t', " ");
    let length = redacted.chars().count();
    let line = one_line(&redacted, limit);
    if length > limit {
        format!("{line}… [cut: {limit} of {length} characters]")
    } else {
        line
    }
}

fn entry_line(entry: &Entry) -> String {
    let level = match entry.level {
        Level::Debug => "debug",
        Level::Info => "info",
        Level::Warning => "warning",
        Level::Error => "error",
    };
    let source = match &entry.source {
        Source::Console => String::new(),
        Source::Exception => " exception".to_owned(),
        Source::Rejection => " unhandled rejection".to_owned(),
        Source::Browser(about) => format!(" browser/{}", shown(about, 40)),
    };
    let message = match (&entry.source, entry.text.as_str()) {
        (Source::Rejection, "") => {
            "(the reason is an object rho did not read, which the page could notice)".to_owned()
        }
        (_, text) => shown(text, 2 * TEXT_BYTES),
    };
    let at = entry
        .at
        .as_ref()
        .map_or_else(String::new, |at| format!(" ({})", place(at)));
    format!(
        "{} {level}{source}{}: {message}{at}",
        clock(entry.time),
        origin(&entry.origin)
    )
}

fn place(at: &Place) -> String {
    let url = shown(&at.url, LISTED_URL);
    match at.column {
        Some(column) => format!("{url}:{}:{column}", at.line),
        None => format!("{url}:{}", at.line),
    }
}

fn origin(origin: &Origin) -> String {
    match origin {
        Origin::Page => String::new(),
        Origin::Frame(url) => format!(" in frame {}", shown(url, LISTED_URL)),
        Origin::Worker(url) => format!(" in worker {}", shown(url, LISTED_URL)),
    }
}

/// `time`, milliseconds since the Unix epoch, as UTC time of day.
fn clock(time: f64) -> String {
    chrono::DateTime::from_timestamp_millis(time as i64)
        .map_or_else(String::new, |time| time.format("%H:%M:%S%.3fZ").to_string())
}

fn stacks_text(thrown: &[ExceptionThrown], replayed: usize, limit: usize) -> String {
    let mut text = String::from(
        "Stacks of the exceptions and unhandled rejections in the documents the tab shows now:\n",
    );
    let mut left = 0;
    for exception in thrown {
        let details = &exception.exception_details;
        let description = details
            .exception
            .as_ref()
            .and_then(|value| value.description.as_deref())
            .unwrap_or_default();
        let mut lines = description.lines();
        let mut stack = format!(
            "{} {} {}",
            clock(exception.timestamp),
            shown(&details.text, LISTED_URL),
            shown(lines.next().unwrap_or_default(), TEXT_BYTES),
        );
        if let (Some(url), Some(line)) = (&details.url, details.line_number) {
            let at = Place {
                url: url.clone(),
                line: u32::try_from(line + 1).unwrap_or(1),
                column: details
                    .column_number
                    .and_then(|column| u32::try_from(column + 1).ok()),
            };
            stack.push_str(&format!(" ({})", place(&at)));
        }
        stack.push('\n');
        for line in lines {
            stack.push_str(&format!("    {}\n", shown(line.trim(), LISTED_URL)));
        }
        if left > 0 || text.len() + stack.len() > limit {
            left += 1;
        } else {
            text.push_str(&stack);
        }
    }
    if thrown.is_empty() {
        text.push_str("None.\n");
    }
    if left > 0 {
        text.push_str(&format!("[{left} more did not fit in this read.]\n"));
    }
    if replayed >= REPLAY_LIMIT {
        text.push_str(&format!(
            "[The browser keeps the last {REPLAY_LIMIT} messages and exceptions of a document, so older stacks are gone.]\n"
        ));
    }
    text.truncate(text.trim_end().len());
    text
}

fn network_text(network: &Network, query: &NetworkQuery, limit: usize) -> String {
    let NetworkQuery::List {
        failed, kind, text, ..
    } = query
    else {
        unreachable!("one request has a reply of its own")
    };
    let mut lines = Lines::new(limit);
    let mut hidden = 0;
    let mut unshown = 0;
    let mut next = network.next;
    let mut cut_at = None;
    let mut last_shown = None;
    for request in &network.requests {
        let line = request_line(request);
        let wanted = (!failed || request.is_failed())
            && kind
                .as_ref()
                .is_none_or(|kind| kind.eq_ignore_ascii_case(&request.kind))
            && matches(&line, text.as_deref());
        if !wanted {
            hidden += 1;
        } else if cut_at.is_some() || !lines.push(request.document, &network.documents, &line) {
            cut_at.get_or_insert(last_shown.unwrap_or(request.cursor().saturating_sub(1)));
            unshown += 1;
        } else {
            last_shown = Some(request.cursor());
        }
    }
    if let Some(cut_at) = cut_at {
        next = cut_at;
    }
    if lines.text.is_empty() && cut_at.is_none() {
        lines.text.push_str("No requests match.\n");
    }
    notes(
        &mut lines.text,
        &Missing {
            what: "requests",
            dropped: network.dropped,
            kept: NETWORK_BYTES,
            lagged: network.lagged,
            hidden,
            unshown,
            limit,
            next,
        },
    );
    lines.text
}

fn request_line(request: &Request) -> String {
    let size = request
        .size
        .map_or_else(String::new, |size| format!(" {size} B"));
    let took = request
        .took
        .map_or_else(String::new, |took| format!(" {took:.0} ms"));
    format!(
        "{} {} {} {}{size}{took}{} {}",
        request.id.0,
        shown(&request.method, 40),
        outcome(request),
        shown(&request.kind, 40).to_lowercase(),
        origin(&request.origin),
        shown(&request.url, LISTED_URL)
    )
}

/// A request's status and, when it failed, why.
fn outcome(request: &Request) -> String {
    let status = request.status.map(|status| status.to_string());
    let failure = request.failure.as_ref().map(|failure| {
        let blocked = failure
            .blocked
            .as_ref()
            .map_or_else(String::new, |why| format!(" ({})", shown(why, 100)));
        format!("failed: {}{blocked}", shown(&failure.error, 200))
    });
    match (status, failure) {
        (Some(status), Some(failure)) => format!("{status}, {failure}"),
        (Some(only), None) | (None, Some(only)) => only,
        (None, None) => "pending".to_owned(),
    }
}

/// Everything about `request`: its headers and bodies, or its messages.
async fn one_request(capture: &TabCapture, request: &Request, limit: usize) -> String {
    let mut text = format!(
        "Request {}: {} {}\n{} {}, started {}{}{}\n",
        request.id.0,
        shown(&request.method, 40),
        shown(&request.url, 2 * TEXT_BYTES),
        outcome(request),
        shown(&request.status_text, 100),
        clock(request.started),
        request
            .took
            .map_or_else(String::new, |took| format!(", took {took:.0} ms")),
        origin(&request.origin),
    );
    headers(&mut text, "Request headers", &request.request_headers);
    let is_socket = request.kind == "WebSocket";
    if request.has_body {
        let body = answer(capture.request_body(request)).await;
        let body = body.map(|body| (body.post_data, body.base64_encoded));
        // Leaves the response at least half of what is left.
        let room = limit.saturating_sub(text.len()) / 2;
        push_body(&mut text, "Request body", body, "", room);
    }
    headers(&mut text, "Response headers", &request.response_headers);
    let room = limit.saturating_sub(text.len());
    if is_socket {
        messages(&mut text, request, room);
    } else if request.redirected {
        text.push_str("Response body: the browser does not keep a redirect's.\n");
    } else if request.status.is_some() && request.took.is_none() {
        text.push_str("Response body: still arriving; read the request again.\n");
    } else if request.status.is_some() {
        let body = answer(capture.response_body(request)).await;
        let body = body.map(|body| (body.body, body.base64_encoded));
        push_body(&mut text, "Response body", body, &request.mime_type, room);
    }
    text::fit(
        text.trim_end().to_owned(),
        limit,
        "Its headers and URL alone are that long.",
    )
}

fn headers(text: &mut String, title: &str, headers: &[(String, String)]) {
    if headers.is_empty() {
        text.push_str(&format!("{title}: none seen.\n"));
        return;
    }
    text.push_str(&format!("{title}:\n"));
    for (name, value) in headers {
        for value in redact::header(name, value).lines() {
            text.push_str(&format!(
                "  {}: {}\n",
                one_line(name, LISTED_URL),
                one_line(value, 2 * TEXT_BYTES)
            ));
        }
    }
}

/// Adds a body the browser gave, each line indented so none can pass for
/// one of rho's, within `room` bytes.
fn push_body(
    text: &mut String,
    title: &str,
    body: Result<(String, bool), String>,
    mime_type: &str,
    room: usize,
) {
    let body = match body {
        Ok((body, false)) => body,
        Ok((encoded, true)) => {
            let bytes = encoded.trim_end_matches('=').len() * 3 / 4;
            let kind = if mime_type.is_empty() {
                String::new()
            } else {
                format!("{}, ", shown(mime_type, 100))
            };
            text.push_str(&format!(
                "{title}: binary, {kind}{bytes} bytes, not shown.\n"
            ));
            return;
        }
        Err(error) => {
            text.push_str(&format!(
                "{title}: the browser no longer has it, or never had one ({}). It lets go of bodies when the page navigates and when newer ones fill its buffer.\n",
                shown(&error, 200)
            ));
            return;
        }
    };
    if body.is_empty() {
        text.push_str(&format!("{title}: empty.\n"));
        return;
    }
    let whole = body.len();
    let mut lines = redact::text(&body)
        .lines()
        .map(|line| format!("  {}\n", one_line(line, usize::MAX)))
        .collect::<String>();
    let fits = room.saturating_sub(NOTES_BYTES);
    let cut = lines.len() > fits;
    if cut {
        lines.truncate(text::whole_words(&lines, fits));
        lines.push('\n');
    }
    text.push_str(&format!("{title}, {whole} bytes:\n{lines}"));
    if cut {
        text.push_str(&format!(
            "[{title} cut: only {fits} bytes of this read were left for it.]\n"
        ));
    }
}

/// A WebSocket's latest messages, oldest first, as many as `room` holds.
fn messages(text: &mut String, request: &Request, room: usize) {
    let mut left = room.saturating_sub(NOTES_BYTES);
    let mut lines = Vec::new();
    for frame in request.frames.iter().rev() {
        let line = message_line(frame);
        if line.len() > left {
            break;
        }
        left -= line.len();
        lines.push(line);
    }
    let missing = request.frames_dropped + (request.frames.len() - lines.len()) as u64;
    text.push_str(&format!("Messages, {} shown:\n", lines.len()));
    if missing > 0 {
        text.push_str(&format!(
            "[{missing} older messages are not shown: {} were dropped, as rho keeps the latest {} bytes of one socket's, and the rest did not fit.]\n",
            request.frames_dropped,
            NETWORK_BYTES / 2
        ));
    }
    text.extend(lines.into_iter().rev());
}

fn message_line(frame: &Frame) -> String {
    let way = if frame.sent { "sent" } else { "received" };
    match &frame.text {
        Some(text) => format!("  {way}: {}\n", shown(text, 2 * TEXT_BYTES)),
        None => format!(
            "  {way}: binary or control, {} base64 characters\n",
            frame.bytes
        ),
    }
}

#[cfg(test)]
#[path = "captured_live_tests.rs"]
mod live_tests;
