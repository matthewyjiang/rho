//! The transcript row for what the user answered on surfaces.

use rho_protocol::display::{
    NotificationAnswer, NotificationCard, NotificationDelivery, NotificationOutcome,
    NotificationPreview, NotificationSubject, NotificationTone, NotificationVisibility,
};

use super::{SurfaceAction, SurfaceAnswer};
use crate::{display_transcript::NotificationRow, title::shorten};

/// Where a row stops adding answers: past what a wide window shows on one
/// line. Opened, it has them all.
const LINE_CHARS: usize = 200;

/// The one row of the `actions` a turn takes at once: the answer, or how
/// many and what they were, on one line; opened, each question with its
/// answer. Routine, since the user did it.
pub(crate) fn answered_row(actions: &[SurfaceAction]) -> NotificationRow {
    let answers: Vec<&SurfaceAnswer> = actions.iter().flat_map(|action| &action.answers).collect();
    let mut surfaces: Vec<&str> = Vec::new();
    for action in actions {
        if !surfaces.contains(&action.surface.as_str()) {
            surfaces.push(&action.surface);
        }
    }
    let body: Vec<String> = answers.iter().map(|answer| listed(answer)).collect();
    let card = NotificationCard {
        title: title(&answers),
        sender: "user".into(),
        recipient: "session".into(),
        delivery: NotificationDelivery::Received,
        tone: NotificationTone::Neutral,
        preview: NotificationPreview::Truncated,
        visibility: NotificationVisibility::Conversation,
        reference: None,
        subtitle: Some(format!("on surface {}", surfaces.join(", "))),
        body: body.join("\n"),
        output: None,
        details: Vec::new(),
    };
    NotificationRow::single(
        card,
        NotificationSubject::Answer,
        NotificationOutcome::Update,
    )
    .with_answers(
        answers
            .iter()
            .map(|answer| NotificationAnswer::new(answer.question.clone(), &answer.reply))
            .collect(),
        /*resolution*/ None,
    )
}

fn title(answers: &[&SurfaceAnswer]) -> String {
    let short = |text: &str| shorten(text.split_whitespace().collect::<Vec<_>>().join(" "));
    match answers {
        [answer] => {
            let reply = short(&answer.reply);
            let Some(question) = answer.question.as_deref().map(short) else {
                return reply;
            };
            let gap = if question.ends_with(['?', '!', '.', ':', '…']) {
                " "
            } else {
                ": "
            };
            format!("{question}{gap}{reply}")
        }
        answers => {
            let mut line = format!("{} answers:", answers.len());
            for (index, answer) in answers.iter().enumerate() {
                if line.chars().count() > LINE_CHARS {
                    line.push_str(", …");
                    break;
                }
                line.push_str(if index == 0 { " " } else { ", " });
                line.push_str(&short(&answer.reply));
            }
            line
        }
    }
}

/// `answer` as an item of a Markdown list, which shows its text as it is.
fn listed(answer: &SurfaceAnswer) -> String {
    let reply: Vec<String> = answer.reply.lines().map(escaped).collect();
    // Two spaces end a line and go on in the same item.
    let reply = reply.join("  \n  ");
    match &answer.question {
        Some(question) => format!("- **{}** {reply}", escaped(question)),
        None => format!("- {reply}"),
    }
}

/// `line` as Markdown that shows its characters.
pub(crate) fn escaped(line: &str) -> String {
    let mut markdown = String::with_capacity(line.len());
    // These start a list, a heading or a quote, but only at a line's start,
    // a list's number before its mark.
    let start = line.trim_start();
    let mark = start.trim_start_matches(|ch: char| ch.is_ascii_digit());
    let numbered = mark.len() < start.len();
    let opens = match mark.chars().next() {
        Some('.' | ')') => numbered,
        Some('-' | '+' | '#' | '>' | '=') => !numbered,
        _ => false,
    }
    .then_some(line.len() - mark.len());
    for (at, ch) in line.char_indices() {
        // Four spaces at a line's start would make it code.
        if at < line.len() - start.len() {
            markdown.push('\u{a0}');
            continue;
        }
        let marks = matches!(
            ch,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '&' | '~' | '|' | '$'
        );
        if marks || opens == Some(at) {
            markdown.push('\\');
        }
        markdown.push(ch);
    }
    markdown
}

#[cfg(test)]
#[path = "answer_card_tests.rs"]
mod tests;
