//! How a person's drag ends as a button goes up.
//!
//! The browser lets a page drop only on documents of the origin the drag began
//! in, so that no site reads what a person moves about in another.
//! It checks that among the frames of one process, and leaves those of others
//! to the window it has on a desktop, which input over CDP does not go through.
//! So [`Press::drops`] decides about those by origin, as the browser does, and
//! refuses the drop unless both origins are known to be the same. Such a drag
//! also ends only in the process it is dropped in: the document it began in
//! would ignore the mouse and the keyboard from then on, so it is told.

use super::{is_same_session, Began, Drag, Place, Press, CALL_LIMIT, DRAGS, OUTSIDE, PLACE_LIMIT};
use rho_browser::cdp::input::{
    CancelDragging, DispatchDragEvent, DispatchMouseEvent, MouseEventKind,
};
use rho_browser::frames::Frame;
use rho_browser::tab::Tab;
use rho_browser::CdpError;
use serde_json::Value;

/// How a drag ends as a button goes up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ending {
    /// With the release alone.
    Release,
    /// With the release, as no drag and drop is known of. Should there be one
    /// all the same, it is cancelled first.
    Undragged {
        /// Whether that could not be told for sure.
        unsure: bool,
    },
    /// With a drop, or where nothing takes one, as the browser decides.
    Drop {
        /// Whether in another process's frame than it began in, or another
        /// frame of that process that is drawn on its own.
        apart: bool,
    },
    /// Without a drop, as if released where nothing takes it.
    Refuse,
}

impl Press {
    /// How the drag that this press began ends with `release`, in the viewport
    /// of `tab`. `place` is where that goes, if it is this press's own. A busy
    /// document is waited for as long as in any call, as it would be anyway if
    /// all of them shared a process.
    pub(super) async fn ends(
        &self,
        tab: &Tab,
        release: &DispatchMouseEvent,
        place: Option<&Place>,
    ) -> Ending {
        const UNSURE: Ending = Ending::Undragged { unsure: true };
        let path = match &self.began {
            _ if !self.moved => return Ending::Release,
            Began::InPagesProcess if !self.met_isolated => return Ending::Release,
            Began::InPagesProcess => None,
            Began::In(path) => Some(path),
            Began::Unknown => return UNSURE,
        };
        let ending = async {
            if let Some(path) = path {
                let is_native = match (place, self.drag) {
                    // It just said that it dragged nothing.
                    (Some(Place::In(_)), _) => return Ending::Undragged { unsure: false },
                    (_, Drag::Native) => true,
                    (_, Drag::Near | Drag::InFrame { .. }) => {
                        match path.frame().evaluate(DRAGS).await {
                            Ok(drags) => drags == Value::Bool(true),
                            Err(_) => return UNSURE,
                        }
                    }
                };
                if is_native {
                    let drops = self.drops(path.frame(), tab, release).await;
                    return drops.map_or(Ending::Refuse, |apart| Ending::Drop { apart });
                }
            }
            // The browser decides about a drop where the drag began.
            let source = path.map_or(tab.page(), |path| path.frame().session());
            let at = (release.x, release.y);
            let stays = async {
                if path.is_none() {
                    self.moves_to(tab, release, at).await.ok()?;
                }
                let over = tab.frame_at(at.0, at.1).await.ok()?;
                is_same_session(over.frame().session(), source).then_some(())
            };
            match stays.await {
                Some(()) => Ending::Release,
                None => Ending::Undragged {
                    unsure: path.is_none(),
                },
            }
        };
        match (tokio::time::timeout(CALL_LIMIT, ending).await, self.drag) {
            (Ok(ending), _) => ending,
            (Err(_), Drag::Native) => Ending::Refuse,
            (Err(_), Drag::Near | Drag::InFrame { .. }) => UNSURE,
        }
    }

