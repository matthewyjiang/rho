//! The keys `key` presses and `type` types, named as the model writes them
//! and described as the browser's key events want them.
//!
//! Key names follow `KeyboardEvent.key` (`Enter`, `ArrowUp`), case-blind,
//! and also take the X11 names models write for the computer use tool
//! (`Return`, `BackSpace`, `Page_Down`). Codes follow a US keyboard.

use rho_browser::cdp::input::{DispatchKeyEvent, KeyEventKind, Modifiers};
use rho_browser::cdp::Command;
use unicode_segmentation::UnicodeSegmentation;

pub(super) const SELECT_ALL: &str = if cfg!(target_os = "macos") {
    "meta+a"
} else {
    "ctrl+a"
};

// NEXT_MAJOR(rho-browser): move commands into DispatchKeyEvent and drop KeyPress.
#[derive(serde::Serialize)]
pub(super) struct KeyPress {
    #[serde(flatten)]
    event: DispatchKeyEvent,
    #[serde(skip_serializing_if = "Option::is_none")]
    commands: Option<[&'static str; 1]>,
}

impl Command for KeyPress {
    const METHOD: &'static str = DispatchKeyEvent::METHOD;
    type Response = <DispatchKeyEvent as Command>::Response;
}

// CDP bypasses AppKit, which normally supplies the editing command on macOS.
pub(super) fn dispatch(event: DispatchKeyEvent) -> KeyPress {
    let commands = if cfg!(target_os = "macos")
        && event.kind == KeyEventKind::RawKeyDown
        && event.modifiers == Modifiers::META
    {
        match event.key.as_str() {
            "a" | "A" => Some(["selectAll"]),
            "c" | "C" => Some(["copy"]),
            "x" | "X" => Some(["cut"]),
            "v" | "V" => Some(["paste"]),
            "z" | "Z" => Some(["undo"]),
            _ => None,
        }
    } else {
        None
    };
    KeyPress { event, commands }
}

/// One key, pressed with `modifiers` held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Chord {
    pub(super) modifiers: Modifiers,
    pub(super) key: Key,
}

/// A key as the browser's key events describe it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Key {
    /// `KeyboardEvent.key`, such as `a` or `Enter`.
    pub(super) key: String,
    /// `KeyboardEvent.code`, such as `KeyA`; none for a character with no
    /// key of its own here.
    pub(super) code: Option<&'static str>,
    /// The legacy `keyCode`.
    pub(super) key_code: Option<u32>,
    /// What the key types, if anything.
    pub(super) text: Option<String>,
}

impl Key {
    /// The event of pressing this key with `modifiers` held: one that types
    /// its text, if it has any and no modifier but shift is held. Chrome
    /// typed the text of alt+a and meta+a into a field, and selected all for
    /// ctrl+a sent without it (chrome-headless-shell 158, Linux).
    pub(super) fn down(&self, modifiers: Modifiers) -> DispatchKeyEvent {
        let text = self
            .text
            .clone()
            .filter(|_| modifiers.without(Modifiers::SHIFT) == Modifiers::NONE);
        let kind = match text {
            Some(_) => KeyEventKind::KeyDown,
            None => KeyEventKind::RawKeyDown,
        };
        self.event(kind, text, modifiers)
    }

    /// The event of releasing this key with `modifiers` still held.
    pub(super) fn up(&self, modifiers: Modifiers) -> DispatchKeyEvent {
        self.event(KeyEventKind::KeyUp, None, modifiers)
    }

    fn event(
        &self,
        kind: KeyEventKind,
        text: Option<String>,
        modifiers: Modifiers,
    ) -> DispatchKeyEvent {
        DispatchKeyEvent {
            kind,
            key: self.key.clone(),
            code: self.code.map(str::to_owned),
            text,
            windows_virtual_key_code: self.key_code,
            modifiers,
        }
    }
}

/// One step of typing a string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Typed {
    /// A key press, for a character a key types.
    Key(Key),
    /// One character no key types here, of one code point or more, inserted as
    /// an input method would.
    Text(String),
}

/// The modifiers in the order they are pressed, with their keys.
const MODIFIERS: [(Modifiers, &str, &str, u32); 4] = [
    (Modifiers::CTRL, "Control", "ControlLeft", 17),
    (Modifiers::ALT, "Alt", "AltLeft", 18),
    (Modifiers::META, "Meta", "MetaLeft", 91),
    (Modifiers::SHIFT, "Shift", "ShiftLeft", 16),
];

/// A key with a name of its own.
struct Named {
    /// The names the model may write for it, in lower case.
    names: &'static [&'static str],
    key: &'static str,
    code: &'static str,
    key_code: u32,
    text: Option<&'static str>,
}

