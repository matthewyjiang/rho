//! Raw key, paste, and mouse encodings for PTY injection.

/// Named keys that map to common terminal byte sequences.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Text(String),
    Enter,
    /// Kitty CSI-u for Escape. Bare `\x1b` waits for more bytes and races
    /// with the next injection (bracketed paste, typed `/`, arrows).
    Esc,
    Tab,
    Backspace,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Delete,
    CtrlHome,
    CtrlEnd,
    Ctrl(char),
    Alt(char),
    AltUp,
    AltPageUp,
    AltPageDown,
    AltLeft,
    AltRight,
    /// ESC DEL. Crossterm reports this as Alt+Backspace.
    AltBackspace,
    /// ESC CR. Crossterm reports this as Alt+Enter.
    AltEnter,
    /// Kitty CSI-u for Ctrl+Enter. Rho's Unix path requests keyboard
    /// enhancements, so this reaches the TUI as CONTROL+Enter.
    CtrlEnter,
    /// Kitty CSI-u for Shift+Enter, reported as SHIFT+Enter like `CtrlEnter`.
    ShiftEnter,
}

/// SGR mouse button identifiers used by the harness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left = 0,
    Middle = 1,
    Right = 2,
    /// Motion while the left button is held (`32 | 0` in SGR).
    LeftDrag = 32,
    /// Motion with no button held (`32 | 3` in SGR). Crossterm decodes this as
    /// `MouseEventKind::Moved`.
    Motion = 35,
    WheelUp = 64,
    WheelDown = 65,
}

/// Encode a named key into terminal input bytes.
pub fn encode_key(key: &Key) -> Vec<u8> {
    match key {
        Key::Char(ch) => {
            let mut buf = [0u8; 4];
            ch.encode_utf8(&mut buf).as_bytes().to_vec()
        }
        Key::Text(text) => text.as_bytes().to_vec(),
        Key::Enter => b"\r".to_vec(),
        Key::Esc => b"\x1b[27u".to_vec(),
        Key::Tab => b"\t".to_vec(),
        Key::Backspace => b"\x7f".to_vec(),
        Key::Up => b"\x1b[A".to_vec(),
        Key::Down => b"\x1b[B".to_vec(),
        Key::Right => b"\x1b[C".to_vec(),
        Key::Left => b"\x1b[D".to_vec(),
        Key::PageUp => b"\x1b[5~".to_vec(),
        Key::PageDown => b"\x1b[6~".to_vec(),
        Key::Home => b"\x1b[H".to_vec(),
        Key::End => b"\x1b[F".to_vec(),
        Key::Delete => b"\x1b[3~".to_vec(),
        Key::CtrlHome => b"\x1b[1;5H".to_vec(),
        Key::CtrlEnd => b"\x1b[1;5F".to_vec(),
        Key::Ctrl(ch) => {
            let lower = ch.to_ascii_lowercase();
            if lower.is_ascii_lowercase() {
                vec![(lower as u8) & 0x1f]
            } else {
                encode_key(&Key::Char(*ch))
            }
        }
        Key::Alt(ch) => {
            let mut out = vec![0x1b];
            out.extend(encode_key(&Key::Char(*ch)));
            out
        }
        Key::AltPageUp => b"\x1b[5;3~".to_vec(),
        Key::AltPageDown => b"\x1b[6;3~".to_vec(),
        Key::AltUp => b"\x1b[1;3A".to_vec(),
        Key::AltLeft => b"\x1b[1;3D".to_vec(),
        Key::AltRight => b"\x1b[1;3C".to_vec(),
        Key::AltBackspace => b"\x1b\x7f".to_vec(),
        Key::AltEnter => b"\x1b\r".to_vec(),
        Key::CtrlEnter => b"\x1b[13;5u".to_vec(),
        Key::ShiftEnter => b"\x1b[13;2u".to_vec(),
    }
}

/// Encode bracketed-paste content.
pub fn encode_paste(text: &str) -> Vec<u8> {
    let mut out = b"\x1b[200~".to_vec();
    out.extend(text.as_bytes());
    out.extend_from_slice(b"\x1b[201~");
    out
}

/// Encode an SGR mouse event. Columns and rows are 1-based.
pub fn encode_sgr_mouse(button: MouseButton, col: u16, row: u16, press: bool) -> Vec<u8> {
    let suffix = if press { b'M' } else { b'm' };
    format!(
        "\x1b[<{};{};{}{}",
        button as u16,
        col.max(1),
        row.max(1),
        suffix as char
    )
    .into_bytes()
}
