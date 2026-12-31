//! What `/pr` asks before it merges or unlinks, and the comment being typed.

use std::time::{Duration, Instant};

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use rho_protocol::{
    PullRequestCheckStatus, PullRequestDetail, PullRequestId, PullRequestMergeMethod,
    PullRequestMergeable, PullRequestReview, PullRequestSummary, SessionId,
};
use unicode_segmentation::UnicodeSegmentation;

use super::{
    super::{
        composer_buffer::ComposerBuffer, panel_text::truncate_to, render::slice_spans_by_bytes,
        request_focus::KeyHold,
    },
    body::commits,
};
use crate::tui::{display_width, Theme};
use rho_sessions::presentation::label::plural;

/// The most rows a comment takes while it is typed: with the rule above it
/// and the panel's own rows, a 24-row terminal still shows 9 of the pull
/// request.
const COMMENT_ROWS: usize = 6;

/// What the view's keys go to.
#[derive(Debug, Default)]
pub(super) enum Mode {
    #[default]
    Browse,
    Comment {
        on: PullRequestId,
        text: Box<ComposerBuffer>,
    },
    Confirm(Confirm),
}

/// An act that waits for `Enter`.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Confirm {
    pub(super) on: PullRequestId,
    pub(super) what: Asked,
    /// `Enter` does nothing yet, so one typed ahead of the question never
    /// answers it.
    hold: KeyHold,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Asked {
    Merge {
        /// It as it was on screen when asked.
        saw: Box<PullRequestSummary>,
        /// At least one, the chosen one first.
        methods: Vec<PullRequestMergeMethod>,
    },
    /// From one of these, at least one, the chosen one first.
    Unlink(Vec<Linker>),
}

/// A session that links the pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Linker {
    /// None for the session `/pr` is of, where that is the only one there is.
    pub(super) session: Option<SessionId>,
    pub(super) title: String,
    /// How it links it.
    pub(super) url: String,
    /// Whether its agent watches it, which ends too.
    pub(super) watched: bool,
}

/// What `Enter` does to the question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Enter {
    Confirms,
    TooEarly,
}

impl Confirm {
    pub(super) fn new(on: PullRequestId, what: Asked, now: Instant) -> Self {
        Self {
            on,
            what,
            hold: KeyHold::opened(now),
        }
    }

    pub(super) fn takes_enter(&self) -> bool {
        self.hold == KeyHold::Released
    }

    /// How long from `now` until `Enter` works; `None` once it does.
    pub(super) fn opens_in(&self, now: Instant) -> Option<Duration> {
        let end = self.hold.until()?;
        Some(end.saturating_duration_since(now))
    }

    /// Lets `Enter` work once it is time. Returns whether that changed.
    pub(super) fn tick(&mut self, now: Instant) -> bool {
        let held = self.hold;
        self.hold.drawn(now);
        self.hold != held
    }

    /// `Enter` at `now`. One too early says the keys go on, so the next is
    /// not an answer either.
    pub(super) fn enter(&mut self, now: Instant) -> Enter {
        if self.takes_enter() {
            return Enter::Confirms;
        }
        self.hold.key_ignored(now);
        Enter::TooEarly
    }

    /// Goes to the next answer there is, or the one before: a merge method,
    /// or a session to unlink from.
    pub(super) fn step(&mut self, by: isize) {
        fn rotate<T>(choices: &mut [T], by: isize) {
            if by < 0 {
                choices.rotate_right(1);
            } else {
                choices.rotate_left(1);
            }
        }
        match &mut self.what {
            Asked::Merge { methods, .. } => rotate(methods, by),
            Asked::Unlink(linkers) => rotate(linkers, by),
        }
    }

    /// What it asks, over what one should know first.
    pub(super) fn lines(
        &self,
        detail: Option<&PullRequestDetail>,
        width: usize,
    ) -> Vec<Line<'static>> {
        let number = self.on.number;
        match &self.what {
            Asked::Unlink(linkers) => {
                let from = &linkers[0];
                let ask = format!("Unlink #{number}");
                let text = match &from.session {
                    Some(_) => {
                        // On one row, the title cut before the question is.
                        let around = display_width(&format!(" {ask} from ?"));
                        let title = truncate_to(&from.title, width.saturating_sub(around));
                        format!("{ask} from {title}?")
                    }
                    None => format!("{ask}?"),
                };
                let mut lines = vec![question(text)];
                if from.watched {
                    let text = " The agent stops watching it";
                    lines.push(Line::from(Span::styled(text, Theme::warning())));
                }
                lines
            }
            Asked::Merge { saw, methods } => {
                let into = detail
                    .filter(|detail| !detail.base.is_empty())
                    .map(|detail| format!(" into {}", detail.base))
                    .unwrap_or_default();
                let mut facts = vec![(method_name(methods[0]).to_owned(), Theme::text())];
                // First, as the commits may be more than fit.
                facts.extend(detail.map(not_green).unwrap_or_default());
                facts.extend(commits(saw).into_iter().map(|at| (at, Theme::text())));
                let mut lines = vec![question(format!("Merge #{number}{into}?"))];
                lines.extend(fact_lines(facts, width));
                lines
            }
        }
    }
}

