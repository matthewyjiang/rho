//! The mouse button and the keys a person driving the browser holds down in a
//! tab: where the rest of a drag goes, and how it ends when their turn does.
//!
//! **A drag.** A page gets the moves and the release of a drag that began in
//! it wherever the pointer goes. The browser sends each event to what is under
//! the pointer instead, which for a frame in a process of its own is wrong once
//! the pointer leaves it. So these go to the frame that got the press.
//!
//! **A drag and drop.** The browser's own would drop on a frame in another
//! process whatever its origin, as it leaves that check to the window it has on
//! a desktop, and would exit if its page left in the middle. So rho has the
//! browser intercept each one, and carries it on in the process it began in
//! alone: only there does the browser take what follows, and only for documents
//! of the origin and the page it began in. The document it began in ignores the
//! mouse and the keyboard until it is told that the drag is over.
//!
//! **The end of a turn.** A person whose client leaves, who hands the browser
//! back or whose browser another person takes over sends no release for what
//! they hold. Without one the page stays in the drag, and the next mouse input
//! goes on with it or drops what was dragged. [`Tabs::let_go`] ends it, each
//! time the tabs are held for the next driver, so before their first input.
//! They chose no click and no drop, so it cancels a drag and drop, or releases
//! the button outside the viewport, where a click has no target but the
//! document. The page still gets a `mouseup` there, and one that handles drags
//! itself, or captures the pointer, does with it what it likes.

use super::super::keys;
use super::{answer, execution, OpenTab, Tabs};
use crate::browser::SessionBrowser;
use futures_util::future::join_all;
use rho_browser::cdp::input::{
    DispatchDragEvent, DispatchKeyEvent, DispatchMouseEvent, DragData, DragEventKind,
    DragIntercepted, KeyEventKind, Modifiers, MouseButton, MouseEventKind, SetInterceptDrags,
};
use rho_browser::frames::FramePath;
use rho_browser::tab::Tab;
use rho_browser::{CdpError, EventStream, PageSession, StreamEnd};
use rho_sdk::tool::ToolError;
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

/// A place outside any viewport, where a release clicks nothing but the document.
const OUTSIDE: (f64, f64) = (-1.0, -1.0);

/// Has a document note the start and the end of a drag and drop that begins in
/// it, for [`NOTED`]: the browser does not say where one began, and the page can
/// move another frame under the pointer just before the press.
const NOTE_DRAGS: &str = r##"(() => {
  const noted = globalThis[Symbol.for("rho.drag")] ??= {
    note(event) { if (event.isTrusted) noted.last = event.type; },
  };
  noted.last = null;
  // Each time, as `document.open()` takes listeners away.
  for (const type of ["dragstart", "dragend"])
    EventTarget.prototype.addEventListener.call(window, type, noted.note, true);
})()"##;

/// The last of these events since. Misses one that the page stops at its window
/// before rho hears it: without the start, nothing is dropped.
const NOTED: &str = r##"globalThis[Symbol.for("rho.drag")]?.last"##;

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

#[derive(Debug)]
struct Press {
    button: MouseButton,
    /// Where in the tab's viewport.
    at: (f64, f64),
    /// `None` when it could not be told, such as at a frame's edge, or was not
    /// this one after all.
    source: Option<Source>,
    drag: Drag,
}

/// The frame that got a press.
#[derive(Debug)]
struct Source {
    path: FramePath,
    /// Where the pointer last was, for the frame's session.
    last: (f64, f64),
    /// Whether [`NOTE_DRAGS`] ran for this press. If not, [`NOTED`] may tell of
    /// an earlier one.
    notes: bool,
}

/// The drag and drop a press may begin.
#[derive(Debug)]
enum Drag {
    /// None, or it is over.
    Idle,
    /// The page's events since the press, which tell of one.
    Watched(EventStream),
    Caught(DragData),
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
            commands: Vec::new(),
        })
    }

    /// Releases all of it in `tab`, without a click or a drop.
    async fn release(self, tab: Tab) {
        let page = tab.page();
        let keys: Vec<_> = self.key_releases().collect();
        let keys = join_all(keys.iter().map(|event| page.call(event)));
        let presses = join_all(self.presses.into_iter().map(|press| press.let_go(&tab)));
        // A tab or frame that is gone holds nothing any more.
        tokio::join!(presses, keys);
    }
}

impl Source {
    fn session(&self) -> &PageSession {
        self.path.frame().session()
    }

    /// Notes where `(x, y)` of the tab's viewport is for the frame's session.
    async fn moves_to(&mut self, (x, y): (f64, f64), limit: Duration) -> Result<(), Missing> {
        match tokio::time::timeout(limit, self.path.inward(x, y)).await {
            Ok(Ok(place)) => {
                self.last = place;
                Ok(())
            }
            Ok(Err(
                CdpError::AnotherDocument | CdpError::Detached { .. } | CdpError::Crashed { .. },
            )) => Err(Missing::Gone),
            Ok(Err(_)) | Err(_) => Err(Missing::Silent),
        }
    }