    /// Whether what is dragged from the frame `from` may drop where `release`
    /// is in `tab`'s viewport, and then whether that is [apart](Ending::Drop).
    /// `None` for another origin, and whenever that cannot be told. Both frames
    /// can still change until the browser has the release, so they are looked
    /// at last: the browser would let the document that took the source's place
    /// have the drop, of whatever origin.
    async fn drops(&self, from: &Frame, tab: &Tab, release: &DispatchMouseEvent) -> Option<bool> {
        let at = (release.x, release.y);
        let to = tab.frame_at(at.0, at.1).await.ok()?;
        let to = to.frame();
        let apart = !is_same_session(from.session(), to.session());
        if apart {
            let (one, other) = tokio::try_join!(from.origin(), to.origin()).ok()?;
            if !one.is_same(&other) {
                return None;
            }
        }
        self.moves_to(tab, release, at).await.ok()?;
        let (now, still) = tokio::join!(tab.frame_at(at.0, at.1), from.evaluate(DRAGS));
        // It answers only while it shows the document the drag began in.
        still.ok()?;
        (now.ok()?.frame().document == to.document).then_some(apart)
    }

    /// Tells the document it was in that its drag and drop is over. The browser
    /// takes a place outside the viewport as that document's, whatever is drawn
    /// over it by now. One that is gone needs no telling.
    pub(super) async fn tell_ended(&self, tab: &Tab) {
        let session = match &self.began {
            Began::InPagesProcess => tab.page(),
            Began::In(path) => path.frame().session(),
            Began::Unknown => return,
        };
        let cancel = DispatchDragEvent::cancel(OUTSIDE.0, OUTSIDE.1);
        let _ = tokio::time::timeout(PLACE_LIMIT, session.call(&cancel)).await;
    }

    /// Ends any drag and drop in `tab`, so that `event` drops nothing.
    pub(super) async fn cancel(&self, tab: &Tab, event: &DispatchMouseEvent, unsure: bool) {
        let moves = async |place| {
            let _ = tokio::time::timeout(PLACE_LIMIT, self.moves_to(tab, event, place)).await;
        };
        // The browser tells only the document under the pointer. So where that
        // was at the press is not known, the pointer goes back there first,
        // which a page that is drawn on sees as a stroke back.
        let is_unknown = matches!(self.began, Began::Unknown);
        if is_unknown {
            moves(self.at).await;
        }
        let _ = tokio::time::timeout(PLACE_LIMIT, tab.page().call(&CancelDragging {})).await;
        if is_unknown {
            moves((event.x, event.y)).await;
        }
        // One that began none could take it for the end of one.
        if unsure {
            self.tell_ended(tab).await;
        }
    }

    /// Ends the drag and drop it began in `tab` without a drop. That stands in
    /// for the release, as a drop does.
    pub(super) async fn refuse(&self, tab: &Tab, release: &DispatchMouseEvent) {
        // Out of the frame it is over first, which hears that it left.
        // Cancelling there would have the source told twice.
        let out = self.moves_to(tab, release, OUTSIDE);
        let _ = tokio::time::timeout(PLACE_LIMIT, out).await;
        self.tell_ended(tab).await;
        // For what the page's session still has of it.
        let _ = tokio::time::timeout(PLACE_LIMIT, tab.page().call(&CancelDragging {})).await;
    }

    /// Moves the pointer of `event` to a place in the viewport of `tab`, while
    /// this button is held. The browser crashes on the release of a drag and drop
    /// if the frame that the last move was over is gone (chrome-headless-shell
    /// 158), so one goes ahead of that. It does not on [`CancelDragging`].
    async fn moves_to(
        &self,
        tab: &Tab,
        event: &DispatchMouseEvent,
        place: (f64, f64),
    ) -> Result<(), CdpError> {
        let moved = DispatchMouseEvent {
            modifiers: event.modifiers,
            ..self.event(MouseEventKind::Moved, place)
        };
        tab.page().call(&moved).await.map(drop)
    }
}
