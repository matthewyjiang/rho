//! Generic labeled rules for composer chrome.
//!
//! Feature code supplies captions. This module only fits them onto a rule.
//!
//! When both sides have fallbacks, keep the longest right caption that still
//! fits (advisor identity) and shrink the left side first. Then degrade the
//! right caption, then drop it, then drop the left.

use ratatui::{
    style::Style,
    text::{Line, Span},
};

use super::{composer_chrome::FOOTER_SEPARATOR, render::display_width};

/// One styled piece of a caption.
type Part = (String, Style);

/// Longest-first captions for one side of a divider.
pub(super) struct DividerCaption {
    candidates: Vec<Vec<Part>>,
}

impl DividerCaption {
    pub(super) fn new(
        candidates: impl IntoIterator<Item = impl Into<String>>,
        style: Style,
    ) -> Option<Self> {
        let candidates: Vec<Vec<Part>> = candidates
            .into_iter()
            .map(Into::into)
            .filter(|text| !text.is_empty())
            .map(|text| vec![(text, style)])
            .collect();
        (!candidates.is_empty()).then_some(Self { candidates })
    }

    /// `first` and `second` side by side. `second` gives way first, down to
    /// its shortest, then `first` does.
    pub(super) fn joined(first: Option<Self>, second: Option<Self>) -> Option<Self> {
        let (first, second) = match (first, second) {
            (Some(first), Some(second)) => (first, second),
            (one, other) => return one.or(other),
        };
        let join = |first: &[Part], second: &[Part]| {
            let mut parts = first.to_vec();
            if let Some((text, _)) = parts.last_mut() {
                text.push_str(FOOTER_SEPARATOR);
            }
            parts.extend_from_slice(second);
            parts
        };
        let longest = first.candidates.first()?;
        let shortest = second.candidates.last()?;
        let candidates = second
            .candidates
            .iter()
            .map(|second| join(longest, second))
            .chain(
                first.candidates[1..]
                    .iter()
                    .map(|first| join(first, shortest)),
            )
            .collect();
        Some(Self { candidates })
    }
}

const RULE: &str = "─";
const LEFT_PREFIX: &str = "─ ";
const MIN_FILL: usize = 2;
const MIN_RIGHT_SUFFIX: usize = 1;

type FittedCaption<'a> = Option<&'a [Part]>;

/// Paint a full-width rule, with optional left and right captions.
///
/// Left captions keep the existing `─ label ────` shape. Right captions sit
/// flush against a short trailing rule: `──── label ─`. Width scarcity shrinks
/// the left caption first, then the right, then drops the right, then the left.
pub(super) fn labeled_divider_line(
    left: Option<DividerCaption>,
    right: Option<DividerCaption>,
    rule_style: Style,
    width: usize,
) -> Line<'static> {
    if width == 0 {
        return Line::default();
    }
    let (left, right) = fit_captions(left.as_ref(), right.as_ref(), width);
    paint(left, right, rule_style, width)
}

fn fit_captions<'a>(
    left: Option<&'a DividerCaption>,
    right: Option<&'a DividerCaption>,
    width: usize,
) -> (FittedCaption<'a>, FittedCaption<'a>) {
    let lefts = caption_choices(left);
    let rights = caption_choices(right);
    for right in rights {
        for left in lefts {
            if min_width(Some(left), Some(right)) <= width {
                return (Some(left), Some(right));
            }
        }
    }
    for left in lefts {
        if min_width(Some(left), None) <= width {
            return (Some(left), None);
        }
    }
    for right in rights {
        if min_width(None, Some(right)) <= width {
            return (None, Some(right));
        }
    }
    (None, None)
}

fn caption_choices(caption: Option<&DividerCaption>) -> &[Vec<Part>] {
    caption.map_or(&[], |caption| &caption.candidates)
}

fn parts_width(parts: &[Part]) -> usize {
    parts.iter().map(|(text, _)| display_width(text)).sum()
}

fn left_fixed(label: &[Part]) -> usize {
    display_width(LEFT_PREFIX) + parts_width(label) + 1
}

fn right_fixed(label: &[Part]) -> usize {
    1 + parts_width(label) + 1 + MIN_RIGHT_SUFFIX
}

fn min_width(left: FittedCaption<'_>, right: FittedCaption<'_>) -> usize {
    match (left, right) {
        (None, None) => 0,
        (Some(left), None) => left_fixed(left) + MIN_FILL,
        (None, Some(right)) => MIN_FILL + right_fixed(right),
        (Some(left), Some(right)) => left_fixed(left) + MIN_FILL + right_fixed(right),
    }
}

fn paint(
    left: FittedCaption<'_>,
    right: FittedCaption<'_>,
    rule_style: Style,
    width: usize,
) -> Line<'static> {
    if left.is_none() && right.is_none() {
        return Line::styled(RULE.repeat(width), rule_style);
    }
    let fixed = left.map_or(0, left_fixed) + right.map_or(0, right_fixed);
    let fill = width.saturating_sub(fixed);
    let styled = |(text, style): &Part| Span::styled(text.clone(), *style);
    let mut spans = Vec::new();
    if let Some(label) = left {
        spans.push(Span::styled(LEFT_PREFIX.to_string(), rule_style));
        spans.extend(label.iter().map(styled));
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled(RULE.repeat(fill), rule_style));
    if let Some(label) = right {
        spans.push(Span::raw(" "));
        spans.extend(label.iter().map(styled));
        spans.push(Span::raw(" "));
        spans.push(Span::styled(RULE.repeat(MIN_RIGHT_SUFFIX), rule_style));
    }
    Line::from(spans)
}

#[cfg(test)]
#[path = "divider_tests.rs"]
mod tests;
