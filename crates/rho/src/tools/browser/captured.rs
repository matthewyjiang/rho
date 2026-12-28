//! `read_console` and `read_network`: what a tab logged and requested since
//! it opened, with credentials hidden and everything left out named.

use super::calls::Reply;
use super::redact;
use super::tabs::{answer, execution, OpenTab};
use super::text::{self, one_line};
use rho_browser::capture::{
    redacted_for, whole_words, Console, Document, Entry, Frame, Gap, Header, Level, Lost, Network,
    Origin, Place, Request, RequestId, Source, Stacks, TabCapture, BODY_BYTES, CONSOLE_BYTES,
    NETWORK_BYTES, REPLAY_LIMIT, RESTART_AFTER, RESTART_AT_LATEST, SOCKET_BYTES, TEXT_BYTES,
};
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
    List(NetworkFilter),
    One(RequestId),
}

/// Which requests to list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NetworkFilter {
    pub(super) failed: bool,
    pub(super) kind: Option<String>,
    pub(super) text: Option<String>,
    pub(super) after: u64,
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
    capture: &TabCapture,
    filter: &ConsoleFilter,
    limit: usize,
) -> Result<Reply, ToolError> {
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
    if let Some(stacks) = &stacks {
        let left = limit.saturating_sub(body.len() + NOTES_BYTES);
        body.push_str("\n\n");
        body.push_str(&stacks_text(stacks, left));
    }
    Ok(Reply::text(text::framed(&url, &body)))
}

/// The tab's requests, or one of them, as `query` asks.
pub(super) async fn network(
    open: &mut OpenTab,
    capture: &TabCapture,
    query: &NetworkQuery,
    limit: usize,
) -> Result<Reply, ToolError> {
    let url = open.url().await;
    let body = match query {
        NetworkQuery::List(filter) => network_text(&capture.network(filter.after), filter, limit),
        NetworkQuery::One(id) => {
            let request = capture.request(*id).ok_or_else(|| {
                execution(format!(
                    "There is no request {}. rho keeps the latest {NETWORK_BYTES} bytes of a tab's requests; list them with read_network.",
                    id.0
                ))
            })?;
            one_request(capture, &request, limit).await
        }
    };
    Ok(Reply::text(text::framed(&url, &body)))
}

/// One entry or request of a list.
struct Item {
    /// Its place in the order of the read, which `after` takes.
    cursor: u64,
    document: u64,
    line: String,
    wanted: bool,
}

/// What a list is of, and what of it never came to be listed.
struct Listed<'a> {
    what: &'static str,
    documents: &'a [Document],
    dropped: u64,
    /// The bytes a tab keeps.
    kept: usize,
    lost: Lost,
    /// How many times capture restarted, which can lose requests.
    restarts: u64,
    /// Where it did not start again, if it failed to.
    stopped: Option<&'a Origin>,
    /// Where the next read goes on when this one shows everything.
    next: u64,
}

/// The wanted `items` that fit in `limit` bytes, under the documents they
/// belong to, and notes on everything left out.
fn list(items: impl Iterator<Item = Item>, listed: &Listed, limit: usize) -> String {
    let what = listed.what;
    let room = limit.saturating_sub(NOTES_BYTES);
    let mut text = String::new();
    let mut document = None;
    let mut last_shown = None;
    let (mut hidden, mut unshown) = (0, 0);
    for item in items {
        if !item.wanted {
            hidden += 1;
            continue;
        }
        if unshown > 0 {
            unshown += 1;
            continue;
        }
        let heading = if document == Some(item.document) {
            String::new()
        } else {
            heading(item.document, listed.documents)
        };
        let left = room.saturating_sub(text.len() + heading.len() + 1);
        let mut line = item.line;
        if line.len() > left {
            if last_shown.is_some() {
                unshown = 1;
                continue;
            }
            // Cut rather than left out, or no read would ever get past it.
            let whole = line.len();
            line.truncate(whole_words(&line, left));
            line.push_str(&format!(
                " [cut: this read has no room for its {whole} bytes]"
            ));
        }
        document = Some(item.document);
        last_shown = Some(item.cursor);
        text.push_str(&heading);
        text.push_str(&line);
        text.push('\n');
    }
    if last_shown.is_none() {
        text.push_str(&format!("No {what} match.\n"));
    }
    if listed.dropped > 0 {
        text.push_str(&format!(
            "[{} older {what} were dropped since the tab opened: rho keeps the latest {} bytes of them for a tab.]\n",
            listed.dropped, listed.kept
        ));
    }
    if listed.lost.lagged > 0 {
        text.push_str(&format!(
            "[Events were lost {} times: they came faster than rho read them, more than {} waiting. An unknown number of {what} is missing.]\n",
            listed.lost.lagged,
            rho_browser::EVENT_BUFFER
        ));
    }
    if let Some(stopped) = listed.stopped {
        text.push_str(&format!(
            "[The browser did not turn network capture back on after a restart, so newer requests{} are missing. Open a new tab to see them.]\n",
            origin(stopped)
        ));
    }
    if listed.lost.unreadable > 0 {
        text.push_str(&format!(
            "[{} of the browser's events were not in a form rho reads, so {what} may be missing.]\n",
            listed.lost.unreadable
        ));
    }
    if listed.restarts > 0 {
        text.push_str(&format!(
            "[Capture restarted {} times: {}. A request made at that very moment may be missing, and the bodies from before are gone.]\n",
            listed.restarts,
            why_restarted()
        ));
    }
    if hidden > 0 {
        text.push_str(&format!(
            "[{hidden} more {what} do not match the filters.]\n"
        ));
    }
    match last_shown {
        Some(shown) if unshown > 0 => text.push_str(&format!(
            "[Cut at {limit} bytes, the most this read returns: {unshown} more {what} match. Read on with after: {shown}.]"
        )),
        _ => text.push_str(&format!(
            "[For only what is new, use after: {}.]",
            listed.next
        )),
    }
    text
}

