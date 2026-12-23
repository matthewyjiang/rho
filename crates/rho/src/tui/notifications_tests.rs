use crossterm::event::Event;
use pretty_assertions::assert_eq;

use super::{Notification, NotificationChannel, TerminalNotifier};
use crate::tui::UserWait;

/// Environment variables visible to `detect`.
type Vars = &'static [(&'static str, &'static str)];

#[test]
fn detect_prefers_bell_inside_multiplexers() {
    let cases: [(&str, Vars, NotificationChannel); 7] = [
        (
            "iterm",
            &[("TERM_PROGRAM", "iTerm.app")],
            NotificationChannel::Osc9,
        ),
        (
            "ghostty term",
            &[("TERM", "xterm-ghostty")],
            NotificationChannel::Osc9,
        ),
        (
            "kitty",
            &[("KITTY_WINDOW_ID", "1")],
            NotificationChannel::Osc9,
        ),
        (
            "tmux inside kitty",
            &[
                ("KITTY_WINDOW_ID", "1"),
                ("TMUX", "/tmp/tmux-1/default,1,0"),
            ],
            NotificationChannel::Bell,
        ),
        (
            "screen inside wezterm",
            &[("TERM_PROGRAM", "WezTerm"), ("STY", "1.pts-0")],
            NotificationChannel::Bell,
        ),
        (
            "apple terminal",
            &[("TERM_PROGRAM", "Apple_Terminal")],
            NotificationChannel::Bell,
        ),
        ("unknown", &[], NotificationChannel::Bell),
    ];
    for (case, vars, expected) in cases {
        let channel = NotificationChannel::detect(|key| {
            vars.iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| (*value).to_string())
        });
        assert_eq!(channel, expected, "{case}");
    }
}

#[derive(Clone)]
enum Step {
    Terminal(Event),
    TurnEnded(Option<Notification>),
    Wait(UserWait),
    /// The event loop is about to wait for input.
    Idle,
}

#[test]
fn notifies_unfocused_user_once_per_wait() {
    use Notification::{TurnFailed, TurnFinished};
    use Step::{Idle, Terminal, TurnEnded, Wait};
    let away = Terminal(Event::FocusLost);
    let back = Terminal(Event::FocusGained);
    let approval = Wait(UserWait::Approval);
    let finished = TurnEnded(Some(TurnFinished));
    let failed = TurnEnded(Some(TurnFailed));
    let cases: [(&str, Vec<Step>, Vec<Notification>); 6] = [
        (
            "finished turn while away",
            vec![away.clone(), finished.clone(), Idle, Idle],
            vec![TurnFinished],
        ),
        (
            "back-to-back turns notify once, as the last one ended",
            vec![away.clone(), finished.clone(), failed, Idle],
            vec![TurnFailed],
        ),
        (
            "stopping the follow-up says nothing of the turn before",
            vec![away.clone(), finished.clone(), TurnEnded(None), Idle],
            vec![],
        ),
        (
            "every approval needs an answer",
            vec![
                away.clone(),
                approval.clone(),
                approval.clone(),
                finished.clone(),
                Idle,
            ],
            vec![
                Notification::Wait(UserWait::Approval),
                Notification::Wait(UserWait::Approval),
                TurnFinished,
            ],
        ),
        (
            "focused user is not interrupted",
            vec![approval, finished.clone(), Idle],
            vec![],
        ),
        (
            "focus returns before the loop idles",
            vec![away, finished, back, Idle],
            vec![],
        ),
    ];
    for (case, steps, expected) in cases {
        let mut notifier = TerminalNotifier::new(NotificationChannel::Osc9);
        let mut sent = Vec::new();
        for step in steps {
            let notification = match step {
                Terminal(event) => {
                    notifier.observe_focus(&event);
                    None
                }
                TurnEnded(says) => {
                    notifier.turn_ended(says);
                    None
                }
                Wait(wait) => Some(Notification::Wait(wait)),
                Idle => notifier.take_ready(),
            };
            sent.extend(
                notification.and_then(|notification| notifier.encode(notification, "Fix login")),
            );
        }
        let expected: Vec<Vec<u8>> = expected
            .into_iter()
            .map(|says| NotificationChannel::Osc9.encode(says.message(), "Fix login"))
            .collect();
        assert_eq!(sent, expected, "{case}");
    }
}

// Covers: a session name with a control character, as a rename or a folder
// can give it, must not end the escape sequence and write the rest of itself
// to the terminal.
// Owner: notification encoding
#[test]
fn a_session_name_cannot_break_out_of_the_sequence() {
    assert_eq!(
        String::from_utf8(NotificationChannel::Osc9.encode("turn finished", "a\x07b\x1b]c")),
        Ok("\x1b]9;rho: turn finished · a b ]c\x07".to_string())
    );
}

// Covers: a session at rest is seen once, when it shows in a focused
// terminal, and waits for that while the focus is away or another screen,
// such as a subagent's, covers it.
// Owner: seen policy; the PTY test covers that the event loop follows it.
#[test]
fn a_rested_session_is_seen_once_the_person_looks_at_it() {
    // Each look: the terminal's event before it, if any, whether the session
    // is on screen, and whether it is seen then.
    type Looks = Vec<(Option<Event>, bool, bool)>;
    let cases: [(&str, Looks); 3] = [
        ("watched", vec![(None, true, true), (None, true, false)]),
        (
            "focus away, then back",
            vec![
                (Some(Event::FocusLost), true, false),
                (Some(Event::FocusGained), true, true),
                (None, true, false),
            ],
        ),
        (
            "hidden, then shown",
            vec![(None, false, false), (None, true, true)],
        ),
    ];
    for (case, looks) in cases {
        let mut notifier = TerminalNotifier::new(NotificationChannel::Osc9);
        notifier.session_rested();
        for (at, (event, on_screen, seen)) in looks.into_iter().enumerate() {
            if let Some(event) = event {
                notifier.observe_focus(&event);
            }
            assert_eq!(notifier.take_seen(on_screen), seen, "{case}: look {at}");
        }
    }
}
