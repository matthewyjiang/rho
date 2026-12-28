//! The mouse button and the keys a person driving the browser holds down in a
//! tab: where the rest of a drag goes, and how it ends when their turn does.
//!
//! **A drag.** A page gets the moves and the release of a drag that began in
//! it wherever the pointer goes. The browser sends each event to what is under
//! the pointer instead, which for a frame in a process of its own is wrong once
//! the pointer leaves it. So these go to the frame that got the press, unless
//! it began a drag and drop of the browser's own: that one the browser itself
//! carries on, from what the page's session gets, into other frames too. It
//! has to begin there as well, or the frame ignores the mouse from then on. So
//! the first [`BEGINS`] pixels of every drag go through the page's session.
//!
//! **The end of a turn.** A person whose client leaves, who hands the browser
//! back or whose browser another person takes over sends no release for what
//! they hold. Without one the page stays in the drag, and the next mouse input
//! goes on with it or drops what was dragged. [`Tabs::let_go`] ends it, each
//! time the tabs are held for the next driver, so before their first input.
//! They chose no click and no drop, so it cancels the browser's own drag and
//! drop and releases the button outside the viewport, where a click has no
//! target but the document. The page still gets a `mouseup` there, and one that
//! handles drags itself, or captures the pointer, does with it what it likes.

use super::super::keys;
use super::{answer, execution, OpenTab, Tabs};
use crate::browser::SessionBrowser;
use futures_util::future::join_all;
use rho_browser::cdp::input::{
    CancelDragging, DispatchKeyEvent, DispatchMouseEvent, KeyEventKind, Modifiers, MouseButton,
    MouseEventKind,
};
use rho_browser::frames::FramePath;
use rho_browser::tab::Tab;
use rho_browser::{CdpError, PageSession};
use rho_sdk::tool::ToolError;
use serde_json::Value;
use std::future::Future;
use std::time::Duration;

/// How long the frame of a drag may take to say where in it the pointer is, or
/// the page which frame a press is in. Finding that and sending the event took
/// 6 to 61 ms (chrome-headless-shell 158, Linux, on a busy machine).
const PLACE_LIMIT: Duration = Duration::from_millis(250);

/// The same for a press or a release. A move the frame misses is made up for by
/// the next one, but without these it loses the drag or stays in it. So a frame
/// busy for up to this long, as after a press that it draws much for, is waited
/// for. A person's input to it would wait as well.
const END_LIMIT: Duration = Duration::from_secs(1);

/// How long the next driver waits for the page to answer the releases. They
/// go on after it, so a page stuck in a script holds up a hand-back no longer
/// than this.
const RELEASE_LIMIT: Duration = Duration::from_secs(1);

/// How far into a drag, in pixels of the frame, a drag and drop has begun if
/// there is one. Chrome begins it 3 pixels away, across or down.
const BEGINS: f64 = 6.0;

/// A place outside any viewport, where a release clicks nothing but the document.
const OUTSIDE: (f64, f64) = (-1.0, -1.0);

/// Has a document note the last start of a drag and drop, for [`DRAGS`].
const NOTE_DRAGS: &str = r##"(() => {
  const noted = globalThis[Symbol.for("rho.drag")] ??= {
    note(event) { if (event.isTrusted) noted.start = event; },
  };
  noted.start = null;
  // Each time, as `document.open()` takes listeners away.
  EventTarget.prototype.addEventListener.call(window, "dragstart", noted.note, true);
})()"##;

/// Whether one started since. A page that drags in its own way prevents that.
const DRAGS: &str = r##"(() => {
  const start = globalThis[Symbol.for("rho.drag")]?.start;
  return !!start && !start.defaultPrevented;
})()"##;

#[derive(Debug, Default)]
pub(super) struct Holding {
    /// The takeover, as [`SessionBrowser::takeovers`] counts them, the rest
    /// was pressed under.
    takeover: u64,
    /// The mouse buttons held, in order. The first one's frame has the moves.
    presses: Vec<Press>,
    /// The presses of the keys held, in order.
    keys: Vec<DispatchKeyEvent>,
}

#[derive(Debug, Clone)]
struct Press {
    button: MouseButton,
    /// Where in the tab's viewport.
    at: (f64, f64),
    /// The frame that got it, in a tab that has frames in processes apart from
    /// the page's. `None` too for one that could not be told, such as at a
    /// frame's edge.
    path: Option<FramePath>,
    drag: Drag,
}

