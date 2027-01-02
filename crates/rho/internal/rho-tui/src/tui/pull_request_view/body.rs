//! The rows of one pull request: what keeps it from merging first, then what
//! people wrote.

use ratatui::{
    style::Style,
    text::{Line, Span},
};
use rho_protocol::{
    PullRequestCheck, PullRequestCheckStatus, PullRequestDetail, PullRequestId,
    PullRequestMergeable, PullRequestPost, PullRequestRepoHead, PullRequestReview,
    PullRequestState, PullRequestSummary, PullRequestThreadState, PullRequestVerdict,
};

use rho_sessions::presentation::label::plural;

use super::{
    super::{
        markdown::{is_closing_fence, parse_opening_fence},
        message_render::render_assistant_content,
        panel_text::indented_wrapped_lines,
        render::{display_width, truncate_one_line, wrap_text_lines},
        Theme,
    },
    listed::Listed,
    prompt::{fact_lines, Linker},
};

/// The widest author a post's text stands beside; a longer one is on a row
/// of its own, so the text keeps most of a 60-column terminal.
const AUTHOR_COLUMNS: usize = 16;

/// `head_oid` as git abbreviates it.
fn commit(head_oid: &str) -> String {
    head_oid.chars().take(7).collect()
}

/// The commit `summary` is at, as far as it says: when it changes several
/// repositories, the one in each, before the repository's name.
pub(super) fn commits(summary: &PullRequestSummary) -> Vec<String> {
    if summary.repos.is_empty() {
        let at = commit(&summary.head_oid);
        return Some(at).filter(|at| !at.is_empty()).into_iter().collect();
    }
    let of = |repo: &PullRequestRepoHead| {
        let at = commit(&repo.head_oid);
        let text = format!("{at} {}/{}", repo.owner, repo.name);
        text.trim_start().to_owned()
    };
    summary.repos.iter().map(of).collect()
}

/// The numbers to go through, the shown one marked, and its repository at the
/// right, which gets a quarter of the row where it needs that, and enough to
/// tell which one it is. Leaves out the first numbers where not all fit up to
/// the shown one.
pub(super) fn strip_line(
    numbers: &[(&PullRequestId, Style)],
    shown: usize,
    width: usize,
) -> Line<'static> {
    let id = numbers[shown].0;
    let repository = format!("{}/{}", id.owner, id.name);
    const NAME_START: usize = 9;
    let for_name = (width / 4).max(NAME_START).min(width);
    let numbers_width = width - (display_width(&repository) + 2).min(for_name);
    let label = |id: &PullRequestId| format!("#{}", id.number);
    // Two columns of mark before each number and two after.
    let columns = |id: &PullRequestId| display_width(&label(id)) + 4;
    let mut used = 1;
    let mut first = shown;
    for at in (0..=shown).rev() {
        let next = used + columns(numbers[at].0);
        let left_out = if at > 0 { 2 } else { 0 };
        if at < shown && next + left_out > numbers_width {
            break;
        }
        used = next;
        first = at;
    }
    let mut spans = vec![Span::raw(" ")];
    if first > 0 {
        used += 2;
        spans.push(Span::styled("… ", Theme::dim()));
    }
    for (at, (id, style)) in numbers.iter().enumerate().skip(first) {
        if at > shown {
            if used + columns(id) > numbers_width {
                // In place of the two columns after the last one.
                spans.pop();
                spans.push(Span::styled(" …", Theme::dim()));
                break;
            }
            used += columns(id);
        }
        let mark = if at == shown { "→ " } else { "  " };
        spans.push(Span::styled(mark, Theme::accent()));
        spans.push(Span::styled(label(id), *style));
        spans.push(Span::raw("  "));
    }
    let room = width.saturating_sub(used + 1);
    let repository = truncate_one_line(&repository, room.saturating_sub(1));
    let gap = room.saturating_sub(display_width(&repository));
    spans.push(Span::raw(" ".repeat(gap)));
    spans.push(Span::styled(repository, Theme::dim()));
    Line::from(spans)
}

fn state_word(state: PullRequestState) -> (&'static str, Style) {
    match state {
        PullRequestState::Open => ("open", Theme::success()),
        PullRequestState::Draft => ("draft", Theme::dim()),
        PullRequestState::Merged => ("merged", Theme::accent()),
        PullRequestState::Closed => ("closed", Theme::text()),
        // `Unknown`, or a state a newer daemon sends.
        _ => ("unknown", Theme::dim()),
    }
}

