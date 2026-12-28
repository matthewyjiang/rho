//! Paths as git writes them in a patch: plain, or in quotes with C's escapes
//! when they hold a byte that isn't printable ASCII, a quote or a backslash.

/// The bytes with an escape of one letter, and that letter.
const ESCAPES: [(u8, u8); 9] = [
    (0x07, b'a'),
    (0x08, b'b'),
    (b'\t', b't'),
    (b'\n', b'n'),
    (0x0b, b'v'),
    (0x0c, b'f'),
    (b'\r', b'r'),
    (b'"', b'"'),
    (b'\\', b'\\'),
];

/// `path` after `prefix`, such as `a/`, as git writes it by default and
/// GitHub does: non-ASCII letters as octal bytes.
pub(crate) fn quoted(prefix: &str, path: &str) -> String {
    let plain = |byte: u8| (b' '..=b'~').contains(&byte) && byte != b'"' && byte != b'\\';
    if path.bytes().all(plain) {
        return format!("{prefix}{path}");
    }
    let mut quoted = format!("\"{prefix}");
    for byte in path.bytes() {
        if let Some((_, letter)) = ESCAPES.iter().find(|(escaped, _)| *escaped == byte) {
            quoted.push('\\');
            quoted.push(char::from(*letter));
        } else if plain(byte) {
            quoted.push(char::from(byte));
        } else {
            quoted.push_str(&format!("\\{byte:03o}"));
        }
    }
    quoted.push('"');
    quoted
}

/// The path in the names a file's patch starts with, `a/<path> b/<path>`.
/// They differ only for a file that [`renamed_to`] names.
pub(super) fn name(names: &[u8]) -> String {
    let names = names.strip_suffix(b"\n").unwrap_or(names);
    let first = match unquoted(names) {
        Some(first) => first,
        None => names[..names.len() / 2].to_vec(),
    };
    let path = first.strip_prefix(b"a/").unwrap_or(&first);
    String::from_utf8_lossy(path).into_owned()
}

/// The path `line` gives a file that was renamed or copied, if it does.
pub(super) fn renamed_to(line: &[u8]) -> Option<String> {
    let path = line
        .strip_prefix(b"rename to ")
        .or_else(|| line.strip_prefix(b"copy to "))?;
    let path = path.strip_suffix(b"\n").unwrap_or(path);
    let path = unquoted(path).unwrap_or_else(|| path.to_vec());
    Some(String::from_utf8_lossy(&path).into_owned())
}

/// What the quotes `text` starts with hold, if it starts with one.
fn unquoted(text: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = text.strip_prefix(b"\"")?.iter().copied().peekable();
    let mut path = Vec::new();
    while let Some(byte) = bytes.next() {
        match byte {
            b'"' => break,
            b'\\' => {
                let mut octal = None;
                for _ in 0..3 {
                    let Some(digit) = bytes.next_if(|byte| (b'0'..=b'7').contains(byte)) else {
                        break;
                    };
                    octal = Some(octal.unwrap_or(0_u8).wrapping_mul(8) + (digit - b'0'));
                }
                let escaped = octal.or_else(|| {
                    let letter = bytes.next()?;
                    let escape = ESCAPES.iter().find(|(_, escape)| *escape == letter);
                    Some(escape.map_or(letter, |(byte, _)| *byte))
                });
                path.extend(escaped);
            }
            byte => path.push(byte),
        }
    }
    Some(path)
}
