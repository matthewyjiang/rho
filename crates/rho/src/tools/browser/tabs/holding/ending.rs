//! How a person's drag ends as a button goes up.
//!
//! The browser lets a page drop only on documents of the origin the drag began
//! in, so that no site reads what a person moves about in another. It checks
//! that among the frames of one process, and leaves those of others to the
//! window it has on a desktop, which input over CDP does not go through. So
//! rho refuses every drop on another process's frame. The browser tells only the
//! document under the pointer that such a drag is over, and the one it began in
//! would ignore the mouse and the keyboard from then on, so rho tells it.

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
    Drop,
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
            Began::InPagesProcess | Began::Unknown => return UNSURE,
            Began::In(path) => path,
        };
        let ending = async {
            let is_native = match (place, self.drag) {
                // It just said that it dragged nothing.
                (Some(Place::In(_)), _) => false,
                (_, Drag::Native) => true,
                (_, Drag::Near | Drag::InFrame { .. }) => {
                    match path.frame().evaluate(DRAGS).await {
                        Ok(drags) => drags == Value::Bool(true),
                        Err(_) => return UNSURE,
                    }
                }
            };
            if !is_native {
                return Ending::Undragged { unsure: false };
            }
            match self.may_drop(path.frame(), tab, release).await {
                true => Ending::Drop,
                false => Ending::Refuse,
            }
        };
        match (tokio::time::timeout(CALL_LIMIT, ending).await, self.drag) {
            (Ok(ending), _) => ending,
            (Err(_), Drag::Native) => Ending::Refuse,
            (Err(_), Drag::Near | Drag::InFrame { .. }) => UNSURE,
        }
    }

    /// Whether what is dragged from the frame `from` may drop where `release` is
    /// in `tab`'s viewport: on a frame of the same process, where the browser
    /// checks the origin. Both frames can change until the browser has the
    /// release, so they are looked at last: it would let the document that took
    /// the source's place have the drop, of whatever origin.
    async fn may_drop(&self, from: &Frame, tab: &Tab, release: &DispatchMouseEvent) -> bool {
        let at = (release.x, release.y);
        if self.moves_to(tab, release, at).await.is_err() {
            return false;
        }
        // The source answers only while it shows the document the drag began in.
        let (over, source) = tokio::join!(tab.frame_at(at.0, at.1), from.evaluate(DRAGS));
        source.is_ok()
            && over.is_ok_and(|over| is_same_session(over.frame().session(), from.session()))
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
