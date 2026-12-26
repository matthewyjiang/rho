//! Which page a wait is for, while the tab goes from one to the next.
//!
//! A page may send the tab on by itself: from a script, a form it submits or
//! a refresh. One that is replaced before it is ready never becomes ready, so
//! the wait goes on to the page that replaces it. One that is ready is left
//! for the next only if the browser says it is on its way to another address;
//! a page that reloads itself, as a status page does, is not. Nor is one that
//! goes on as it did before, as a slideshow does on its second round. A tab
//! that still moves on after [`MOST_PAGES`] is given up on.

use crate::cdp::page::{
    FrameClearedScheduledNavigation, FrameNavigated, FrameScheduledNavigation,
    FrameStartedNavigating, FrameStoppedLoading, LifecycleEvent, NavigatedWithinDocument,
};
use crate::cdp::FrameId;
use crate::Event;
use std::collections::BTreeSet;

/// The lifecycle events at which a page is ready to read.
const READY_AT: [&str; 2] = ["load", "networkAlmostIdle"];

/// A refresh this many seconds away or less is waited for. Chosen, not
/// measured: long enough for "you will be forwarded in 5 seconds".
const REFRESH_SOON: f64 = 5.0;

/// How many pages in a row may send the tab on before the wait for the last
/// one ends. Chrome follows as many redirects of one request. A sign-in through
/// a proxy takes 8 to 10, by its documented steps; none was recorded.
pub(super) const MOST_PAGES: usize = 20;

/// The first page a wait is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum First {
    /// The document of this loader, from a navigation that named it.
    Loader(String),
    /// Whatever the frame does next: a new document or a move within the
    /// current one. The document it leaves may stop loading first.
    NextDocument,
    /// As [`First::NextDocument`], for a navigation the frame has started,
    /// which may yet stop with no new document, as a download does.
    Started,
}

/// Which page a wait ends at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Goal {
    /// The first that is ready, wherever it goes on to.
    FirstReady,
    /// The one that is ready and stays.
    Last,
}

/// A page the tab shows, since the wait began.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Page {
    loader: String,
    /// Empty until the browser says.
    url: String,
    is_ready: bool,
}

/// Where the tab is on its way to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Next {
    url: String,
    /// `None` for one that is due but has not begun.
    loader: Option<String>,
}

#[derive(Debug)]
pub(super) struct Journey {
    frame: FrameId,
    first: First,
    goal: Goal,
    page: Option<Page>,
    next: Option<Next>,
    /// The page before this one, if this one replaced it.
    before: Option<String>,
    /// Whether the navigation the wait began with stopped with no page.
    has_stopped: bool,
    /// Each page the tab went on from, and the URL it went on to, before any
    /// redirect.
    hops: BTreeSet<(String, String)>,
    /// How many pages the tab has shown.
    pages: usize,
}

/// What a wait is waiting for now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Stage {
    /// A document to begin, which `loader` loads, if known. `to` is where, if
    /// a page the tab shows sent it there.
    Coming {
        loader: Option<String>,
        to: Option<String>,
    },
    /// The page of this loader to be ready.
    Loading { loader: String },
    /// The refresh of a page that is ready, to the page at `to`.
    Refresh { to: String },
    /// Nothing, unless another navigation takes the place of the one that
    /// stopped with no new document.
    Stopped,
    /// Nothing, unless the page of this loader is about to move on.
    Ready { loader: String },
}

/// How a wait ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Ended {
    /// At a page that is ready, or within the document.
    Arrived,
    /// The navigation stopped with no new document.
    Stopped,
    /// At the last of [`MOST_PAGES`] in a row that sent the tab on.
    KeepsMoving,
    /// The page at `from` sent the tab on to `to`, which did not load, so the
    /// tab shows an error page. `loader` was to load it.
    NextFailed {
        from: String,
        to: String,
        loader: String,
    },
}

impl Journey {
    pub(super) fn new(frame: FrameId, first: First, goal: Goal) -> Self {
        Self {
            frame,
            first,
            goal,
            page: None,
            next: None,
            before: None,
            has_stopped: false,
            hops: BTreeSet::new(),
            pages: 0,
        }
    }

    pub(super) fn stage(&self) -> Stage {
        let loader = |next: &Next| next.loader.clone();
        match (&self.page, &self.next) {
            (None, None) if self.has_stopped => Stage::Stopped,
            (None, next) => Stage::Coming {
                loader: next.as_ref().and_then(loader),
                to: None,
            },
            (Some(_), Some(next)) if next.loader.is_some() => Stage::Coming {
                loader: loader(next),
                to: Some(next.url.clone()),
            },
            (Some(page), Some(next)) if page.is_ready => Stage::Refresh {
                to: next.url.clone(),
            },
            (Some(page), None) if page.is_ready => Stage::Ready {
                loader: page.loader.clone(),
            },
            (Some(page), _) => Stage::Loading {
                loader: page.loader.clone(),
            },
        }
    }