/// The title and the row of facts under it.
fn head_lines(
    summary: &PullRequestSummary,
    detail: Option<&PullRequestDetail>,
    watched: bool,
    width: usize,
) -> Vec<Line<'static>> {
    let title = wrap_text_lines(
        &summary.title,
        width.saturating_sub(2).max(1),
        Theme::text_strong(),
    );
    let mut lines: Vec<_> = indented(title, 1).collect();
    let (state, style) = state_word(summary.state);
    let mut facts = Vec::new();
    if watched {
        facts.push("watching".to_owned());
    }
    // What must stay when the row is cut.
    let mut after = Vec::new();
    if let Some(detail) = detail {
        facts.push(format!("{} → {}", detail.head, detail.base));
        facts.push(detail.author.clone());
        if !detail.counts_incomplete {
            facts.push(plural(detail.changed_files as usize, "file"));
            after.push(Span::styled(
                format!("  +{}", detail.additions),
                Theme::success(),
            ));
            after.push(Span::styled(
                format!(" −{}", detail.deletions),
                Theme::error(),
            ));
        }
        let open = matches!(
            summary.state,
            PullRequestState::Open | PullRequestState::Draft
        );
        if open && detail.mergeable == PullRequestMergeable::Conflicting {
            after.push(Span::styled("  conflicts", Theme::error()));
        }
    }
    let mut commits = commits(summary);
    if summary.repos.is_empty() {
        facts.append(&mut commits);
    }
    facts.retain(|fact| !fact.is_empty());
    let facts: String = facts.iter().map(|fact| format!(" · {fact}")).collect();
    let kept: usize = after.iter().map(|span| display_width(&span.content)).sum();
    let room = width.saturating_sub(1 + state.len() + kept);
    let mut spans = vec![
        Span::raw(" "),
        Span::styled(state, style),
        Span::styled(truncate_one_line(&facts, room), Theme::dim()),
    ];
    spans.extend(after);
    lines.push(Line::from(spans));
    let repos = commits.into_iter().map(|at| (at, Theme::dim())).collect();
    lines.extend(fact_lines(repos, width));
    lines
}

/// Whose the one on screen is, when it is another session's than the one
/// `/pr` is of: who links it.
pub(super) fn linked_by(linkers: &[Linker], width: usize) -> Vec<Line<'static>> {
    let titles: Vec<&str> = linkers.iter().map(|linker| &*linker.title).collect();
    if titles.is_empty() {
        return Vec::new();
    }
    let text = format!("Linked by {}", titles.join(", "));
    let mut lines = indented_wrapped_lines(&text, 1, width, Theme::dim());
    lines.push(Line::default());
    lines
}

/// Every row of `listed` under the numbers. `unread` says why it, or a newer
/// state of it, could not be read.
pub(super) fn body_lines(
    listed: &Listed<'_>,
    detail: Option<&PullRequestDetail>,
    unread: Option<&str>,
    width: usize,
) -> Vec<Line<'static>> {
    let summary = listed.summary.or(detail.map(|detail| &detail.summary));
    let watched = listed.link.is_some_and(|link| link.watched);
    let mut lines = summary
        .map(|summary| head_lines(summary, detail, watched, width))
        .unwrap_or_default();
    if let Some(why) = unread {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        let text = format!("could not read #{}: {why}", listed.id.number);
        lines.extend(indented_wrapped_lines(&text, 1, width, Theme::warning()));
    }
    let Some(detail) = detail else {
        if unread.is_none() {
            lines.push(Line::default());
            lines.push(Line::from(Span::styled(" Loading", Theme::dim())));
        }
        return lines;
    };
    lines.extend(check_lines(detail, width));
    lines.push(Line::default());
    lines.push(review_line(detail));
    lines.extend(thread_lines(detail, width));
    lines.extend(comment_lines(detail, width));
    let description = without_comments(&detail.body);
    if !description.trim().is_empty() {
        section(&mut lines, "Description", String::new());
        lines.extend(indented(markdown(&description, width - width.min(4)), 3));
    }
    lines
}

/// `label` and what follows it, after a blank row.
fn section(lines: &mut Vec<Line<'static>>, label: &str, extra: String) {
    lines.push(Line::default());
    lines.push(Line::from(vec![
        Span::styled(format!(" {label}"), Theme::text_strong()),
        Span::styled(format!("  {extra}"), Theme::dim()),
    ]));
}

