use pretty_assertions::assert_eq;

use super::TurnEnd;
use crate::tui::{tests::test_app, Entry, QueuedPrompt};

// Covers: a failed turn offers Up only when Up brings that prompt back, not
// one another client sent, nor while a queued message comes back first.
// Owner: turn receipts (a PTY has no second client's prompt to fail)
#[test]
fn a_failed_turn_offers_up_only_for_its_own_prompt() {
    let cases = [
        ("sent here", "fix it", false, true),
        ("sent by another client", "something else", false, false),
        ("with a message queued", "fix it", true, false),
    ];
    for (name, sent_here, queued, offers) in cases {
        let mut app = test_app();
        app.input_ui.push_history_if_new(sent_here);
        app.insert_entry(&Entry::User("fix it".into()));
        if queued {
            app.pending.push_follow_up(QueuedPrompt {
                prompt: "next".into(),
                display_prompt: "next".into(),
                paste_segments: Vec::new(),
                media: Vec::new(),
            });
        }

        app.show_turn_end(TurnEnd::Failed, /*took*/ None);

        let offered = match app.history.last() {
            Some(Entry::Assistant(row)) => row.receipt.map(|receipt| receipt.up_recalls_prompt),
            _ => None,
        };
        assert_eq!(offered, Some(offers), "{name}");
    }
}
