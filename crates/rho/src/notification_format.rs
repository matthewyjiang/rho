//! Shared budgeted assembly for background-completion notifications.

use rho_sdk::{floor_char_boundary, TRUNCATION_MARKER};

/// The most one notification's whole text may take.
pub(crate) const MODEL_NOTIFICATION_BYTES: usize = 16 * 1024;
/// The most of one result a notification quotes.
pub(crate) const RESULT_EXCERPT_BYTES: usize = 16 * 1024;

/// The least of a longer text a notification quotes, however many share it:
/// about a paragraph, so that what is quoted still says something. A text
/// there is no room for is counted instead.
const LEAST_EXCERPT_BYTES: usize = 512;

/// A result a notification quotes: `text` between `label` and `close`.
pub(crate) struct Excerpt<'a> {
    pub(crate) label: String,
    pub(crate) text: &'a str,
    pub(crate) close: String,
}

/// One notification within [`MODEL_NOTIFICATION_BYTES`]: `header`, the
/// `summaries`, one after another until the budget is spent and then a line
/// `omit` makes of how many were left out, then, after `heading`, the
/// `excerpts`, then `footer`. Summaries take priority, so a large result
/// cannot hide the state of a later one.
///
/// Nor can it hide a later one's text: those that need least room are
/// quoted first, and long ones are each cut to an even share of the rest,
/// at most [`RESULT_EXCERPT_BYTES`]. A last line counts those not quoted.
pub(crate) fn bounded_notification(
    header: &str,
    footer: &str,
    summaries: impl IntoIterator<Item = String>,
    omit: impl Fn(usize) -> String,
    heading: &str,
    excerpts: Vec<Excerpt<'_>>,
) -> String {
    let not_quoted = |count: usize| match count {
        0 => String::new(),
        count => format!("\n\n... {count} result(s) not quoted"),
    };
    // Room for the count is kept whether or not it is needed, so no text is
    // left out silently.
    let body_bytes = MODEL_NOTIFICATION_BYTES
        .saturating_sub(header.len() + footer.len() + not_quoted(excerpts.len()).len());
    let mut body = join_budgeted_sections(summaries, "\n", body_bytes, omit);
    let room = body_bytes.saturating_sub(body.len() + heading.len());
    let quoted = quoted_bytes(&excerpts, room);
    if quoted.iter().any(Option::is_some) {
        body.push_str(heading);
    }
    let left_out = quoted.iter().filter(|bytes| bytes.is_none()).count();
    for (Excerpt { label, text, close }, bytes) in excerpts.into_iter().zip(quoted) {
        if let Some(bytes) = bytes {
            body.push_str(&label);
            push_excerpt(&mut body, text, bytes);
            body.push_str(&close);
        }
    }
    body.push_str(&not_quoted(left_out));
    format!("{header}{body}{footer}")
}

/// How much of each of `excerpts`' texts to quote for all to fit in `room`,
/// or `None` for one there is no room to quote [`LEAST_EXCERPT_BYTES`] of,
/// or all of if it is shorter.
fn quoted_bytes(excerpts: &[Excerpt<'_>], mut room: usize) -> Vec<Option<usize>> {
    let frame = |at: usize| excerpts[at].label.len() + excerpts[at].close.len();
    let least = |at: usize| excerpts[at].text.len().min(LEAST_EXCERPT_BYTES);
    let mut quoted = vec![None; excerpts.len()];

    let mut fitting: Vec<usize> = (0..excerpts.len()).collect();
    fitting.sort_by_key(|&at| frame(at) + least(at));
    fitting.retain(|&at| {
        let fits = frame(at) + least(at) <= room;
        if fits {
            room -= frame(at) + least(at);
            quoted[at] = Some(least(at));
        }
        fits
    });

    // Shortest first, so what one leaves of its share goes to the longer.
    fitting.sort_by_key(|&at| excerpts[at].text.len());
    let mut sharing = fitting.len();
    for at in fitting {
        let wanted = excerpts[at].text.len().min(RESULT_EXCERPT_BYTES) - least(at);
        let more = wanted.min(room / sharing);
        quoted[at] = Some(least(at) + more);
        room -= more;
        sharing -= 1;
    }
    quoted
}

/// Appends `result` to `output`, cut with [`TRUNCATION_MARKER`] to at most
/// `max_bytes`.
fn push_excerpt(output: &mut String, result: &str, max_bytes: usize) {
    if result.len() <= max_bytes {
        output.push_str(result);
        return;
    }

    let prefix_bytes = max_bytes.saturating_sub(TRUNCATION_MARKER.len());
    let boundary = floor_char_boundary(result, prefix_bytes);
    output.push_str(&result[..boundary]);
    if max_bytes >= TRUNCATION_MARKER.len() {
        output.push_str(TRUNCATION_MARKER);
    }
}

/// Joins status sections until `budget` is exhausted, then an omission line
/// if that still fits.
pub(crate) fn join_budgeted_sections<I, S>(
    sections: I,
    separator: &str,
    budget: usize,
    omit: impl Fn(usize) -> String,
) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let sections: Vec<S> = sections.into_iter().collect();
    let mut body = String::new();
    for (index, section) in sections.iter().enumerate() {
        let section = section.as_ref();
        let separator = if index == 0 { "" } else { separator };
        let remaining = sections.len() - index;
        let omission = {
            let text = omit(remaining);
            if body.is_empty() {
                text
            } else {
                format!("{separator}{text}")
            }
        };
        // Reserve the omission marker so truncation is never silent.
        if body.len() + separator.len() + section.len() + omission.len() > budget {
            if body.len() + omission.len() <= budget {
                body.push_str(&omission);
            }
            break;
        }
        body.push_str(separator);
        body.push_str(section);
    }
    body
}