/// Who has the moves and the release of a press.
#[derive(Debug, Clone, Copy)]
enum Drag {
    /// The page's session, as the pointer has not gone [`BEGINS`] yet.
    Near,
    /// The frame's session. Where the pointer last was in it.
    InFrame { last: (f64, f64) },
    /// The page's session, for a drag and drop of the browser's own.
    Native,
}

/// Where a mouse event of a drag goes.
enum Place {
    /// To the frame's session, at this place.
    In((f64, f64)),
    /// To the page's: see [`Drag`], or the frame's document is gone.
    Page,
    /// The frame, or one around it, did not answer in time or does not show.
    Unknown,
}

/// The answer of a drag's frame within `limit`, or where the event goes without
/// one.
async fn asked<T>(
    limit: Duration,
    answer: impl Future<Output = Result<T, CdpError>>,
) -> Result<T, Place> {
    match tokio::time::timeout(limit, answer).await {
        Ok(Ok(answer)) => Ok(answer),
        Ok(Err(CdpError::AnotherDocument | CdpError::Detached { .. })) => Err(Place::Page),
        Ok(Err(_)) | Err(_) => Err(Place::Unknown),
    }
}

/// Whether `a` and `b` are closer than [`BEGINS`].
fn is_near(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).hypot(a.1 - b.1) < BEGINS
}

impl Holding {
    /// Notes what `event` presses or releases.
    fn key(&mut self, event: &DispatchKeyEvent) {
        // The same key's value changes with shift, its place does not.
        let is_same = |held: &DispatchKeyEvent| match &event.code {
            Some(_) => held.code == event.code,
            None => held.key == event.key,
        };
        self.keys.retain(|held| !is_same(held));
        if event.kind != KeyEventKind::KeyUp {
            self.keys.push(event.clone());
        }
    }

    /// The releases of the keys held, the last pressed first.
    fn key_releases(&self) -> impl Iterator<Item = DispatchKeyEvent> + '_ {
        self.keys.iter().rev().map(|held| DispatchKeyEvent {
            kind: KeyEventKind::KeyUp,
            // The release of a space clicks a button that has the focus,
            // unless the key goes by another name.
            key: match held.key.as_str() {
                " " => "Unidentified".to_owned(),
                key => key.to_owned(),
            },
            code: held.code.clone(),
            text: None,
            windows_virtual_key_code: held.windows_virtual_key_code,
            modifiers: Modifiers::NONE,
        })
    }

    /// Releases all of it in `tab`, without a click or a drop.
    async fn release(self, tab: Tab) {
        let page = tab.page();
        let keys: Vec<_> = self.key_releases().collect();
        let keys = join_all(keys.iter().map(|event| page.call(event)));
        let presses = release(self.presses, page);
        // A tab or frame that is gone holds nothing any more.
        tokio::join!(presses, keys);
    }
}

impl Press {
    /// Where `event` of the tab `page` is in the frame at `path`, or why it
    /// goes to the page.
    async fn place(
        &mut self,
        path: &FramePath,
        page: &PageSession,
        event: &DispatchMouseEvent,
    ) -> Result<(f64, f64), Place> {
        let (from, to) = (self.at, (event.x, event.y));
        let limit = match event.kind {
            MouseEventKind::Released => END_LIMIT,
            _ => PLACE_LIMIT,
        };
        let is_native = path.frame().evaluate(DRAGS);
        let (place, is_native) = match self.drag {
            Drag::Native => return Err(Place::Page),
            // As the release of most clicks.
            Drag::Near if to == from => return Err(Place::Page),
            Drag::Near => {
                let places = async {
                    tokio::try_join!(path.inward(from.0, from.1), path.inward(to.0, to.1))
                };
                let (start, place) = asked(limit, places).await?;
                if is_near(start, place) {
                    return Err(Place::Page);
                }
                let part = BEGINS / (place.0 - start.0).hypot(place.1 - start.1);
                let begins = DispatchMouseEvent {
                    kind: MouseEventKind::Moved,
                    x: from.0 + (to.0 - from.0) * part,
                    y: from.1 + (to.1 - from.1) * part,
                    click_count: None,
                    ..event.clone()
                };
                // Until it is answered, the frame cannot tell what it began.
                asked(END_LIMIT, page.call(&begins)).await?;
                self.drag = Drag::InFrame { last: place };
                (place, asked(limit, is_native).await?)
            }
            Drag::InFrame { .. } => {
                let answers = async { tokio::try_join!(path.inward(to.0, to.1), is_native) };
                asked(limit, answers).await?
            }
        };
        if is_native == Value::Bool(true) {
            self.drag = Drag::Native;
            return Err(Place::Page);
        }
        self.drag = Drag::InFrame { last: place };
        Ok(place)
    }

