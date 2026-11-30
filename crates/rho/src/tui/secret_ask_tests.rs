use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use pretty_assertions::assert_eq;
use rho_protocol::{SecretAsk, SecretValue};
use tokio::sync::oneshot;

use super::{SecretAskComposer, SecretReply};

fn composer() -> SecretAskComposer {
    let (reply, _) = oneshot::channel();
    let ask = SecretAsk {
        server: "probe".into(),
        name: "TOKEN".into(),
        reason: None,
    };
    SecretAskComposer::new(ask, reply, /*restore_side*/ false)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// Types `typed`, then presses `last`; returns the reply and whether the
/// prompt then says the field needs a value.
fn press(typed: &str, last: KeyCode) -> (Option<SecretReply>, bool) {
    let mut composer = composer();
    for ch in typed.chars() {
        assert_eq!(composer.apply_key(key(KeyCode::Char(ch))), None);
    }
    let reply = composer.apply_key(key(last));
    (reply, composer.blank_refused)
}

// Covers: Enter sends only a non-blank secret, trimmed as a pasted key needs;
// a blank Enter sends nothing and says so; Esc declines whatever was typed
// Owner: secret ask prompt
#[test]
fn enter_sends_only_a_non_blank_secret() {
    assert_eq!(press("", KeyCode::Enter), (None, true));
    assert_eq!(press("   ", KeyCode::Enter), (None, true));
    assert_eq!(
        press(" tok-pty ", KeyCode::Enter),
        (Some(SecretReply::Save(SecretValue::new("tok-pty"))), false)
    );
    assert_eq!(
        press("tok", KeyCode::Esc),
        (Some(SecretReply::Decline), false)
    );
}

// Covers: the refusal notice stays until the person types, then clears
// Owner: secret ask prompt
#[test]
fn typing_clears_the_blank_refusal() {
    let mut composer = composer();
    assert_eq!(composer.apply_key(key(KeyCode::Enter)), None);
    assert!(composer.blank_refused);
    assert_eq!(composer.apply_key(key(KeyCode::Left)), None);
    assert!(composer.blank_refused);
    assert_eq!(composer.apply_key(key(KeyCode::Char('t'))), None);
    assert!(!composer.blank_refused);
}
