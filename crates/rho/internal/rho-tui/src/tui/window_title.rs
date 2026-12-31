//! The terminal window's title (OSC 2). The title that was there comes back
//! on exit where the terminal keeps a stack of them (XTWINOPS 22 and 23), or
//! on Windows, where the console can be asked for it.

/// Saves the title on the terminal's stack, and takes it back.
const SAVE: &str = "\x1b[22;2t";
const RESTORE: &str = "\x1b[23;2t";

/// The title this TUI gave the window. Returns bytes, so callers choose when
/// to write.
#[derive(Debug)]
pub(super) struct WindowTitle {
    supported: bool,
    shown: Option<String>,
    /// The title before the first one shown, where it can be read.
    original: Option<String>,
}

impl WindowTitle {
    pub(super) fn new(get_var: impl Fn(&str) -> Option<String>) -> Self {
        Self {
            supported: cfg!(windows) || takes_titles(get_var("TERM").as_deref()),
            shown: None,
            original: original(),
        }
    }

    /// Bytes that make `title` the window's, or give the window its own back
    /// for `None`; `None` when nothing changes.
    pub(super) fn show(&mut self, title: Option<String>) -> Option<Vec<u8>> {
        if !self.supported || self.shown == title {
            return None;
        }
        let before = std::mem::replace(&mut self.shown, title);
        let bytes = match (&before, &self.shown) {
            (None, Some(title)) => format!("{SAVE}{}", osc(title)),
            (Some(_), Some(title)) => osc(title),
            // Emptied first: a terminal without the stack goes back to its
            // default instead of keeping this one.
            (_, None) => format!("{}{RESTORE}", osc(self.original.as_deref().unwrap_or(""))),
        };
        Some(bytes.into_bytes())
    }

    /// Bytes that show the title again, after a program that had the
    /// terminal may have changed it.
    pub(super) fn show_again(&self) -> Option<Vec<u8>> {
        self.shown.as_deref().map(|title| osc(title).into_bytes())
    }
}

/// Whether a terminal of type `term` reads OSC 2. The Linux console and
/// real VT terminals print it.
fn takes_titles(term: Option<&str>) -> bool {
    term.is_some_and(|term| {
        !matches!(term, "" | "dumb" | "linux" | "cons25") && !term.starts_with("vt")
    })
}

fn osc(title: &str) -> String {
    // A control character would end the sequence early.
    let title = title.replace(char::is_control, " ");
    format!("\x1b]2;{title}\x07")
}

#[cfg(not(windows))]
fn original() -> Option<String> {
    None
}

#[cfg(windows)]
fn original() -> Option<String> {
    use windows_sys::Win32::System::Console::GetConsoleTitleW;

    let mut title = [0u16; 1024];
    // SAFETY: the buffer is writable for the length given with it.
    let length = unsafe { GetConsoleTitleW(title.as_mut_ptr(), title.len() as u32) } as usize;
    title
        .get(..length)
        .filter(|title| !title.is_empty())
        .map(String::from_utf16_lossy)
}

#[cfg(test)]
#[path = "window_title_tests.rs"]
mod tests;
