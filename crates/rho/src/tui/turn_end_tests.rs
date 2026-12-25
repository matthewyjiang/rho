use pretty_assertions::assert_eq;

use super::{TurnEnd, TurnReceipt};
use crate::subagent::{RunState, RunStatus};
use crate::tui::{tests::test_app, Entry, QueuedPrompt};

// Covers: a failed turn offers Up only when Up brings that prompt back, not
// one another client sent, nor one that failed before its row showed, nor
// while a queued message comes back first.
// Owner: turn receipts (a PTY has no second client's prompt to fail)
#[test]
fn a_failed_turn_offers_up_only_for_its_own_prompt() {
    let cases = [
        ("sent here", "add tests", Some("add tests"), false, true),
        (
            "sent by another client",
            "fix it",
            Some("add tests"),
            false,
            false,
        ),
        ("failed before its row", "fix it", None, false, false),
        (
            "with a message queued",
            "add tests",
            Some("add tests"),
            true,
            false,
        ),
    ];
    for (name, sent_here, prompt, queued, offers) in cases {
        let mut app = test_app();
        app.input_ui.push_history_if_new(sent_here);
        app.insert_entry(&Entry::User("fix it".into()));
        app.insert_entry(&Entry::Assistant("fixed".into()));
        app.turn.set_current_turn_start(Some(app.history.len()));
        if let Some(prompt) = prompt {
            app.insert_entry(&Entry::User(prompt.into()));
        }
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

// Covers: a subagent's view says how its run ended once it was cut short, and
// names no time that its status lacks.
// Owner: turn receipts (pure read of a run's status)
#[test]
fn a_run_cut_short_says_how_it_ended() {
    let cases = [
        (RunState::Running, None, None),
        (RunState::Ok, Some(107), None),
        (
            RunState::Stopped,
            Some(107),
            Some((TurnEnd::Stopped, Some(7))),
        ),
        (RunState::Error, None, Some((TurnEnd::Failed, None))),
    ];
    for (state, finished_at, expected) in cases {
        let status = RunStatus {
            state,
            started_at: Some(100),
            finished_at,
            ..RunStatus::default()
        };
        let shown = TurnReceipt::of_run(&status)
            .map(|receipt| (receipt.end, receipt.took.map(|took| took.as_secs())));
        assert_eq!(shown, expected, "{state:?}");
    }
}