fn heading(number: u64, documents: &[Document]) -> String {
    let url = documents
        .iter()
        .find(|known| known.number == number)
        .map_or_else(String::new, |known| shown(&known.url, LISTED_URL));
    let last = documents.last().is_some_and(|last| last.number == number);
    let current = if last { ", the current one" } else { "" };
    format!("Document {number}{current}: {url}\n")
}

fn console_text(console: &Console, filter: &ConsoleFilter, limit: usize) -> String {
    let items = console.entries.iter().map(|entry| {
        let line = entry_line(entry, &origin(&entry.origin));
        Item {
            cursor: entry.number,
            document: entry.document,
            wanted: entry.level >= filter.level
                && matches(filter.text.as_deref(), &entry.origin, |from| {
                    entry_line(entry, from)
                }),
            line,
        }
    });
    let listed = Listed {
        what: "console entries",
        documents: &console.documents,
        dropped: console.dropped,
        kept: CONSOLE_BYTES,
        lost: console.lost,
        restarts: 0,
        stopped: None,
        next: console.next,
    };
    list(items, &listed, limit)
}

fn network_text(network: &Network, filter: &NetworkFilter, limit: usize) -> String {
    let items = network.requests.iter().map(|request| {
        let line = request_line(request, &origin(&request.origin));
        let kind = filter.kind.as_ref();
        Item {
            cursor: request.cursor(),
            document: request.document,
            wanted: (!filter.failed || request.is_failed())
                && kind.is_none_or(|kind| kind.eq_ignore_ascii_case(&request.kind))
                && matches(filter.text.as_deref(), &request.origin, |from| {
                    request_line(request, from)
                }),
            line,
        }
    });
    let listed = Listed {
        what: "requests",
        documents: &network.documents,
        dropped: network.dropped,
        kept: NETWORK_BYTES,
        lost: network.lost,
        restarts: network.restarts,
        stopped: network.stopped.as_ref(),
        next: network.next,
    };
    list(items, &listed, limit)
}

/// Whether the `line` of something that came `from` there, as shown, has
/// `wanted` in it: secrets stay hidden from a search as well. The frame a line
/// names is left out of it: only one in a process of its own is named, and a
/// search for its page would find all that the page requested too.
fn matches(wanted: Option<&str>, from: &Origin, line: impl FnOnce(&str) -> String) -> bool {
    wanted.is_none_or(|wanted| {
        let from = match from {
            Origin::Frame(_) => String::new(),
            Origin::Page | Origin::Worker(_) => origin(from),
        };
        line(&from).to_lowercase().contains(&wanted.to_lowercase())
    })
}

/// Page-supplied `text`, redacted, on one line of at most `limit`
/// characters. A line break shows as `\n`, so no text can pass for a line
/// of its own.
fn shown(text: &str, limit: usize) -> String {
    on_one_line(&redact::text(text), limit)
}