fn indented(
    lines: impl IntoIterator<Item = Line<'static>>,
    by: usize,
) -> impl Iterator<Item = Line<'static>> {
    lines.into_iter().map(move |mut line| {
        line.spans.insert(0, Span::raw(" ".repeat(by)));
        line
    })
}

fn check_lines(detail: &PullRequestDetail, width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if detail.checks.is_empty() {
        section(&mut lines, "Checks", "none".to_owned());
        return lines;
    }
    section(&mut lines, "Checks", String::new());
    let mut passed = 0;
    let mut skipped = 0;
    // In the daemon's order: failing first.
    for check in &detail.checks {
        let (mark, word, style) = match check.status {
            PullRequestCheckStatus::Passed => {
                passed += 1;
                continue;
            }
            PullRequestCheckStatus::Skipped | PullRequestCheckStatus::Neutral => {
                skipped += 1;
                continue;
            }
            PullRequestCheckStatus::Failed => ("✗", "failed", Theme::error()),
            PullRequestCheckStatus::Running => ("●", "running", Theme::warning()),
            PullRequestCheckStatus::Pending => ("○", "pending", Theme::warning()),
            PullRequestCheckStatus::Cancelled => ("✗", "cancelled", Theme::warning()),
            // `Unknown`, or a status a newer daemon sends.
            _ => ("?", "unknown", Theme::dim()),
        };
        lines.push(check_line(check, mark, word, style, width));
    }
    let mut rest = Vec::new();
    if passed > 0 {
        rest.push(Span::styled(
            format!("   ✓ {passed} passed"),
            Theme::success(),
        ));
    }
    let more = (detail.checks_total as usize).saturating_sub(detail.checks.len());
    for (checks, word) in [(skipped, "skipped"), (more, "more")] {
        if checks > 0 {
            let lead = if rest.is_empty() { "     " } else { " · " };
            rest.push(Span::styled(format!("{lead}{checks} {word}"), Theme::dim()));
        }
    }
    if !rest.is_empty() {
        lines.push(Line::from(rest));
    }
    lines
}

fn check_line(
    check: &PullRequestCheck,
    mark: &str,
    word: &str,
    style: Style,
    width: usize,
) -> Line<'static> {
    let lead = format!("   {mark} {word:<10}");
    let room = width.saturating_sub(display_width(&lead));
    let name = truncate_one_line(&check.name, room);
    let required = (check.required == Some(true)).then(|| "required".to_owned());
    let about: Vec<String> = check.workflow.clone().into_iter().chain(required).collect();
    let about = truncate_one_line(
        &format!("  {}", about.join(" · ")),
        room.saturating_sub(display_width(&name)),
    );
    Line::from(vec![
        Span::styled(lead, style),
        Span::styled(name, Theme::text()),
        Span::styled(about, Theme::dim()),
    ])
}

fn review_line(detail: &PullRequestDetail) -> Line<'static> {
    let (word, style) = match detail.review {
        PullRequestReview::Approved => ("approved", Theme::success()),
        PullRequestReview::ChangesRequested => ("changes requested", Theme::error()),
        PullRequestReview::Required => ("required", Theme::warning()),
        PullRequestReview::None => ("none", Theme::dim()),
        // `Unknown`, or a value a newer daemon sends.
        _ => ("unknown", Theme::dim()),
    };
    let mut spans = vec![
        Span::styled(" Review", Theme::text_strong()),
        Span::styled(format!("  {word}"), style),
    ];
    let reviewers = reviewers(detail);
    if !reviewers.is_empty() {
        spans.push(Span::styled(
            format!(" by {}", reviewers.join(", ")),
            Theme::dim(),
        ));
    }
    Line::from(spans)
}

/// Whose last verdict is what the review stands at.
pub(super) fn reviewers(detail: &PullRequestDetail) -> Vec<&str> {
    let decided = match detail.review {
        PullRequestReview::Approved => PullRequestVerdict::Approved,
        PullRequestReview::ChangesRequested => PullRequestVerdict::ChangesRequested,
        _ => return Vec::new(),
    };
    let mut last: Vec<(&str, PullRequestVerdict)> = Vec::new();
    for post in &detail.posts {
        // A comment leaves the verdict before it standing.
        let Some(verdict) = post
            .verdict
            .filter(|verdict| *verdict != PullRequestVerdict::Commented)
        else {
            continue;
        };
        last.retain(|(author, _)| *author != post.author);
        last.push((&post.author, verdict));
    }
    last.retain(|(_, verdict)| *verdict == decided);
    last.into_iter().map(|(author, _)| author).collect()
}