    /// Begins to carry on the drag of `data` in the document that got the press.
    /// Whether that is the one it began in, and still there: any other would
    /// take the drag as its own, so nothing may follow then.
    async fn begins(&self, data: &DragData) -> bool {
        // Outside, as the pointer may be over another origin's frame already.
        let enter = drag_event(DragEventKind::Enter, OUTSIDE, data.clone());
        let begins = async {
            self.session().call(&enter).await?;
            // After it, so that no other document can have come in before it.
            self.path.frame().evaluate(NOTED).await
        };
        let began = tokio::time::timeout(END_LIMIT, begins).await;
        self.notes && matches!(began, Ok(Ok(noted)) if noted == "dragstart")
    }
}

/// Why a frame did not say where in it the pointer is.
enum Missing {
    /// Its document is gone.
    Gone,
    /// It, or a frame around it, did not answer in time or does not show.
    Silent,
}

fn drag_event(kind: DragEventKind, (x, y): (f64, f64), data: DragData) -> DispatchDragEvent {
    DispatchDragEvent {
        kind,
        x,
        y,
        data,
        modifiers: Modifiers::NONE,
    }
}

impl Press {
    /// Sends `event`, which goes on with this press or ends it, to the frame
    /// that got the press.
    async fn send(&mut self, tab: &Tab, event: &DispatchMouseEvent) -> Result<(), String> {
        let page = tab.page();
        let to = (event.x, event.y);
        let is_release = event.kind == MouseEventKind::Released;
        let source = self
            .source
            .as_mut()
            .filter(|source| source.session().session_id() != page.session_id());
        let Some(source) = source else {
            return answer(page.call(event)).await.map(drop);
        };
        let limit = if is_release { END_LIMIT } else { PLACE_LIMIT };
        match source.moves_to(to, limit).await {
            Err(Missing::Gone) => return answer(page.call(event)).await.map(drop),
            // The next move says where the pointer is.
            Err(Missing::Silent) if !is_release => return Ok(()),
            // Without the release the frame would stay in the drag.
            Ok(()) | Err(Missing::Silent) => {}
        }
        let (x, y) = source.last;
        let event = DispatchMouseEvent {
            x,
            y,
            ..event.clone()
        };
        answer(source.session().call(&event)).await.map(drop)
    }

    /// Whether the browser told of a drag and drop that the press began, and
    /// then what is dragged, unless that was missed.
    fn reported(&mut self) -> Option<Option<DragData>> {
        let Drag::Watched(events) = &mut self.drag else {
            return None;
        };
        let data = loop {
            match events.queued() {
                Ok(Some(event)) => {
                    if let Some(Ok(DragIntercepted { data })) = event.parse() {
                        break Some(data);
                    }
                }
                Ok(None) | Err(StreamEnd::Closed) => return None,
                // One may be among the events missed.
                Err(StreamEnd::Lagged) => break None,
            }
        };
        self.drag = Drag::Idle;
        Some(data)
    }

    /// Takes over the drag and drop that the press began, if it did by now.
    async fn catch(&mut self, tab: &Tab) {
        let Some(data) = self.reported() else {
            return;
        };
        if let (Some(source), Some(data)) = (&self.source, data) {
            if source.begins(&data).await {
                self.drag = Drag::Caught(data);
                return;
            }
        }
        self.cancel_unsure(tab).await;
    }

    /// Carries the drag and drop of `data` on to where `event` is, and drops it
    /// there on a release. The browser decides whether the page takes it.
    async fn drags(&mut self, tab: &Tab, event: &DispatchMouseEvent, data: DragData) {
        let is_release = event.kind == MouseEventKind::Released;
        let limit = if is_release { END_LIMIT } else { PLACE_LIMIT };
        let mut answered = false;
        if let Some(source) = &mut self.source {
            if source.moves_to((event.x, event.y), limit).await.is_ok() {
                let over = DispatchDragEvent {
                    modifiers: event.modifiers,
                    ..drag_event(DragEventKind::Over, source.last, data)
                };
                let sent = async {
                    source.session().call(&over).await?;
                    if is_release {
                        let kind = DragEventKind::Drop;
                        let drop = DispatchDragEvent { kind, ..over };
                        source.session().call(&drop).await?;
                    }
                    Ok::<_, CdpError>(())
                };
                // A page that is gone takes no drop.
                answered = answer(sent).await.is_ok();
            }
        }
        if is_release && !(answered && self.is_ended().await) {
            self.cancel(tab).await;
        }
    }

    /// Whether the document that the press was in heard its drag and drop end, as
    /// after most drops. Telling it again would have it hear a second end, with
    /// no drop, if the first was in another document.
    async fn is_ended(&self) -> bool {
        let Some(source) = &self.source else {
            return false;
        };
        let noted = source.path.frame().evaluate(NOTED);
        let noted = tokio::time::timeout(END_LIMIT, noted).await;
        matches!(noted, Ok(Ok(noted)) if noted == "dragend")
    }

