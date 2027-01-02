//! A page of a feed's saved transcript (`rho/session/history`): the newest
//! whole saved entries through one that fit the client's byte budget, at
//! least one, counted as a [`wire::ReplayWindow`] counts them, and each event
//! stamped as a reset replays it.
//!
//! A page is one JSON-RPC message, so it also stops before an entry that
//! would take the answer past [`wire::MAX_LINE_BYTES`]. An entry too large
//! for a message alone goes out as one notice that says so, which carries the
//! stamp of the entry before it, so the client pages on past it.
//!
//! The first call a page shows a surface in carries the surface whole
//! ([`WholeSurfaces`]). That counts toward the message, not the client's
//! budget, so a large surface never leaves a page fewer entries than the
//! client asked for unless the message is full.
//!
//! A page of [`wire::HistoryFilter::Messages`] reads what its budget holds of
//! the conversation and sends only what was said in it ([`messages`]).

use rho_protocol::{
    self as wire, EntryId, ErrorCode, HistoryEvent, RpcError, Seq, SessionHistoryResponse,
};

use super::{
    replay::{shifted, Stamped},
    Feed,
};
use rho_sessions::{
    app::session_events::{
        encoded_len, newest_fitting, Boundary, FeedEvent, SavedSurfaces, WholeSurfaces,
    },
    tools::message_channel,
};

/// How many bytes a page's events may take in one message.
const PAGE_LIMIT: usize = super::super::ANSWER_LIMIT;

/// A page of the transcript, taken under the feed's lock, to render after:
/// its events, the boundaries between them, and the newest entry before it.
pub(in crate::app::daemon_host::sessions) struct HistoryPage {
    events: Box<dyn Iterator<Item = FeedEvent> + Send>,
    /// The tool output the page leaves out, if the client asked and the
    /// session defers any.
    deferral: Option<wire::ToolOutputDeferral>,
    stamps: Vec<Boundary>,
    /// The entry it ends with.
    through: EntryId,
    earlier: Option<EntryId>,
    surfaces: SavedSurfaces,
    only: Option<wire::HistoryFilter>,
}

impl Feed {
    /// The page of the saved transcript `params` asks for, which ends with
    /// saved entry `through`'s events: the newest entries that fit in
    /// `max_bytes`, and at most one message, as sent with its tool output
    /// deferred. `ConversationMoved` when the transcript no longer holds
    /// `through`, as after a rewind.
    pub(in crate::app::daemon_host::sessions) fn history(
        &self,
        params: &wire::SessionHistoryParams,
    ) -> Result<HistoryPage, RpcError> {
        let through = &params.through;
        let state = self.state();
        let deferral = state.deferral(params.defer_tool_output);
        let transcript = &state.transcript;
        let end = transcript.start_of(through).ok_or_else(|| {
            RpcError::new(
                ErrorCode::ConversationMoved,
                format!("the conversation no longer holds entry {through}"),
            )
        })?;
        // An event takes at least its counted bytes in the answer, so what
        // a message holds bounds what the page renders, unless the page
        // leaves most of it out.
        let budget = match params.only {
            None => params.max_bytes.min(PAGE_LIMIT as u64),
            Some(_) => params.max_bytes,
        };
        let (start, earlier) = transcript.fitting_start(end, budget, deferral);
        // The boundary at `end` is on the event after the page.
        let stamps = shifted(transcript, start..end, 0);
        Ok(HistoryPage {
            events: Box::new(transcript.events_from(start).take(end - start)),
            deferral,
            stamps,
            through: through.clone(),
            earlier,
            surfaces: transcript.surfaces(),
            only: params.only,
        })
    }
}

impl HistoryPage {
    /// The page's events as the answer sends them, each stamped as a reset
    /// stamps it, cut to one message.
    pub(in crate::app::daemon_host::sessions) fn render(self) -> SessionHistoryResponse {
        if let Some(wire::HistoryFilter::Messages) = self.only {
            let (page, cuts) = messages(self.events, &self.stamps, &self.through);
            return fit_message(page, &cuts, self.earlier, &self.surfaces);
        }
        let cuts = self.stamps.clone();
        let deferral = self.deferral;
        let page = Stamped::new(
            self.events
                .map(move |event| super::deferred(event.into_stream(Seq(0)), deferral)),
            self.stamps,
        )
        .map(|event| {
            let page = HistoryEvent::from(event);
            let bytes = encoded_len(&page).unwrap_or_default();
            (page, bytes)
        })
        .collect();
        fit_message(page, &cuts, self.earlier, &self.surfaces)
    }
}