/// `facts` in as many rows as they take, none cut in two.
pub(super) fn fact_lines(facts: Vec<(String, Style)>, width: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    for (text, style) in facts {
        let fact = Span::styled(text, style);
        match lines.last_mut() {
            Some(line) if line.width() + 3 + fact.width() <= width => {
                line.spans.push(Span::styled(" · ", Theme::dim()));
                line.spans.push(fact);
            }
            _ => lines.push(Line::from(vec![Span::raw(" "), fact])),
        }
    }
    lines
}

fn question(text: String) -> Line<'static> {
    Line::from(Span::styled(format!(" {text}"), Theme::text_strong()))
}

/// The methods of `detail` this rho can name, the reader's default first.
pub(super) fn merge_methods(detail: &PullRequestDetail) -> Vec<PullRequestMergeMethod> {
    detail
        .merge_methods
        .iter()
        .copied()
        .filter(|method| *method != PullRequestMergeMethod::Unknown)
        .collect()
}

fn method_name(method: PullRequestMergeMethod) -> &'static str {
    match method {
        PullRequestMergeMethod::Squash => "Squash",
        PullRequestMergeMethod::Rebase => "Rebase",
        // `Unknown` is never offered (`merge_methods`).
        _ => "Merge commit",
    }
}

/// What stands against merging: conflicts, the review, and the checks that
/// are not green by what they are.
fn not_green(detail: &PullRequestDetail) -> Vec<(String, Style)> {
    let mut found = Vec::new();
    if detail.mergeable == PullRequestMergeable::Conflicting {
        found.push(("conflicts".to_owned(), Theme::error()));
    }
    match detail.review {
        PullRequestReview::ChangesRequested => {
            found.push(("changes requested".to_owned(), Theme::error()));
        }
        PullRequestReview::Required => {
            found.push(("review required".to_owned(), Theme::warning()));
        }
        // `Unknown`, or a value a newer daemon sends, is nothing to go by.
        _ => {}
    }
    let of = |statuses: &[PullRequestCheckStatus]| {
        let checks = detail.checks.iter();
        checks
            .filter(|check| statuses.contains(&check.status))
            .count()
    };
    use PullRequestCheckStatus::{Cancelled, Failed, Pending, Running, Unknown};
    let before_checks = found.len();
    for (statuses, word, style) in [
        (&[Failed][..], "failing", Theme::error()),
        (&[Running, Pending], "running", Theme::warning()),
        (&[Cancelled], "cancelled", Theme::warning()),
        (&[Unknown], "unknown", Theme::warning()),
    ] {
        let checks = of(statuses);
        if checks > 0 {
            found.push((format!("{} {word}", plural(checks, "check")), style));
        }
    }
    if found.len() == before_checks && !detail.checks.is_empty() {
        found.push(("checks passed".to_owned(), Theme::success()));
    }
    found
}

const LABEL: &str = " Comment  > ";

/// The columns a comment wraps at in a panel `width` wide.
pub(super) fn comment_width(width: usize) -> usize {
    // The caret takes a column past the last character.
    width.saturating_sub(LABEL.len() + 1).max(1)
}

/// The comment as it is typed, its caret drawn in the text: the rows around
/// the caret when it has more than fit.
pub(super) fn comment_lines(text: &ComposerBuffer, width: usize) -> Vec<Line<'static>> {
    let indent = LABEL.len();
    let frame = text.frame(comment_width(width));
    let caret_row = usize::from(frame.cursor.y);
    let first = (caret_row + 1).saturating_sub(COMMENT_ROWS);
    frame
        .lines
        .into_iter()
        .enumerate()
        .skip(first)
        .take(COMMENT_ROWS)
        .map(|(row, line)| {
            let lead = if row == first { LABEL } else { "" };
            let mut spans = vec![Span::styled(format!("{lead:indent$}"), Theme::dim())];
            if row == caret_row {
                spans.extend(with_caret(line, usize::from(frame.cursor.x)));
            } else {
                spans.extend(line.spans);
            }
            Line::from(spans)
        })
        .collect()
}

/// `line` with a caret at display column `column`.
fn with_caret(line: Line<'static>, column: usize) -> Vec<Span<'static>> {
    let text: String = line.spans.iter().map(|span| &*span.content).collect();
    let mut used = 0;
    let at = text.grapheme_indices(true).find(|(_, grapheme)| {
        let here = used >= column;
        used += display_width(grapheme);
        here
    });
    let Some((start, under)) = at else {
        let mut spans = line.spans;
        spans.push(Span::styled("▏", Theme::accent()));
        return spans;
    };
    let end = start + under.len();
    let mut spans = slice_spans_by_bytes(&line.spans, 0, start);
    spans.push(Span::styled(
        under.to_owned(),
        Theme::text().add_modifier(Modifier::REVERSED),
    ));
    spans.extend(slice_spans_by_bytes(&line.spans, end, text.len()));
    spans
}
