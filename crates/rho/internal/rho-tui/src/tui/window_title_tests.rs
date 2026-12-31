use pretty_assertions::assert_eq;

use super::{takes_titles, WindowTitle};

fn title(original: Option<&str>) -> WindowTitle {
    WindowTitle {
        supported: true,
        shown: None,
        original: original.map(str::to_owned),
    }
}

fn shown(title: &mut WindowTitle, next: Option<&str>) -> Option<String> {
    title
        .show(next.map(str::to_owned))
        .map(|bytes| String::from_utf8(bytes).unwrap())
}

// Covers: the title is written only when it changes, a control character in
// it cannot end the sequence, and the window gets its own title back.
// Owner: window title encoding
#[test]
fn shows_a_title_and_gives_the_old_one_back() {
    let mut window = title(None);
    let steps = [
        (None, None),
        (Some("a\x07b"), Some("\x1b[22;2t\x1b]2;a b\x07")),
        (Some("a\x07b"), None),
        (Some("(1) c"), Some("\x1b]2;(1) c\x07")),
        (None, Some("\x1b]2;\x07\x1b[23;2t")),
        (None, None),
    ];
    for (next, bytes) in steps {
        assert_eq!(shown(&mut window, next).as_deref(), bytes, "{next:?}");
    }
    let mut console = title(Some("cmd"));
    shown(&mut console, Some("a"));
    assert_eq!(
        shown(&mut console, None).as_deref(),
        Some("\x1b]2;cmd\x07\x1b[23;2t")
    );
}

// Covers: consoles that print the sequence as text get none.
// Owner: window title support
#[test]
fn plain_consoles_take_no_title() {
    let cases = [
        (None, false),
        (Some(""), false),
        (Some("dumb"), false),
        (Some("linux"), false),
        (Some("vt220"), false),
        (Some("tmux-256color"), true),
        (Some("xterm-ghostty"), true),
    ];
    for (term, takes) in cases {
        assert_eq!(takes_titles(term), takes, "{term:?}");
    }
}