/// What was said in `events`, each with the entry that shows it and the
/// bytes it takes, and where `stamps`, the boundaries between `events`, fall
/// among those. The entry of the last is `through`.
fn messages(
    events: impl Iterator<Item = FeedEvent>,
    stamps: &[Boundary],
    through: &EntryId,
) -> (Vec<(HistoryEvent, usize)>, Vec<Boundary>) {
    let mut page = Vec::new();
    let mut cuts: Vec<Boundary> = Vec::new();
    for (index, event) in events.enumerate() {
        while let Some(passed) = stamps.get(cuts.len()).filter(|cut| cut.index <= index) {
            cuts.push(Boundary {
                index: page.len(),
                entry: passed.entry.clone(),
            });
        }
        if let Some(event) = said(event) {
            let mut event = HistoryEvent::from(event.into_stream(Seq(0)));
            let shown_by = stamps.get(cuts.len()).map_or(through, |next| &next.entry);
            event.entry = Some(shown_by.clone());
            let bytes = encoded_len(&event).unwrap_or_default();
            page.push((event, bytes));
        }
    }
    (page, cuts)
}

/// `event` without its images if it says something to the person, or to the
/// agent.
fn said(mut event: FeedEvent) -> Option<FeedEvent> {
    match &mut event.event {
        wire::SessionEvent::UserMessage { content, .. } => {
            for block in content {
                if let wire::ContentBlock::Image { mime_type, .. } = block {
                    *block = wire::ContentBlock::DeferredImage {
                        mime_type: std::mem::take(mime_type),
                    };
                }
            }
            Some(event)
        }
        wire::SessionEvent::AgentMessageChunk { .. } => Some(event),
        wire::SessionEvent::ToolCall(call) => {
            let sent = call.title.as_deref() == Some(message_channel::TOOL_NAME)
                && call.status == Some(wire::ToolStatus::Completed);
            sent.then_some(event)
        }
        _ => None,
    }
}

/// `page`, each event with the bytes it takes, from the first of `cuts`,
/// the boundaries between its entries, after which it fits one message,
/// and the newest entry it then leaves out; the notice an entry too large
/// alone gets in its place. Its surfaces are whole, for which it gives up
/// older entries where the message is full, but never its newest: that one
/// goes as saved when its surfaces do not fit beside it.
fn fit_message(
    mut page: Vec<(HistoryEvent, usize)>,
    cuts: &[Boundary],
    earlier: Option<EntryId>,
    surfaces: &SavedSurfaces,
) -> SessionHistoryResponse {
    // What the events from each on take, with a comma between two.
    let mut from = vec![0; page.len() + 1];
    for (index, (_, bytes)) in page.iter().enumerate().rev() {
        from[index] = from[index + 1] + bytes + 1;
    }
    let taken = |start: usize| from[start] as u64;
    let limit = PAGE_LIMIT as u64;
    let (mut start, mut cut) = newest_fitting(cuts, limit, taken);
    if taken(start) > limit {
        let bytes = page[start..].iter().map(|(_, bytes)| bytes).sum();
        return too_large(bytes, if start == 0 { earlier } else { cut });
    }
    loop {
        let (whole, added) = whole_surfaces(&page[start..], surfaces.replay());
        if taken(start) + added <= limit {
            for (index, event) in whole {
                page[start + index].0.event = event;
            }
            break;
        }
        let shorter = newest_fitting(cuts, limit.saturating_sub(added), taken);
        if shorter.0 == start {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::feed::history",
                added,
                limit,
                "a history page shows a surface's update alone: whole, it outgrows ANSWER_LIMIT"
            );
            break;
        }
        (start, cut) = shorter;
    }
    let earlier = if start == 0 { earlier } else { cut };
    let events = page
        .into_iter()
        .skip(start)
        .map(|(event, _)| event)
        .collect();
    SessionHistoryResponse::new(events, earlier)
}

/// The events of `page` that change once its surfaces are whole, by index,
/// and how many bytes that adds.
fn whole_surfaces(
    page: &[(HistoryEvent, usize)],
    mut surfaces: WholeSurfaces,
) -> (Vec<(usize, wire::SessionEvent)>, u64) {
    let mut added = 0;
    let whole = page
        .iter()
        .enumerate()
        .filter_map(|(index, (event, _))| {
            let whole = surfaces.complete(&event.event)?;
            let grown = encoded_len(&whole)?.saturating_sub(encoded_len(&event.event)?);
            added += grown as u64;
            Some((index, whole))
        })
        .collect();
    (whole, added)
}

/// The page for an entry whose events take `bytes`, past what one message
/// holds: a notice that says so, after `earlier`, the entry before it.
fn too_large(bytes: usize, earlier: Option<EntryId>) -> SessionHistoryResponse {
    let mut notice = HistoryEvent::new(wire::SessionEvent::Notice {
        text: format!(
            "an entry of {bytes} bytes is left out: a history page holds at most \
             {PAGE_LIMIT} bytes of events"
        ),
    });
    notice.after_entry = earlier.clone();
    SessionHistoryResponse::new(vec![notice], earlier)
}

#[cfg(test)]
#[path = "feed_history_tests.rs"]
mod tests;