    /// Takes in what the browser says next, and says how the wait ends at it,
    /// if it does. Events of other frames, and of the document the tab was on
    /// before the wait, are passed over.
    pub(super) fn take(&mut self, event: &Event) -> Option<Ended> {
        if let Some(Ok(step)) = event.parse::<LifecycleEvent>() {
            if step.frame_id == self.frame {
                self.lifecycle(step);
            }
        } else if let Some(Ok(started)) = event.parse::<FrameStartedNavigating>() {
            if started.frame_id == self.frame && !started.is_within_document() {
                self.started(started);
            }
        } else if let Some(Ok(due)) = event.parse::<FrameScheduledNavigation>() {
            if due.frame_id == self.frame {
                self.due(due);
            }
        } else if let Some(Ok(cleared)) = event.parse::<FrameClearedScheduledNavigation>() {
            // It says so of one that has begun, too.
            if cleared.frame_id == self.frame {
                self.next = self.next.take().filter(|next| next.loader.is_some());
            }
        } else if let Some(Ok(moved)) = event.parse::<NavigatedWithinDocument>() {
            if moved.frame_id == self.frame {
                return self.moved_within(moved.url);
            }
        } else if let Some(Ok(FrameNavigated { frame })) = event.parse::<FrameNavigated>() {
            if frame.id == self.frame {
                return self.shows(&frame.loader_id, frame.url, frame.unreachable_url);
            }
        } else if let Some(Ok(stopped)) = event.parse::<FrameStoppedLoading>() {
            // A refresh that is due is not loading yet.
            let is_due = self.page.is_some() && self.next.as_ref().is_some_and(Next::is_due);
            if stopped.frame_id == self.frame && !is_due {
                self.gave_up();
            }
        }
        let page = self.page.as_ref()?;
        if self.goal == Goal::FirstReady {
            return page.is_ready.then_some(Ended::Arrived);
        }
        let next = self.next.as_ref()?;
        // Chrome holds back the `load` of a page that is replaced while it is
        // read, so this one began to move on from it, or later.
        if page.is_ready && !self.leads_on(page, &next.url) {
            return Some(Ended::Arrived);
        }
        (!next.is_due() && self.pages >= MOST_PAGES).then_some(Ended::KeepsMoving)
    }

    /// Whether the wait goes along when `page`, which is ready, moves on to
    /// `url`. A sign-in may come back to a page, but one that leaves it the
    /// same way again goes in a circle.
    fn leads_on(&self, page: &Page, url: &str) -> bool {
        page.is_left_for(url) && !self.hops.contains(&hop(&page.url, url))
    }

    /// The navigation under way ended with no new document. Another may have
    /// taken its place, which the browser says next.
    pub(super) fn gave_up(&mut self) {
        self.next = None;
        self.has_stopped = self.page.is_none() && self.first == First::Started;
    }

    fn lifecycle(&mut self, step: LifecycleEvent) {
        if step.name == "init" {
            self.begins(step.loader_id);
        } else if READY_AT.contains(&step.name.as_str()) {
            if let Some(page) = &mut self.page {
                page.is_ready |= page.loader == step.loader_id;
            }
        }
    }

    /// The frame has a new document, loaded by `loader`.
    fn begins(&mut self, loader: String) {
        let is_ours = match (&self.page, &self.first) {
            (Some(page), _) => page.loader != loader,
            (None, First::Loader(first)) => *first == loader,
            (None, First::NextDocument | First::Started) => true,
        };
        if is_ours {
            if let (Some(page), Some(next)) = (&self.page, &self.next) {
                self.hops.insert(hop(&page.url, &next.url));
            }
            let page = Page {
                loader,
                url: String::new(),
                is_ready: false,
            };
            self.before = self.page.replace(page).map(|page| page.url);
            self.pages += 1;
            self.next = None;
        }
    }

    /// The document `loader` loads, which has begun, shows `url`, or an error
    /// in place of `unreachable`.
    fn shows(&mut self, loader: &str, url: String, unreachable: Option<String>) -> Option<Ended> {
        let page = self.page.as_mut().filter(|page| page.loader == loader)?;
        page.url = url;
        Some(Ended::NextFailed {
            from: self.before.clone()?,
            to: unreachable?,
            loader: loader.to_owned(),
        })
    }

    fn moved_within(&mut self, url: String) -> Option<Ended> {
        match (&mut self.page, &self.first) {
            (Some(page), _) => {
                page.url = url;
                None
            }
            (None, First::Loader(_)) => None,
            (None, First::NextDocument | First::Started) => Some(Ended::Arrived),
        }
    }

    fn started(&mut self, started: FrameStartedNavigating) {
        // Before the first page, only a navigation that has started is known
        // to be the one waited for.
        if self.page.is_some() || self.first == First::Started {
            self.next = Some(Next {
                url: started.url,
                loader: Some(started.loader_id),
            });
        }
    }

    fn due(&mut self, due: FrameScheduledNavigation) {
        let Some(page) = &self.page else {
            return;
        };
        let has_begun = self.next.as_ref().is_some_and(|next| !next.is_due());
        if due.delay <= REFRESH_SOON && self.leads_on(page, &due.url) && !has_begun {
            self.next = Some(Next {
                url: due.url,
                loader: None,
            });
        }
    }
}

impl Next {
    fn is_due(&self) -> bool {
        self.loader.is_none()
    }
}

impl Page {
    /// Whether `url` is another page: on the web, and at another scheme, host,
    /// port or path. A status page may refresh itself with a new query each
    /// time, and a link such as `mailto:` leaves the page where it is.
    fn is_left_for(&self, url: &str) -> bool {
        let is_web = url.starts_with("http://") || url.starts_with("https://");
        is_web && address(url) != address(&self.url)
    }
}

/// The way from one page to another, without fragments. The queries count: a
/// sign-in may take its steps at the same paths.
fn hop(from: &str, to: &str) -> (String, String) {
    let document = |url: &str| url.split('#').next().unwrap_or(url).to_owned();
    (document(from), document(to))
}

/// `url` without its query and fragment.
fn address(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or(url)
}

#[cfg(test)]
#[path = "journey_tests.rs"]
mod tests;
