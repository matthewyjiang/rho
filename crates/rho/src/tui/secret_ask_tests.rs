use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use pretty_assertions::assert_eq;
use rho_protocol::{SecretValue, SessionSecretAsk};
use tokio::sync::oneshot;

use super::{ComposerMode, Refusal, SecretAskComposer, SecretKey, SecretReply};

fn composer() -> SecretAskComposer {
    let (reply, _) = oneshot::channel();
    let ask = SessionSecretAsk::new("TOKEN", None);
    SecretAskComposer::new(ask, reply)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// One case: a prompt `prepare` set up, `pasted` and `typed` into, then
/// `last` pressed.
struct Case {
    case: &'static str,
    prepare: fn(&mut SecretAskComposer),
    pasted: &'static str,
    typed: &'static str,
    last: KeyEvent,
    /// The outcome of `last`, and why the prompt then says Enter sent
    /// nothing, if it does.
    expected: (SecretKey, Option<Refusal>),
}

impl Case {
    fn run(&self) -> (SecretKey, Option<Refusal>) {
        let mut composer = composer();
        (self.prepare)(&mut composer);
        composer.insert_text(self.pasted);
        for ch in self.typed.chars() {
            assert_eq!(composer.apply_key(key(KeyCode::Char(ch))), SecretKey::Kept);
        }
        let outcome = composer.apply_key(self.last);
        (outcome, composer.refused)
    }
}

fn asking(_: &mut SecretAskComposer) {}

fn refused_blank(composer: &mut SecretAskComposer) {
    assert_eq!(composer.apply_key(key(KeyCode::Enter)), SecretKey::Kept);
}

// Covers: Enter sends only a secret of at least the ask's length, trimmed
// as a pasted key needs; a blank or short Enter sends nothing and says so
// until the person types;
// Esc and Ctrl+C decline whatever was typed; and once the request closed
// elsewhere, only Enter or Esc do anything: they dismiss the prompt.
// Owner: secret ask prompt
#[test]
fn the_prompt_sends_only_what_the_person_meant() {
    let save = |value: &str| SecretKey::Reply(SecretReply::Save(SecretValue::new(value)));
    let decline = || SecretKey::Reply(SecretReply::Decline);
    let enter = key(KeyCode::Enter);
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    let case = |case, prepare, pasted, typed, last, expected| Case {
        case,
        prepare,
        pasted,
        typed,
        last,
        expected,
    };
    let cases = [
        case(
            "blank",
            asking,
            "",
            "",
            enter,
            (SecretKey::Kept, Some(Refusal::Blank)),
        ),
        case(
            "spaces",
            asking,
            "",
            "   ",
            enter,
            (SecretKey::Kept, Some(Refusal::Blank)),
        ),
        case(
            "trimmed",
            asking,
            " tok",
            "-pty-k ",
            enter,
            (save("tok-pty-k"), None),
        ),
        case(
            "short",
            asking,
            "",
            " tok-pty ",
            enter,
            (SecretKey::Kept, Some(Refusal::Short { min: 8 })),
        ),
        case(
            "refused, typed",
            refused_blank,
            "",
            "t",
            key(KeyCode::Left),
            (SecretKey::Kept, None),
        ),
        case(
            "refused, moved",
            refused_blank,
            "",
            "",
            key(KeyCode::Left),
            (SecretKey::Kept, Some(Refusal::Blank)),
        ),
        case(
            "esc",
            asking,
            "",
            "tok",
            key(KeyCode::Esc),
            (decline(), None),
        ),
        case("ctrl+c", asking, "", "tok", ctrl_c, (decline(), None)),
        case(
            "closed, enter",
            SecretAskComposer::close,
            "tok",
            "tok",
            enter,
            (SecretKey::Dismiss, None),
        ),
        case(
            "closed, ctrl+c",
            SecretAskComposer::close,
            "",
            "tok",
            ctrl_c,
            (SecretKey::Kept, None),
        ),
    ];
    for case in cases {
        assert_eq!(case.run(), case.expected, "{}", case.case);
    }
}

// Covers: a prompt whose request closed while the person typed keeps none
// of it, and takes none of what they paste after.
// Owner: secret ask prompt
#[test]
fn a_closed_prompt_keeps_nothing_typed() {
    let mut composer = composer();
    composer.insert_text("tok");
    composer.close();
    composer.insert_text("-rest");
    assert_eq!(composer.editor.value, "");
}

// Covers: going to the message from a prompt whose request is over closes it,
// rather than leaving it to wait for input above the message.
// Owner: pure focus policy
#[test]
fn a_closed_prompt_does_not_wait_beside_the_message() {
    for (closed, waits) in [(true, false), (false, true)] {
        let mut app = crate::tui::tests::test_app();
        app.input_ui.set_text("a draft".into());
        let mut prompt = composer();
        if closed {
            prompt.close();
        }
        app.input_ui.set_composer(ComposerMode::SecretAsk(prompt));

        app.go_to_message();

        assert!(matches!(app.input_ui.composer(), ComposerMode::Input));
        let still_open = app.input_ui.request_or_composer().is_request();
        assert_eq!(still_open, waits, "closed: {closed}");
    }
}