/// `shown`, and how many older ones were not read.
fn how_many(shown: usize, older: u32) -> String {
    match older {
        0 => shown.to_string(),
        older => format!("{shown} · {older} older not shown"),
    }
}

fn thread_lines(detail: &PullRequestDetail, width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let open: Vec<_> = detail
        .threads
        .iter()
        .filter(|thread| thread.state != PullRequestThreadState::Resolved)
        .collect();
    if open.is_empty() && detail.older_threads == 0 {
        return lines;
    }
    section(
        &mut lines,
        "Unresolved",
        how_many(open.len(), detail.older_threads),
    );
    for (index, thread) in open.into_iter().enumerate() {
        if index > 0 {
            lines.push(Line::default());
        }
        let place = match thread.line {
            Some(line) => format!("{}:{line}", thread.path),
            None => thread.path.clone(),
        };
        let mut spans = vec![Span::styled(format!("   {place}"), Theme::accent())];
        if thread.state == PullRequestThreadState::Outdated {
            spans.push(Span::styled("  outdated", Theme::dim()));
        }
        lines.push(Line::from(spans));
        for (index, post) in thread.comments.iter().enumerate() {
            // The ones not read are between the first and the newest.
            if index == 1 && thread.more_comments > 0 {
                lines.push(Line::from(Span::styled(
                    format!("   … {} more", thread.more_comments),
                    Theme::dim(),
                )));
            }
            lines.extend(post_lines(post, width));
        }
    }
    lines
}

/// The comments, and the reviews that say something.
fn comment_lines(detail: &PullRequestDetail, width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let said: Vec<_> = detail
        .posts
        .iter()
        .filter(|post| !without_comments(&post.body).trim().is_empty())
        .collect();
    if said.is_empty() && detail.older_posts == 0 {
        return lines;
    }
    section(
        &mut lines,
        "Comments",
        how_many(said.len(), detail.older_posts),
    );
    for (index, post) in said.into_iter().enumerate() {
        if index > 0 {
            lines.push(Line::default());
        }
        lines.extend(post_lines(post, width));
    }
    lines
}

/// Who wrote `post`, and its text beside them.
fn post_lines(post: &PullRequestPost, width: usize) -> Vec<Line<'static>> {
    let author = display_width(&post.author);
    let beside = author <= AUTHOR_COLUMNS;
    let indent = 3 + if beside { author + 2 } else { 2 };
    let text = markdown(
        &without_comments(&post.body),
        width.saturating_sub(indent + 1),
    );
    let mut lines: Vec<_> = indented(text, indent).collect();
    let author = Span::styled(format!("   {}", post.author), Theme::dim());
    if let (true, Some(first)) = (beside, lines.first_mut()) {
        first.spans[0] = author;
        first.spans.insert(1, Span::raw("  "));
    } else {
        lines.insert(0, Line::from(author));
    }
    lines
}

/// `text` rendered at `width`, without blank rows around it.
fn markdown(text: &str, width: usize) -> Vec<Line<'static>> {
    // It keeps two columns for the transcript's edges, which a panel has not.
    let mut lines = render_assistant_content(text.trim(), width.max(1) + 2).lines;
    while lines.last().is_some_and(|line| line.width() == 0) {
        lines.pop();
    }
    lines
}

/// Markdown `text` without its HTML comments, which a forge hides too: pull
/// request templates and bots leave many. Those inside a line or a code block
/// stay.
pub(super) fn without_comments(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut fence = None;
    let mut commented = false;
    for line in text.split_inclusive('\n') {
        if let Some(open) = fence {
            if is_closing_fence(line.trim_end(), open) {
                fence = None;
            }
            kept.push_str(line);
            continue;
        }
        if !commented {
            fence = parse_opening_fence(line.trim_end());
        }
        let mut rest = line;
        loop {
            if commented {
                let Some((_, after)) = rest.split_once("-->") else {
                    break;
                };
                commented = false;
                rest = after;
                // Its line goes with it, unless something else is on it.
                if rest.trim().is_empty() {
                    break;
                }
            }
            let Some(after) = rest.trim_start().strip_prefix("<!--") else {
                kept.push_str(rest);
                break;
            };
            commented = true;
            rest = after;
        }
    }
    kept
}