    /// Where `event` goes, though the frame may not say in time. A move is left
    /// [`Place::Unknown`] then: the next one says where the pointer is.
    async fn goes(
        &mut self,
        path: &FramePath,
        page: &PageSession,
        event: &DispatchMouseEvent,
    ) -> Place {
        match self.place(path, page, event).await {
            Ok(place) => Place::In(place),
            Err(Place::Unknown) if event.kind == MouseEventKind::Released => {
                // Without it the frame would stay in the drag.
                match self.drag {
                    Drag::InFrame { last } => Place::In(last),
                    // Of a click, which the frame gets once it is free.
                    Drag::Near if is_near(self.at, (event.x, event.y)) => Place::Page,
                    Drag::Near | Drag::Native => Place::In(OUTSIDE),
                }
            }
            Err(place) => place,
        }
    }

    /// Whether it may have begun a drag and drop of the browser's own.
    async fn may_be_native(&self) -> bool {
        match (&self.path, self.drag) {
            (_, Drag::Native) => true,
            (Some(path), Drag::Near | Drag::InFrame { .. }) => {
                let drags = asked(PLACE_LIMIT, path.frame().evaluate(DRAGS)).await;
                matches!(drags, Ok(Value::Bool(true)) | Err(Place::Unknown))
            }
            (None, _) => false,
        }
    }

    fn event(&self, kind: MouseEventKind, (x, y): (f64, f64)) -> DispatchMouseEvent {
        DispatchMouseEvent {
            kind,
            x,
            y,
            button: Some(self.button),
            click_count: None,
            modifiers: Modifiers::NONE,
            delta_x: None,
            delta_y: None,
        }
    }
}

/// Releases `presses` in the tab `page`, without a click or a drop.
async fn release(presses: Vec<Press>, page: &PageSession) {
    let native = join_all(presses.iter().map(Press::may_be_native)).await;
    if let Some((press, _)) = presses.iter().zip(native).find(|(_, native)| *native) {
        // The browser tells only the process whose frame is under the pointer
        // that the drag ended. The one it began in ignores the mouse until
        // then.
        let back = press.event(MouseEventKind::Moved, press.at);
        let _ = tokio::time::timeout(PLACE_LIMIT, page.call(&back)).await;
    }
    let releases = presses.iter().map(|press| async move {
        let session = match &press.path {
            Some(path) => path.frame().session(),
            None => page,
        };
        let outside = press.event(MouseEventKind::Released, OUTSIDE);
        session.call(&outside).await
    });
    // Sent in this order, without waiting for an answer in between.
    let _ = tokio::join!(page.call(&CancelDragging {}), join_all(releases));
}

impl OpenTab {
    /// The mouse button a person holds down in the tab, the first of several.
    pub(in crate::tools::browser) fn person_button(&self) -> Option<MouseButton> {
        self.holding.presses.first().map(|press| press.button)
    }

