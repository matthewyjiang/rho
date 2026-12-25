//! When a page that is still loading can be read already.
//!
//! A picture or a script that never answers can keep a page from ever being
//! ready. Its text is mostly there long before, so a wait for it may end
//! early, but not on a page that only says "Loading…". The limits come from
//! 146 made-up pages that hang, fill themselves in with scripts or keep
//! requesting (chrome-headless-shell 158, Linux, and with its CPU slowed six
//! times). On 77 of the 88 whose text was there at the 30 s limit, this rule
//! ended the wait with all of it; on 3 it ended before all of it was there.

use std::time::Duration;

/// This many characters outside links, menus and banners are a page's
/// content, whatever is still open. An empty page's menu, cookie notice and
/// footer had 737; at 500, twice as many pages ended too early.
const CONTENT: usize = 1000;

/// How long content must not have grown. A page that added some every 2.5 s
/// ended with half of it at 2 s, and with all of it at 3.
const CONTENT_STEADY: Duration = Duration::from_secs(3);

/// How long a page with less text must not have changed. At 3 s, one that
/// filled itself in from a timer after 3 s ended empty.
const LITTLE_STEADY: Duration = Duration::from_secs(5);

/// What a look at a page that is still loading found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Look {
    /// Whether the whole document is parsed and the page has drawn
    /// something. Before that, more text may follow, or a stylesheet hides
    /// what there is.
    pub(super) is_drawn: bool,
    /// How many characters the page shows outside links, controls, menus,
    /// banners and frames.
    pub(super) content: usize,
    /// How long the page's text, all of it, has not been longer than ever
    /// before, so that text that turns or ticks is steady.
    pub(super) page_steady: Duration,
    /// How many characters the page and its frames show.
    pub(super) text: usize,
    /// As `page_steady`, for `text`.
    pub(super) text_steady: Duration,
    /// How long no request that can bring text, such as a script or a data
    /// request, has been open. `None` while one is, or may be.
    pub(super) quiet: Option<Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Verdict {
    /// The text is there, as far as one can tell.
    Return,
    Wait,
}

/// Whether to return on the page as it is or to wait on.
pub(super) fn verdict(look: Look) -> Verdict {
    let has_content = look.content >= CONTENT && look.page_steady >= CONTENT_STEADY;
    let has_all_it_gets = look.text > 0
        && look.text_steady >= LITTLE_STEADY
        && look.quiet.is_some_and(|quiet| quiet >= LITTLE_STEADY);
    if look.is_drawn && (has_content || has_all_it_gets) {
        Verdict::Return
    } else {
        Verdict::Wait
    }
}

#[cfg(test)]
#[path = "early_tests.rs"]
mod tests;
