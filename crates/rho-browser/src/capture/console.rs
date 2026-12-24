//! The console entries a tab's capture keeps.

use super::store::{bounded, now, Document, Lost, Origin, TEXT_BYTES};
use super::Redact;
use crate::cdp::log;
use serde::Deserialize;
use std::collections::VecDeque;

/// How many bytes of console entries a tab keeps; the oldest go first. It held
/// the last 1,390 lines of a page that logged 200 short ones a second, about
/// five times the bytes one read shows.
pub const CONSOLE_BYTES: usize = 256 * 1024;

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

impl Entry {
    fn blank(document: u64, origin: &Origin) -> Self {
        Self {
            number: 0,
            document,
            origin: origin.clone(),
            level: Level::Info,
            source: Source::Console,
            text: String::new(),
            at: None,
            time: now(),
        }
    }

    fn bytes(&self) -> usize {
        size_of::<Self>()
            + self.origin.bytes()
            + self.text.len()
            + self.at.as_ref().map_or(0, |at| at.url.len())
    }
}

/// A read of the console.
#[derive(Debug, Clone, PartialEq)]
pub struct Console {
    pub entries: Vec<Entry>,
    pub documents: Vec<Document>,
    /// How many entries were let go to stay within [`CONSOLE_BYTES`] since
    /// the tab opened.
    pub dropped: u64,
    pub lost: Lost,
    /// Read on from here.
    pub next: u64,
}

/// What the page script reported.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(super) struct Report {
    run: f64,
    /// When the event it reports happened, in ms since the document began.
    time: f64,
    kind: ReportKind,
    /// The URL of the frame's document.
    document: String,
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
    /// Whether this is not `last` again, from another run of the script in
    /// the same window: a popup's window keeps the listeners of the blank
    /// document it opened with.
    pub(super) fn is_new(&self, last: &mut Option<Self>) -> bool {
        let repeats = last.take().is_some_and(|last| {
            last.run != self.run
                && Self {
                    run: self.run,
                    ..last
                } == *self
        });
        if !repeats {
            // A repeat completes its pair: the next report is a new one.
            *last = Some(self.clone());
        }
        !repeats
    }
}

/// A tab's latest console entries, within [`CONSOLE_BYTES`].
#[derive(Debug, Default)]
pub(super) struct Entries {
    kept: VecDeque<Entry>,
    bytes: usize,
    /// How many came, which numbers them.
    came: u64,
    dropped: u64,
}

impl Entries {
    pub(super) fn message(
        &mut self,
        message: log::Message,
        document: u64,
        origin: &Origin,
        redact: Redact,
    ) {
        let at = message.url.filter(|url| !url.is_empty()).map(|url| Place {
            url,
            line: message.line.unwrap_or(1),
            column: message.column,
        });
        self.push(
            Entry {
                level: Level::of(&message.level),
                source: Source::Console,
                text: message.text,
                at,
                ..Entry::blank(document, origin)
            },
            redact,
        );
    }

    pub(super) fn browser_entry(
        &mut self,
        entry: log::Entry,
        document: u64,
        origin: &Origin,
        redact: Redact,
    ) {
        let at = entry.url.filter(|url| !url.is_empty()).map(|url| Place {
            url,
            line: entry.line_number.map_or(1, |line| line + 1),
            column: None,
        });
        self.push(
            Entry {
                level: Level::of(&entry.level),
                source: Source::Browser(entry.source),
                text: entry.text,
                at,
                time: entry.timestamp,
                ..Entry::blank(document, origin)
            },
            redact,
        );
    }

    pub(super) fn exception(
        &mut self,
        report: Report,
        document: u64,
        origin: &Origin,
        redact: Redact,
    ) {
        self.push(
            Entry {
                level: Level::Error,
                source: match report.kind {
                    ReportKind::Exception => Source::Exception,
                    ReportKind::Rejection => Source::Rejection,
                },
                text: report.message.unwrap_or_default(),
                // A script of another origin gives no place.
                at: report.at.filter(|at| at.line > 0),
                ..Entry::blank(document, origin)
            },
            redact,
        );
    }

    fn push(&mut self, entry: Entry, redact: Redact) {
        self.came += 1;
        let entry = Entry {
            number: self.came,
            text: bounded(entry.text, TEXT_BYTES, redact),
            at: entry.at.map(|at| Place {
                url: bounded(at.url, TEXT_BYTES, redact),
                ..at
            }),
            ..entry
        };
        self.bytes += entry.bytes();
        self.kept.push_back(entry);
        while self.bytes > CONSOLE_BYTES {
            let oldest = self.kept.pop_front().expect("they have bytes");
            self.bytes -= oldest.bytes();
            self.dropped += 1;
        }
    }

    pub(super) fn documents(&self) -> impl Iterator<Item = u64> + '_ {
        self.kept.iter().map(|entry| entry.document)
    }

    /// The entries after `after`, with the tab's `documents` and `lost`.
    pub(super) fn read(&self, after: u64, documents: Vec<Document>, lost: Lost) -> Console {
        Console {
            entries: self
                .kept
                .iter()
                .filter(|entry| entry.number > after)
                .cloned()
                .collect(),
            documents,
            dropped: self.dropped,
            lost,
            next: self.came,
        }
    }
}

#[cfg(test)]
#[path = "console_tests.rs"]
mod tests;