    /// Sends a person's mouse `event`, of takeover `takeover`: to the frame
    /// that got the press, while they hold a button.
    pub(in crate::tools::browser) async fn person_mouse(
        &mut self,
        mut event: DispatchMouseEvent,
        takeover: u64,
    ) -> Result<(), ToolError> {
        let page = self.tab().page().clone();
        let held = &mut self.holding.presses;
        let mut released;
        let press = match (event.kind, event.button) {
            (MouseEventKind::Pressed, Some(button)) => {
                let press = self.pressed(button, (event.x, event.y)).await;
                self.holding.takeover = takeover;
                self.holding.presses.retain(|held| held.button != button);
                self.holding.presses.push(press);
                // The browser finds the frame of a press itself.
                None
            }
            (MouseEventKind::Released, button) => {
                let index = held.iter().position(|held| Some(held.button) == button);
                released = index.map(|index| held.remove(index));
                released.as_mut()
            }
            (MouseEventKind::Moved, _) => held.first_mut(),
            (MouseEventKind::Pressed, None) | (MouseEventKind::Wheel, _) => None,
        };
        if let Some((press, path)) = press.and_then(|press| {
            let path = press.path.clone()?;
            let is_apart = path.frame().session().session_id() != page.session_id();
            is_apart.then_some((press, path))
        }) {
            let place = press.goes(&path, &page, &event).await;
            if !matches!(press.drag, Drag::Near) {
                // The pointer went as far from where the others were pressed.
                for press in &mut self.holding.presses {
                    if matches!(press.drag, Drag::Near) {
                        press.drag = Drag::InFrame { last: OUTSIDE };
                    }
                }
            }
            match place {
                Place::In(place) => {
                    (event.x, event.y) = place;
                    let sent = answer(path.frame().session().call(&event)).await;
                    return sent.map(drop).map_err(execution);
                }
                Place::Page => {}
                Place::Unknown => return Ok(()),
            }
        }
        self.call(&event).await.map(drop)
    }

    /// `button`, about to be pressed `at` a place in the viewport.
    async fn pressed(&self, button: MouseButton, at: (f64, f64)) -> Press {
        let mut path = None;
        if self.tab().has_isolated_frames() {
            let found = tokio::time::timeout(END_LIMIT, self.tab().frame_at(at.0, at.1)).await;
            path = found.ok().and_then(Result::ok);
        }
        if let Some(path) = &path {
            // A frame too slow to answer still runs it, ahead of the press.
            let noting = path.frame().evaluate(NOTE_DRAGS);
            let _ = tokio::time::timeout(PLACE_LIMIT, noting).await;
        }
        Press {
            button,
            at,
            path,
            drag: Drag::Near,
        }
    }

    /// Sends a person's key `event`, of takeover `takeover`.
    pub(in crate::tools::browser) async fn person_key(
        &mut self,
        event: DispatchKeyEvent,
        takeover: u64,
    ) -> Result<(), ToolError> {
        self.holding.takeover = takeover;
        self.holding.key(&event);
        self.call(&keys::dispatch(event)).await.map(drop)
    }
}

impl Tabs {
    /// Releases what a person whose turn at `browser` ended still holds down.
    pub(super) async fn let_go(&mut self, browser: &SessionBrowser) {
        self.release(|open| {
            let holding = &mut open.holding;
            let is_over = !browser.turn_lasts(holding.takeover);
            is_over.then(|| std::mem::take(holding))
        })
        .await;
    }

    /// Releases `button` where a person pressed it, as they let go of it in tab
    /// `tab`: a press can open a tab, which their client then shows and sends
    /// the release to. Without this their later moves in the first tab drag.
    pub(in crate::tools::browser) async fn let_go_elsewhere(
        &mut self,
        tab: &str,
        button: MouseButton,
    ) {
        self.release(|open| {
            if open.id == tab {
                return None;
            }
            let held = &mut open.holding.presses;
            let index = held.iter().position(|held| held.button == button)?;
            Some(Holding {
                presses: vec![held.remove(index)],
                ..Holding::default()
            })
        })
        .await;
    }

    /// Releases what `take` takes out of each tab.
    async fn release(&mut self, mut take: impl FnMut(&mut OpenTab) -> Option<Holding>) {
        let ended = self.open.iter_mut().filter_map(|open| {
            let holding = take(open)?;
            let holds = !holding.presses.is_empty() || !holding.keys.is_empty();
            // In a task of its own, as the caller may be cancelled.
            holds.then(|| tokio::spawn(holding.release(open.tab().clone())))
        });
        let ended = join_all(ended);
        if tokio::time::timeout(RELEASE_LIMIT, ended).await.is_err() {
            tracing::debug!("a page did not answer the release of what a person held down");
        }
    }
}

#[cfg(test)]
#[path = "holding_tests.rs"]
mod tests;

// Their pages are those of the tests that turn site isolation on, which takes
// a shell script.
#[cfg(all(test, unix))]
#[path = "holding_live_tests.rs"]
mod live_tests;
