use std::time::Duration;

use pretty_assertions::assert_eq;

use rho_protocol::display::{NotificationItem, NotificationUrgency};

use super::*;

// Covers: a failed process item uses the name, but the plain card keeps the command, and keeps its
// output as verbatim card output rather than markdown body text; typed, it
// is one failed item about the process, which needs the reader.
// Owner: process notification presentation.
#[test]
fn failed_process_card_names_the_job_and_keeps_command_and_verbatim_output() {
    let row = ProcessNotification {
        process_id: "891ba4bc".into(),
        command: "cargo test".into(),
        title: Some("Run tests".into()),
        state: State::Exited,
        exit_code: Some(101),
        output: "```rust\npanic!()\n```\n".into(),
        terminal_detail: None,
        note: None,
        elapsed: Duration::from_secs(65),
    }
    .row();

    let process = || NotificationSubject::Process {
        id: "891ba4bc".into(),
    };
    let info = row.info.expect("a process card is typed");
    assert_eq!(
        (info.urgency, info.subject, info.items),
        (
            NotificationUrgency::NeedsYou,
            process(),
            vec![NotificationItem::new(
                NotificationOutcome::Failed,
                NotificationUrgency::NeedsYou,
                NotificationTone::Error,
                process(),
                "Failed (exit 101) · Run tests"
            )],
        )
    );
    assert_eq!(
        row.card,
        NotificationCard {
            title: "Failed (exit 101) · cargo test".into(),
            sender: "process".into(),
            recipient: "parent".into(),
            delivery: NotificationDelivery::Received,
            tone: NotificationTone::Error,
            preview: NotificationPreview::Truncated,
            visibility: NotificationVisibility::Conversation,
            reference: Some("891ba4bc".into()),
            subtitle: Some("ran 1m 05s".into()),
            body: String::new(),
            output: Some("```rust\npanic!()\n```".into()),
            details: vec![
                "process: 891ba4bc".into(),
                "command: cargo test".into(),
                "exit code: 101".into(),
            ],
        }
    );
}

// Covers: a long output's excerpt holds its end, where a failed build says why,
// and says that the start is left out, within the budget.
// Owner: process notification presentation.
#[test]
fn long_output_excerpt_keeps_the_end_and_says_so() {
    let output = format!("{}error: é", "compiling\n".repeat(1000));
    let excerpt = excerpt_output(output.clone(), output_excerpt_budget());
    assert!(excerpt.len() <= output_excerpt_budget());
    let (note, end) = excerpt.split_once('\n').unwrap();
    assert!(note.contains(&output.len().to_string()), "{note}");
    assert!(end.starts_with("compiling\n"));
    assert!(end.ends_with("\nerror: é"));

    assert_eq!(excerpt_output("all".into(), 3), "all");
}
