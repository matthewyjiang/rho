//! The clients attached to a feed, and what each is sent of a live event:
//! the event, less the tool output it asked to be left out, and with a
//! surface whole where a window cut the client off from it.

use rho_protocol::{self as wire, Published, Publisher, StreamEvent};

use super::{super::ANSWER_LIMIT, deferred};
use rho_sessions::{
    app::session_events::{encoded_len, Deferrables, OwedSurfaces, SavedTranscript},
    tools::ui::SurfaceViewer,
};

/// One attached client.
pub(super) struct Subscriber {
    pub(super) publisher: Publisher,
    /// The tool output its events leave out, if it asked and the session
    /// defers any.
    pub(super) deferral: Option<wire::ToolOutputDeferral>,
    /// The surfaces its replay did not show it, if a window bounded that.
    pub(super) owed: OwedSurfaces,
    /// Held while the client is attached, when it draws the session's
    /// surfaces: the session's `ui` tool waits for the user only while one
    /// such client follows it.
    pub(super) _viewer: Option<SurfaceViewer>,
}

impl Subscriber {
    pub(super) fn is_gone(&self) -> bool {
        self.publisher.is_gone()
    }
}

/// Sends live `event` to each of `subscribers`, dropping those gone or too
/// far behind; `transcript` is what the session saved before the event's
/// turn. Returns what a deferral may leave out of the event, if a client
/// needed it.
pub(super) fn send<'a>(
    subscribers: &mut Vec<Subscriber>,
    event: &StreamEvent,
    transcript: &SavedTranscript,
    live: impl Iterator<Item = &'a wire::SessionEvent> + Clone,
) -> Option<Deferrables> {
    let mut deferrables: Option<Deferrables> = None;
    // Thinned once for each deferral a client asked.
    let mut thinned: Vec<(wire::ToolOutputDeferral, StreamEvent)> = Vec::new();
    subscribers.retain_mut(|subscriber| {
        let whole = subscriber
            .owed
            .complete(&event.event, || transcript.surfaces(), live.clone())
            .and_then(within_message);
        let sent = match (whole, subscriber.deferral) {
            (Some(whole), deferral) => {
                let mut sent = event.clone();
                sent.event = whole;
                deferred(sent, deferral)
            }
            (None, Some(deferral)) => match thinned.iter().find(|(asked, _)| *asked == deferral) {
                Some((_, sent)) => sent.clone(),
                None => {
                    let mut sent = event.clone();
                    let thin = deferrables
                        .get_or_insert_with(|| Deferrables::of(&event.event))
                        .thin(&event.event, deferral);
                    if let Some(thin) = thin {
                        sent.event = thin;
                    }
                    thinned.push((deferral, sent.clone()));
                    sent
                }
            },
            (None, None) => event.clone(),
        };
        match subscriber.publisher.try_publish_event(sent) {
            Ok(()) => true,
            Err(Published::Lagged | Published::Gone) => false,
        }
    });
    deferrables
}

/// `whole`, an event whose surface was made whole, unless one message could
/// not hold it: the client's connection would fail on that, so the event
/// goes as it is.
pub(super) fn within_message(whole: wire::SessionEvent) -> Option<wire::SessionEvent> {
    let bytes = encoded_len(&whole)?;
    if bytes > ANSWER_LIMIT {
        tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::feed::subscribers",
            bytes,
            limit = ANSWER_LIMIT,
            "a client gets a surface's update alone: whole, it outgrows ANSWER_LIMIT"
        );
        return None;
    }
    Some(whole)
}