const NAMED: [Named; 17] = [
    Named {
        names: &["enter", "return", "kp_enter"],
        key: "Enter",
        code: "Enter",
        key_code: 13,
        text: Some("\r"),
    },
    Named {
        names: &["tab"],
        key: "Tab",
        code: "Tab",
        key_code: 9,
        text: None,
    },
    Named {
        names: &["escape", "esc"],
        key: "Escape",
        code: "Escape",
        key_code: 27,
        text: None,
    },
    Named {
        names: &["backspace"],
        key: "Backspace",
        code: "Backspace",
        key_code: 8,
        text: None,
    },
    Named {
        names: &["delete", "del"],
        key: "Delete",
        code: "Delete",
        key_code: 46,
        text: None,
    },
    Named {
        names: &["insert"],
        key: "Insert",
        code: "Insert",
        key_code: 45,
        text: None,
    },
    Named {
        names: &["home"],
        key: "Home",
        code: "Home",
        key_code: 36,
        text: None,
    },
    Named {
        names: &["end"],
        key: "End",
        code: "End",
        key_code: 35,
        text: None,
    },
    Named {
        names: &["pageup", "page_up", "prior"],
        key: "PageUp",
        code: "PageUp",
        key_code: 33,
        text: None,
    },
    Named {
        names: &["pagedown", "page_down", "next"],
        key: "PageDown",
        code: "PageDown",
        key_code: 34,
        text: None,
    },
    Named {
        names: &["arrowup", "up"],
        key: "ArrowUp",
        code: "ArrowUp",
        key_code: 38,
        text: None,
    },
    Named {
        names: &["arrowdown", "down"],
        key: "ArrowDown",
        code: "ArrowDown",
        key_code: 40,
        text: None,
    },
    Named {
        names: &["arrowleft", "left"],
        key: "ArrowLeft",
        code: "ArrowLeft",
        key_code: 37,
        text: None,
    },
    Named {
        names: &["arrowright", "right"],
        key: "ArrowRight",
        code: "ArrowRight",
        key_code: 39,
        text: None,
    },
    Named {
        names: &["space"],
        key: " ",
        code: "Space",
        key_code: 32,
        text: Some(" "),
    },
    Named {
        names: &["capslock", "caps_lock"],
        key: "CapsLock",
        code: "CapsLock",
        key_code: 20,
        text: None,
    },
    Named {
        names: &["contextmenu", "menu"],
        key: "ContextMenu",
        code: "ContextMenu",
        key_code: 93,
        text: None,
    },
];

const FUNCTION_CODES: [&str; 12] = [
    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
];

/// The keys of the modifiers in `held`, in the order they are pressed.
pub(super) fn held(held: Modifiers) -> impl DoubleEndedIterator<Item = (Modifiers, Key)> {
    MODIFIERS
        .into_iter()
        .filter(move |(modifier, ..)| held.contains(*modifier))
        .map(|(modifier, key, code, key_code)| {
            let key = Key {
                key: key.to_owned(),
                code: Some(code),
                key_code: Some(key_code),
                text: None,
            };
            (modifier, key)
        })
}

/// The chords of `text`: a key (`Enter`), a chord joined with `+`
/// (`ctrl+a`), or several separated by spaces (`Backspace Backspace`).
pub(super) fn sequence(text: &str) -> Result<Vec<Chord>, String> {
    let chords = text
        .split_whitespace()
        .map(chord)
        .collect::<Result<Vec<_>, _>>()?;
    if chords.is_empty() {
        return Err(format!(
            "text names no key; write one such as \"Enter\" or \"{SELECT_ALL}\""
        ));
    }
    Ok(chords)
}

/// The modifiers `text` names, such as `shift` or `ctrl+shift`.
pub(super) fn modifiers(text: &str) -> Result<Modifiers, String> {
    text.split('+').try_fold(Modifiers::NONE, |held, name| {
        modifier(name)
            .map(|(modifier, ..)| held.with(modifier))
            .ok_or_else(|| {
                format!(
                    "modifiers must name ctrl, alt, shift or meta, joined with +; got \"{text}\""
                )
            })
    })
}

/// How `text` is typed: a key press for each character a key types, and
/// input-method text for the rest, one character as a reader sees it at a
/// time, so that the focus can be checked before each. A line break presses
/// Enter.
///
/// Seven texts in five kinds of field, among them emoji, combining marks and
/// a field with `maxlength`, ended up the same as when inserted in one go
/// (chrome-headless-shell 158). The page gets an `input` event for each.
pub(super) fn typing(text: &str) -> Vec<Typed> {
    let mut steps = Vec::new();
    for cluster in text.graphemes(/*is_extended*/ true) {
        let mut chars = cluster.chars();
        let key = match chars.next() {
            Some('\r' | '\n') => {
                steps.push(Typed::Key(named("enter").expect("Enter has a name")));
                // The other half of a `\r\n`.
                continue;
            }
            Some('\t') => named("tab"),
            Some(c @ ' '..='~') => Some(character(c)),
            _ => None,
        };
        let rest = match key {
            Some(key) => {
                steps.push(Typed::Key(key));
                chars.as_str()
            }
            None => cluster,
        };
        if !rest.is_empty() {
            steps.push(Typed::Text(rest.to_owned()));
        }
    }
    steps
}

