//! A file name that is safe to save under, from one a site suggests.

/// The longest name [`safe_name`] returns, in bytes. Windows' classic path
/// limit is 260 characters, and a rho session's downloads directory there,
/// `C:\Users\<20>\AppData\Local\Temp\rho\<16>\downloads\`, takes up to 82
/// of them, so this leaves room to number a taken name.
const NAME_LIMIT: usize = 150;

/// The longest extension kept when a name is cut, in bytes with its dot;
/// `.crdownload` and `.sqlite-journal` fit.
const EXTENSION_LIMIT: usize = 20;

/// What a name without anything usable becomes.
const UNNAMED: &str = "download";

/// `suggested` as a plain file name for any system: its last path
/// component, without control or invisible characters, or characters a
/// file system or a shell gives a meaning, not hidden, not a Windows
/// device's, and at most [`NAME_LIMIT`] bytes.
pub(super) fn safe_name(suggested: &str) -> String {
    let last = suggested.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = last
        .chars()
        .filter(|c| !c.is_control() && !is_invisible(*c))
        .map(|c| if has_meaning(c) { '_' } else { c })
        .collect();
    // A leading dot hides a file, a leading dash reads as an option, and
    // Windows drops trailing dots and spaces, so two names could be one.
    let trimmed = cleaned
        .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '.' | '-' | '~'))
        .trim_end_matches(|c: char| c.is_whitespace() || c == '.');
    let name = if trimmed.is_empty() { UNNAMED } else { trimmed };
    // Cut first: a cut can leave a device's name.
    let name = cut(name);
    if is_windows_device(&name) {
        cut(&format!("_{name}"))
    } else {
        name
    }
}

/// `name` with `number` before its extension, for a name that is taken.
pub(super) fn numbered(name: &str, number: u32) -> String {
    let (stem, extension) = split(name);
    format!("{stem} ({number}){extension}")
}

/// `name` within [`NAME_LIMIT`], its extension kept.
fn cut(name: &str) -> String {
    if name.len() <= NAME_LIMIT {
        return name.to_owned();
    }
    let (stem, extension) = match split(name) {
        (stem, extension) if extension.len() <= EXTENSION_LIMIT => (stem, extension),
        _ => (name, ""),
    };
    let mut end = (NAME_LIMIT - extension.len()).min(stem.len());
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    let stem = stem[..end].trim_end_matches(|c: char| c.is_whitespace() || c == '.');
    format!("{stem}{extension}")
}

/// `name` as its stem and its extension, dot included, if it has one.
fn split(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    }
}

/// Characters Windows refuses in a name, `:` among them, which names an
/// alternate stream, and those a shell acts on even inside double quotes,
/// or that end a quoted name or a command: a model may paste the path into
/// one.
fn has_meaning(c: char) -> bool {
    matches!(
        c,
        '<' | '>'
            | ':'
            | '"'
            | '|'
            | '?'
            | '*'
            | '$'
            | '`'
            | '\''
            | ';'
            | '&'
            | '!'
            | '%'
            // PowerShell takes these for quotes.
            | '\u{2018}'..='\u{201b}'
            | '\u{201c}'..='\u{201e}'
    )
}

/// Characters that show nothing or reorder the text around them, such as
/// bidirectional overrides, which make `exe.txt` of a name that ends in
/// `txt.exe`.
fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{61c}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

/// Whether Windows takes `name` for a device, which it does whatever the
/// extension.
fn is_windows_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    ["COM", "LPT"].iter().any(|port| {
        stem.strip_prefix(port).is_some_and(|number| {
            matches!(
                number,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

#[cfg(test)]
#[path = "name_tests.rs"]
mod tests;