/// [`shown`], for a text already redacted.
fn on_one_line(redacted: &str, limit: usize) -> String {
    let redacted = redacted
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

/// The line of `entry`, which came `from` there, as [`origin`] says it.
fn entry_line(entry: &Entry, from: &str) -> String {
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
    format!("{} {level}{source}{from}: {message}{at}", clock(entry.time))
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

fn stacks_text(stacks: &Stacks, limit: usize) -> String {
    let mut text = String::from(
        "Stacks of the exceptions and unhandled rejections in the documents the tab shows now:\n",
    );
    let mut left = stacks.dropped;
    let mut is_full = false;
    for exception in &stacks.thrown {
        if is_full {
            left += 1;
            continue;
        }
        let details = &exception.exception_details;
        let description = details
            .exception
            .as_ref()
            .and_then(|value| value.description.as_deref())
            .unwrap_or_default();
        // Redacted whole: a private key, for one, takes many lines.
        let description = redact::text(description);
        let mut lines = description.lines();
        let mut stack = format!(
            "{} {} {}",
            clock(exception.timestamp),
            shown(&details.text, LISTED_URL),
            on_one_line(lines.next().unwrap_or_default(), TEXT_BYTES),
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
            stack.push_str(&format!("    {}\n", on_one_line(line.trim(), LISTED_URL)));
        }
        if text.len() + stack.len() > limit {
            is_full = true;
            left += 1;
        } else {
            text.push_str(&stack);
        }
    }
    if stacks.thrown.is_empty() {
        text.push_str("None.\n");
    }
    if left > 0 {
        text.push_str(&format!("[{left} more did not fit in this read.]\n"));
    }
    if stacks.lagged {
        text.push_str(
            "[The page logged faster than rho read, so an unknown number of stacks is missing.]\n",
        );
    }
    if stacks.full {
        text.push_str(&format!(
            "[The browser keeps the last {REPLAY_LIMIT} messages and exceptions of a document, so older stacks are gone.]\n"
        ));
    }
    text.truncate(text.trim_end().len());
    text
}

/// As [`entry_line`].
fn request_line(request: &Request, from: &str) -> String {
    let size = request
        .size
        .map_or_else(String::new, |size| format!(" {size} B"));
    let took = request
        .took
        .map_or_else(String::new, |took| format!(" {took:.0} ms"));
    format!(
        "{} {} {} {}{size}{took}{from} {}",
        request.id.0,
        shown(&request.method, 40),
        outcome(request, /*status_text*/ ""),
        shown(&request.kind, 40).to_lowercase(),
        shown(&request.url, LISTED_URL)
    )
}

/// A request's status, with `status_text` unless that is empty, and why it
/// failed, if it did. Prints `status_text` as given: pass it through [`shown`].
fn outcome(request: &Request, status_text: &str) -> String {
    let status = request
        .status
        .map(|status| format!("{status} {status_text}").trim_end().to_owned());
    let failure = request.failure.as_ref().map(|failure| {
        let blocked = failure
            .blocked
            .as_ref()
            .map_or_else(String::new, |why| format!(" ({})", shown(why, 100)));
        format!("failed: {}{blocked}", shown(&failure.error, 200))
    });
    let seen = match (status, failure) {
        (Some(status), Some(failure)) => return format!("{status}, {failure}"),
        (None, Some(failure)) => return failure,
        (Some(status), None) if request.has_ended => return status,
        (None, None) if request.has_ended => return "ended, no response seen".to_owned(),
        (Some(status), None) => format!("{status}, "),
        (None, None) => String::new(),
    };
    let state = match request.gap {
        Some(gap) => format!("no end seen ({})", why_unseen(gap)),
        None if request.status.is_none() => "pending".to_owned(),
        None if request.kind == "WebSocket" => "open".to_owned(),
        None => "still arriving".to_owned(),
    };
    format!("{seen}{state}")
}

fn why_unseen(gap: Gap) -> &'static str {
    match gap {
        Gap::Restart => "capture restarted meanwhile",
        Gap::Lag => "events came faster than rho read them",
        Gap::PageLeft => "its page, frame or worker went away",
        Gap::Beginning => "its beginning was not seen",
    }
}

/// When capture restarts, for a reply that shows what that lost.
fn why_restarted() -> String {
    format!("the browser keeps memory for every request, so rho restarts capture after {RESTART_AFTER} requests of one page, frame or worker, or after {RESTART_AT_LATEST} if one is always under way")
}

/// Everything about `request`: its headers and bodies, or its messages.
async fn one_request(capture: &TabCapture, request: &Request, limit: usize) -> String {
    let mut text = format!(
        "Request {}: {} {}\n{}, started {}{}{}\n",
        request.id.0,
        shown(&request.method, 40),
        shown(&request.url, 2 * TEXT_BYTES),
        outcome(request, &shown(&request.status_text, 100)),
        clock(request.started),
        request
            .took
            .map_or_else(String::new, |took| format!(", took {took:.0} ms")),
        origin(&request.origin),
    );
    if let Some(gap) = request.gap {
        text.push_str(&format!(
            "[Something of this request may be missing, such as headers, a message or its end: {}. After a redirect, headers may stand on the hop before theirs.]\n",
            why_unseen(gap)
        ));
    }
    headers(&mut text, "Request headers", &request.request_headers);
    if request.misses_sent_headers() {
        text.push_str("[These are what the page asked for. Those really sent, cookies among them, were not seen.]\n");
    }
    match request.body_length() {
        _ if !request.has_body => {}
        Some(length) if length > BODY_BYTES => text.push_str(&format!(
            "Request body: {length} bytes, not shown: over the {BODY_BYTES} rho reads of one.\n"
        )),
        // A page can send any amount to where it never arrives.
        None => text.push_str("Request body: not shown. No content-length was seen for it, so rho does not know that it is small enough to read.\n"),
        Some(_) => {
            let body = answer(capture.request_body(request)).await;
            let body = body.map(|body| (body.post_data, body.base64_encoded));
            // Leaves the response at least half of what is left.
            let room = limit.saturating_sub(text.len()) / 2;
            let is_gone = is_body_gone(capture, request);
            push_body(&mut text, "Request body", body, "", is_gone, room);
        }
    }
    headers(&mut text, "Response headers", &request.response_headers);
    if request.misses_received_headers() {
        text.push_str("[Those really received, Set-Cookie among them, were not seen.]\n");
    }
    let room = limit.saturating_sub(text.len());
    if request.kind == "WebSocket" {
        messages(&mut text, request, room);
    } else if request.redirected {
        text.push_str("Response body: the browser does not keep a redirect's.\n");
    } else if request.status.is_some() {
        response_body(&mut text, capture, request, room).await;
    }
    text::fit(
        text.trim_end().to_owned(),
        limit,
        "Its headers and URL alone are that long.",
    )
}

async fn response_body(text: &mut String, capture: &TabCapture, request: &Request, room: usize) {
    let body = answer(capture.response_body(request)).await;
    let body = body.map(|body| (body.body, body.base64_encoded));
    let is_gone = is_body_gone(capture, request);
    let is_partial = matches!(&body, Ok((body, _)) if !request.has_ended && !body.is_empty());
    if request.has_ended || is_partial || (is_gone && body.is_err()) {
        push_body(
            text,
            "Response body",
            body,
            &request.mime_type,
            is_gone,
            room,
        );
        if is_partial {
            text.push_str("[The response had not ended, as far as rho saw.]\n");
        }
    } else if let Some(gap) = request.gap {
        text.push_str(&format!(
            "Response body: the browser does not have it, and its end was not seen: {}. If this does not change, load the page again.\n",
            why_unseen(gap)
        ));
    } else {
        text.push_str("Response body: still arriving; read the request again.\n");
    }
}

/// Whether capture restarted since `request` began, maybe while the browser
/// was asked for a body.
fn is_body_gone(capture: &TabCapture, request: &Request) -> bool {
    request.bodies_gone
        || capture
            .request(request.id)
            .is_some_and(|request| request.bodies_gone)
}

fn headers(text: &mut String, title: &str, headers: &[Header]) {
    if headers.is_empty() {
        text.push_str(&format!("{title}: none seen.\n"));
        return;
    }
    text.push_str(&format!("{title}:\n"));
    for header in headers {
        for value in redact::header(&header.name, &header.value).split('\n') {
            text.push_str(&format!(
                "  {}: {}\n",
                one_line(&header.name, LISTED_URL),
                one_line(value, 2 * TEXT_BYTES)
            ));
        }
        if let Some(whole) = header.cut_from {
            text.push_str(&format!(
                "  [cut: {whole} bytes, over the {TEXT_BYTES} rho keeps of one]\n"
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
    is_gone: bool,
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
        Err(_) if is_gone => {
            text.push_str(&format!(
                "{title}: gone, as capture restarted after this request began: {}. Load the page again and read the request sooner.\n",
                why_restarted()
            ));
            return;
        }
        Err(error) => {
            text.push_str(&format!(
                "{title}: the browser no longer has it, or never had one ({}). It lets go of bodies when the page or frame that made the request navigates and when newer ones fill its buffer.\n",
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
    let fits = room.saturating_sub(NOTES_BYTES);
    let redacted = redacted_for(&body, fits, redact::text);
    let mut lines = redacted
        .text
        .lines()
        .map(|line| format!("  {}\n", one_line(line, usize::MAX)))
        .collect::<String>();
    let cut = redacted.is_cut || lines.len() > fits;
    if cut {
        lines.truncate(whole_words(&lines, fits));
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
            SOCKET_BYTES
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
#[path = "captured_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "captured_live_tests.rs"]
mod live_tests;
