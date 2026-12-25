//! Watches a page that is still loading, for the text an early return needs.

use super::early::{verdict, Look, Verdict};
use super::Tab;
use crate::capture::{OpenRequest, RequestId, UnderWay};
use crate::frames::Frame;
use crate::CdpError;
use serde::Deserialize;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;
use tokio::task::JoinSet;
use tokio::time::Instant;

/// What a page that was still loading when a wait for it ended was waiting
/// for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StillLoading {
    /// Those of its frames and workers too. Empty when the tab is not
    /// captured.
    pub requests: Vec<OpenRequest>,
}

/// What one wait last saw its page wait for, until it ends.
#[derive(Debug, Default)]
pub(super) struct Noted(Mutex<Option<StillLoading>>);

impl Noted {
    pub(super) fn set(&self, to: Option<StillLoading>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = to;
    }

    pub(super) fn take(&self) -> Option<StillLoading> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// When a page is first looked at. Most are ready by then, and never pay for
/// it.
const FIRST_LOOK: Duration = Duration::from_secs(1);

/// How long between two looks. One took 0.1 ms at the median and 109 at most
/// (chrome-headless-shell 158, Linux; 870 with its CPU slowed six times).
const BETWEEN: Duration = Duration::from_millis(500);

/// How long the frames have to say how much text they show, all asked at
/// once. One that is slower counts as having none.
const FRAME_LIMIT: Duration = Duration::from_secs(1);

/// How much text a document shows. Takes what it reads from the prototypes,
/// since `<img name=body>` hides the document's. The innerText of an element
/// that is not drawn has what it hides, so such a one is passed over.
const SHOWN: &str = r##"(() => {
  const getter = (type, name) => Object.getOwnPropertyDescriptor(type.prototype, name).get;
  const text = getter(HTMLElement, "innerText");
  const length = (at) =>
    at instanceof HTMLElement && Element.prototype.checkVisibility.call(at) ? text.call(at).length : 0;
  const body = getter(Document, "body").call(document);
  const all = innerWidth * innerHeight > 1 ? length(body) : 0;
  const around = `:is(a, button, select, label, nav, header, footer, aside, dialog, [role=button],
    [role=link], [role=menu], [role=navigation], [role=banner], [role=contentinfo], [role=dialog],
    [role=alertdialog], [role=status], [role=progressbar])`;
  let content = all;
  for (const at of Document.prototype.querySelectorAll.call(document, `${around}:not(${around} *)`)) {
    content -= length(at);
  }
  return {
    is_parsed: getter(Document, "readyState").call(document) !== "loading",
    has_drawn: performance.getEntriesByName("first-contentful-paint").length > 0,
    text: all,
    content: Math.max(0, content),
  };
})()"##;

#[derive(Debug, Clone, Copy, Deserialize)]
struct Shown {
    is_parsed: bool,
    /// Text or a picture of its own, not of a frame in it.
    has_drawn: bool,
    text: usize,
    content: usize,
}

/// The most text there was so far, and since when.
#[derive(Debug, Clone, Copy)]
struct Longest {
    text: usize,
    since: Instant,
}

impl Longest {
    /// How long there has not been more, now that there is `text`.
    fn steady(&mut self, text: usize, now: Instant) -> Duration {
        if text > self.text {
            *self = Self { text, since: now };
        }
        now - self.since
    }
}

/// Resolves once `tab`'s page, which `loader` loads, can be read as it is, as
/// [`verdict`] says. Leaves in `noted` what the page waited for at the last
/// look. Dropping this ends the looks.
pub(super) async fn readable(tab: &Tab, loader: &str, noted: &Noted) {
    let mut seen = Seen::new(Instant::now());
    let mut wait = FIRST_LOOK;
    loop {
        tokio::time::sleep(wait).await;
        wait = BETWEEN;
        // A page that cannot be asked, such as one that is busy or gone, is
        // waited for as before.
        if let Ok(Some(look)) = seen.look(tab, loader, noted).await {
            if verdict(look) == Verdict::Return {
                return;
            }
        }
    }
}

/// What the looks so far found.
struct Seen {
    page: Longest,
    /// The frames' text too.
    all: Longest,
    /// Since when no request that can bring text was seen.
    quiet_since: Option<Instant>,
    /// The latest request that can bring text.
    newest_text: Option<RequestId>,
}

impl Seen {
    fn new(now: Instant) -> Self {
        let none = Longest {
            text: 0,
            since: now,
        };
        Self {
            page: none,
            all: none,
            quiet_since: None,
            newest_text: None,
        }
    }

    /// Looks at the page, unless the tab shows another by now.
    async fn look(
        &mut self,
        tab: &Tab,
        loader: &str,
        noted: &Noted,
    ) -> Result<Option<Look>, CdpError> {
        let under_way = tab.under_way();
        let quiet = self.quiet(under_way.as_ref(), Instant::now());
        // First, as a page that is too busy to be asked waits for these too.
        noted.set(Some(StillLoading {
            requests: under_way.map(|it| it.open).unwrap_or_default(),
        }));
        let page = tab.page_frame().await?;
        if page.document.loader != loader {
            return Ok(None);
        }
        let shown: Shown = page.read(SHOWN).await?;
        // It only matters once the page is quiet.
        let inside = match quiet {
            Some(_) => in_frames(tab).await?,
            None => InFrames::default(),
        };
        // One with text of its own that has not drawn may wait for a stylesheet.
        let has_drawn = shown.has_drawn || (shown.text == 0 && inside.has_drawn);
        let text = shown.text + inside.text;
        let now = Instant::now();
        Ok(Some(Look {
            is_drawn: shown.is_parsed && has_drawn,
            content: shown.content,
            page_steady: self.page.steady(shown.text, now),
            text,
            text_steady: self.all.steady(text, now),
            quiet,
        }))
    }

    /// How long nothing that can bring text has been open, given what is
    /// `under_way` now, or `None` if something is or may be.
    fn quiet(&mut self, under_way: Option<&UnderWay>, now: Instant) -> Option<Duration> {
        let newest = under_way.and_then(|it| it.newest_text);
        let before = std::mem::replace(&mut self.newest_text, newest);
        let is_quiet = under_way.is_some_and(|it| {
            !it.misses_some && !it.open.iter().any(|open| open.resource.brings_text())
        });
        if !is_quiet {
            self.quiet_since = None;
            return None;
        }
        // One may have come and gone since the last look.
        if before != newest {
            self.quiet_since = Some(now);
        }
        Some(now - *self.quiet_since.get_or_insert(now))
    }
}

/// What the page's frames show, together. It counts as text but not as
/// content: a frame may hold no more than a consent dialog, however long.
#[derive(Debug, Default)]
struct InFrames {
    text: usize,
    has_drawn: bool,
}

async fn in_frames(tab: &Tab) -> Result<InFrames, CdpError> {
    let mut asked = JoinSet::new();
    for frame in tab.frames(FRAME_LIMIT).await?.frames {
        if frame.parent.is_some() {
            asked.spawn(tokio::time::timeout(FRAME_LIMIT, shown_in(frame)));
        }
    }
    let mut inside = InFrames::default();
    while let Some(answer) = asked.join_next().await {
        if let Ok(Ok(Ok(shown))) = answer {
            inside.text += shown.text;
            inside.has_drawn |= shown.has_drawn;
        }
    }
    Ok(inside)
}

async fn shown_in(frame: Frame) -> Result<Shown, CdpError> {
    frame.read(SHOWN).await
}

#[cfg(test)]
#[path = "still_loading_tests.rs"]
mod tests;