fn chord(text: &str) -> Result<Chord, String> {
    // A `+` key: `+` alone, or last after another `+`.
    let (held, name) = match text.strip_suffix("++") {
        Some(held) => (Some(held), "+"),
        None if text == "+" => (None, "+"),
        None => match text.rsplit_once('+') {
            Some((held, name)) => (Some(held), name),
            None => (None, text),
        },
    };
    let modifiers = match held {
        Some(held) => modifiers(held).map_err(|_| unknown(text))?,
        None => Modifiers::NONE,
    };
    let key = key(name, modifiers).ok_or_else(|| unknown(text))?;
    Ok(Chord { modifiers, key })
}

fn unknown(text: &str) -> String {
    format!(
        "\"{text}\" is not a key: name one such as Enter, Tab, Escape, Backspace, ArrowUp, PageDown, F5 or a single character, with any of ctrl, alt, shift and meta joined by +"
    )
}

/// The legacy `keyCode` of the key whose `KeyboardEvent.key` is `key`,
/// such as 13 for `Enter`, if this keyboard has it.
pub(super) fn key_code(key: &str) -> Option<u32> {
    self::key(key, Modifiers::NONE).and_then(|key| key.key_code)
}

/// The key `name` names, as pressed with `modifiers` held.
fn key(name: &str, modifiers: Modifiers) -> Option<Key> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        let c = if modifiers.contains(Modifiers::SHIFT) {
            c.to_ascii_uppercase()
        } else {
            c
        };
        return Some(character(c));
    }
    let lower = name.to_ascii_lowercase();
    if let Some((_, key, code, key_code)) = modifier(&lower) {
        return Some(Key {
            key: key.to_owned(),
            code: Some(code),
            key_code: Some(key_code),
            text: None,
        });
    }
    if let Some(number) = lower
        .strip_prefix('f')
        .and_then(|number| number.parse::<usize>().ok())
    {
        let code = *FUNCTION_CODES.get(number.checked_sub(1)?)?;
        return Some(Key {
            key: code.to_owned(),
            code: Some(code),
            key_code: Some(111 + u32::try_from(number).ok()?),
            text: None,
        });
    }
    named(&lower)
}

fn named(lower: &str) -> Option<Key> {
    NAMED
        .iter()
        .find(|named| named.names.contains(&lower))
        .map(|named| Key {
            key: named.key.to_owned(),
            code: Some(named.code),
            key_code: Some(named.key_code),
            text: named.text.map(str::to_owned),
        })
}

fn modifier(name: &str) -> Option<(Modifiers, &'static str, &'static str, u32)> {
    let modifier = match name.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Modifiers::CTRL,
        "alt" | "option" => Modifiers::ALT,
        "meta" | "cmd" | "command" | "super" | "win" => Modifiers::META,
        "shift" => Modifiers::SHIFT,
        _ => return None,
    };
    MODIFIERS
        .into_iter()
        .find(|(candidate, ..)| *candidate == modifier)
}

/// The key that types `c`. Letters, digits and space have keys of their
/// own here; other characters are sent by value alone.
fn character(c: char) -> Key {
    let coded = match c {
        'a'..='z' | 'A'..='Z' => Some((
            LETTER_CODES[letter_index(c)],
            u32::from(c.to_ascii_uppercase()),
        )),
        '0'..='9' => Some((DIGIT_CODES[usize::from(c as u8 - b'0')], u32::from(c))),
        ' ' => Some(("Space", 32)),
        _ => None,
    };
    Key {
        key: c.to_string(),
        code: coded.map(|(code, _)| code),
        key_code: coded.map(|(_, key_code)| key_code),
        text: Some(c.to_string()),
    }
}

fn letter_index(c: char) -> usize {
    usize::from(c.to_ascii_uppercase() as u8 - b'A')
}

const LETTER_CODES: [&str; 26] = [
    "KeyA", "KeyB", "KeyC", "KeyD", "KeyE", "KeyF", "KeyG", "KeyH", "KeyI", "KeyJ", "KeyK", "KeyL",
    "KeyM", "KeyN", "KeyO", "KeyP", "KeyQ", "KeyR", "KeyS", "KeyT", "KeyU", "KeyV", "KeyW", "KeyX",
    "KeyY", "KeyZ",
];

const DIGIT_CODES: [&str; 10] = [
    "Digit0", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8",
    "Digit9",
];

#[cfg(test)]
#[path = "keys_tests.rs"]
mod tests;