    /// Tells the document that the press was in that its drag and drop is over.
    async fn cancel(&self, tab: &Tab) {
        // The browser takes a place outside the viewport as that document's,
        // whatever is drawn over it by now.
        let (session, at) = match &self.source {
            Some(source) => (source.session(), OUTSIDE),
            None => (tab.page(), self.at),
        };
        let cancel = drag_event(DragEventKind::Cancel, at, DragData::default());
        // One that is gone needs no telling.
        let _ = tokio::time::timeout(PLACE_LIMIT, session.call(&cancel)).await;
    }

    /// As [`Press::cancel`], when the drag may have begun in another frame than
    /// the press was taken for: that one is where the press was.
    async fn cancel_unsure(&mut self, tab: &Tab) {
        if self.source.is_some() {
            self.cancel(tab).await;
            self.source = None;
        }
        self.cancel(tab).await;
    }

    /// Ends the press without a click or a drop.
    async fn let_go(mut self, tab: &Tab) {
        let (x, y) = OUTSIDE;
        let outside = DispatchMouseEvent {
            kind: MouseEventKind::Released,
            x,
            y,
            button: Some(self.button),
            click_count: None,
            modifiers: Modifiers::NONE,
            delta_x: None,
            delta_y: None,
        };
        let source = self.source.as_ref().map(Source::session);
        // A tab or frame that is gone holds nothing any more.
        let _ = answer(source.unwrap_or(tab.page()).call(&outside)).await;
        if matches!(self.drag, Drag::Caught(_)) {
            self.cancel(tab).await;
        } else if self.reported().is_some() {
            self.cancel_unsure(tab).await;
        }
    }
}

fn refused(error: String) -> ToolError {
    execution(format!("the browser could not do that: {error}"))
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
        event: DispatchMouseEvent,
        takeover: u64,
    ) -> Result<(), ToolError> {
        let tab = self.tab().clone();
        let held = &mut self.holding.presses;
        match (event.kind, event.button) {
            (MouseEventKind::Pressed, Some(button)) => {
                if let Some(index) = held.iter().position(|held| held.button == button) {
                    // Its release never came.
                    let (lost, tab) = (held.remove(index), tab.clone());
                    // In a task of its own, so that a busy frame still gets it.
                    let ended = tokio::spawn(async move { lost.let_go(&tab).await });
                    let _ = tokio::time::timeout(END_LIMIT, ended).await;
                }
                let press = self.pressed(button, (event.x, event.y)).await?;
                self.holding.takeover = takeover;
                self.holding.presses.push(press);
                // The browser finds the frame of a press itself.
            }
            (MouseEventKind::Released, button) => {
                let index = held.iter().position(|held| Some(held.button) == button);
                if let Some(mut press) = index.map(|index| held.remove(index)) {
                    press.catch(&tab).await;
                    let mut sent = Ok(());
                    if !matches!(press.drag, Drag::Caught(_)) {
                        sent = press.send(&tab, &event).await;
                        // The browser may tell of a quick one only now.
                        press.catch(&tab).await;
                    }
                    if let Drag::Caught(data) = &press.drag {
                        let data = data.clone();
                        press.drags(&tab, &event, data).await;
                    }
                    return sent.map_err(refused);
                }
            }
            (MouseEventKind::Moved, _) => {
                for press in held.iter_mut() {
                    press.catch(&tab).await;
                    if let Drag::Caught(data) = &press.drag {
                        let data = data.clone();
                        press.drags(&tab, &event, data).await;
                        return Ok(());
                    }
                }
                if let Some(first) = held.first_mut() {
                    return first.send(&tab, &event).await.map_err(refused);
                }
            }
            (MouseEventKind::Pressed, None) | (MouseEventKind::Wheel, _) => {}
        }
        self.call(&event).await.map(drop)
    }

    /// `button`, about to be pressed `at` a place in the viewport.
    async fn pressed(&self, button: MouseButton, at: (f64, f64)) -> Result<Press, ToolError> {
        // The browser begins a drag and drop with this button alone.
        let drag = if button == MouseButton::Left {
            self.call(&SetInterceptDrags { enabled: true }).await?;
            Drag::Watched(self.tab().page().events())
        } else {
            Drag::Idle
        };
        let source = async {
            let path = self.tab().frame_at(at.0, at.1).await.ok()?;
            let last = path.inward(at.0, at.1).await.ok()?;
            Some(Source {
                path,
                last,
                notes: false,
            })
        };
        let mut source = tokio::time::timeout(END_LIMIT, source).await.ok().flatten();
        if let (Some(source), Drag::Watched(_)) = (&mut source, &drag) {
            let noting = source.path.frame().evaluate(NOTE_DRAGS);
            let noted = tokio::time::timeout(PLACE_LIMIT, noting).await;
            source.notes = matches!(noted, Ok(Ok(_)));
        }
        Ok(Press {
            button,
            at,
            source,
            drag,
        })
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
            tracing::debug!(target: "rho_coding_agent::tools::browser::tabs::holding", "a page did not answer the release of what a person held down");
        }
    }
}

#[cfg(test)]
#[path = "holding_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "holding_live_tests.rs"]
mod live_tests;
