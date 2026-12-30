//! Rebuild a client's view of a session from its saved display rows,
//! without running tools.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
};

use rho_protocol::{
    display::Presentation, MessageId, MessageOrigin, PlanEntry, SearchLocation,
    SessionEvent as WireEvent, ToolCallId, ToolCallUpdate, ToolStatus,
};
use rho_sdk::{
    model::{self, Message, SemanticMessage, ToolResult},
    tool::ToolMetadata,
};

pub use self::entries::{newest_fitting, Boundary};
pub use self::newest::NewestTurns;
pub use self::surfaces::{OwedSurfaces, SavedSurfaces, WholeSurfaces};
use self::{
    entries::TurnEntries,
    finished::{FinishedCalls, JoinedEvents},
    ids::MessageIds,
    surfaces::ShownSurfaces,
};
use super::{
    deferred::DeferrableIndex,
    message_ids::KeyedPart,
    opened_call,
    origins::replayed_origin,
    plan_entries, result_content,
    script_surfaces::{script_surface, ScriptSurfaceState},
    status_update, tools, user_content, CallIds, FeedEvent, UNNAMED_TOOL_TITLE,
};
use crate::{
    app::{interactive_presenter::InteractiveToolPresenter, session_runtime::SessionTools},
    display_transcript::DisplayTranscript,
    session::{
        settled_turn::TurnEnd,
        tree::{
            DisplayRowOrigin, MessageKey, ProjectedMessage, ShownOutput, ShownSurface, SubagentLink,
        },
    },
    tools::{
        agent::starts_subagent,
        mcp::exported_name::McpToolNames,
        process::{starts_process, ProcessManager},
        ui::{SurfaceContent, SurfaceRequest},
    },
};

/// Display rows a session saved together, such as one turn's, kept to
/// replay to a client that attaches with a reset ([`SavedTranscript`]).
///
/// The rows share their messages with the session's history. The events
/// they replay as would not: each tool output appears in them twice, as the
/// call's content and in its card. So the turn keeps the rows, and with
/// them what replay could not derive from the rows again, as it was when
/// they saved: each call's wire id and start metadata, the session's MCP
/// names and its plan. A replay renders the same events from them every
/// time, a row at a time as its client takes them.
///
/// Each saved message replays whole: one event per message, never chunks.
/// A compaction replays as the completed compaction event alone. Message
/// ids derive from the key a live turn saved the row with, so they are the
/// ids it was shown under live (`message_ids`), else from the row it was
/// saved in, as compaction ids do; tool call ids derive from the provider's
/// saved ids, numbered after the rows saved before.
/// A call the history left without a result, as a killed process does,
/// closes `failed`, since history is not running work. A call whose saved
/// result is the interrupted placeholder of a cancelled turn's settling
/// save shows `cancelled`. The turn's replay
/// ends with the session's plan as it stood, when it had one.
///
/// Calls carry the cards Rho's TUI draws for them
/// (`ToolCallUpdate::display`): a call opens with the card live draws at its
/// start, from the saved call alone (`InteractiveToolPresenter::for_saved_calls`),
/// and a result brings the card the TUI restores from history. The call an
/// aborted response was still writing gets none: the wire replays no
/// partial calls. A finished call is usually sent as one event, its open
/// and its result together ([`FinishedCalls`]).
#[derive(Debug)]
pub struct SavedTurn {
    rows: Vec<ProjectedMessage>,
    /// Session working directory; titles show paths relative to it.
    workspace: PathBuf,
    /// The tools' MCP names: they identify MCP calls, whose capped names
    /// cannot be decoded.
    mcp_tools: McpToolNames,
    /// Each call the rows open, in the order replay opens them.
    calls: Vec<OpenedCall>,
    /// The session's background processes, which each replay asks whether
    /// a call's process still runs.
    processes: Option<ProcessManager>,
    plan: Vec<PlanEntry>,
    /// Where in the turn's events the ones JSON cannot hold are, such as one
    /// with a non-UTF-8 path, which no client is sent: its connection would
    /// fail on it. Ascending.
    unencodable: Vec<usize>,
    /// How many events replay renders, those no client is sent included.
    rendered: usize,
    /// How many events a client is sent.
    sent: usize,
    /// How many bytes each event a client is sent takes as JSON, event and
    /// notification, in order, until the transcript sums them.
    sizes: Vec<u32>,
    /// What a deferral may leave out of the events sent, until the
    /// transcript takes it.
    deferrable: DeferrableIndex,
    /// Where the events sent last show each surface, until the transcript
    /// takes it.
    surfaces: ShownSurfaces,
    /// Where its events pass each saved row.
    entries: TurnEntries,
}

/// A call replay opened: its wire id, and what its tool reported at start.
/// Saved calls keep no metadata, so each tool reported what it would at
/// start, as it does live; a result whose call history lost has none.
#[derive(Clone, Debug)]
struct OpenedCall {
    id: ToolCallId,
    start: ToolMetadata,
    /// The A2UI surface a `ui` call showed. Saved calls keep no surface
    /// messages either: the session's surfaces show the call again from
    /// its arguments, which is how they come back after a reload. Only a
    /// call whose saved result says it showed its surface is shown again
    /// ([`crate::tools::ui::showed`]): one that was refused, found no `ui`
    /// tool or never ran showed the user nothing, though its arguments may
    /// be a block the session's surfaces would take now.
    surface: Option<Arc<SurfaceContent>>,
    /// What the `ui` calls of a `codemode` script showed, as saved with its
    /// result. The script never runs again.
    script_surfaces: Vec<Arc<ShownSurface>>,
    /// The background process a `process` call started. While the session
    /// still runs it, as each replay checks, the call shows its output in
    /// the process's terminal, as it does live.
    process: Option<String>,
}

impl SavedTurn {
    /// `rows`, a saved session's display rows (`SavedHistory::display_rows`),
    /// as `tools` describe them now. Numbers their calls after those `ids`
    /// has counted.
    pub(super) fn capture(
        rows: &[ProjectedMessage],
        workspace: &Path,
        tools: SessionTools<'_>,
        ids: &mut CallIds,
    ) -> Self {
        let mcp_tools = tools.mcp_report().tool_names();
        let plan = plan_entries(&tools.todo_state());
        let mut results: HashMap<&str, VecDeque<&ProjectedMessage>> = HashMap::new();
        for row in rows {
            if let Message::ToolResult(result) = &row.message {
                results
                    .entry(result.id.as_str())
                    .or_default()
                    .push_back(row);
            }
        }
        let mut calls = Capture {
            tools,
            ids,
            results,
            opened: Vec::new(),
        };
        // Rendering once, a row at a time, records the calls, finds the
        // events no client can be sent and counts those it is, through
        // `FinishedCalls`, without holding the events.
        let processes = calls.tools.processes().cloned();
        let mut replay = Replay::new(workspace, &mcp_tools, processes.clone());
        let mut count = Count::default();
        let mut entries = TurnEntries::default();
        for row in rows {
            replay.row(row, &mut calls);
            count.take(replay.take_events());
            // A script's surfaces go before its result, which does not repeat
            // them, so no replay may start between the two.
            let settled = count.settled_at().filter(|_| replay.scripts.is_empty());
            entries.row(row.origin.as_ref(), settled);
        }
        replay.finish(&plan);
        count.take(replay.take_events());
        count.finished_calls.finish(&mut count.ready);
        count.send_ready();
        entries.end(count.sent);
        Self {
            rows: rows.to_vec(),
            workspace: workspace.to_owned(),
            mcp_tools,
            calls: calls.opened,
            processes,
            plan,
            rendered: count.rendered,
            sent: count.sent,
            sizes: count.sizes,
            deferrable: count.deferrable,
            surfaces: count.surfaces,
            unencodable: count.unencodable,
            entries,
        }
    }
}

/// What capture counts as it renders a turn, without holding its events.
#[derive(Default)]
struct Count {
    /// Where the events JSON cannot hold are among those rendered.
    unencodable: Vec<usize>,
    rendered: usize,
    /// How many events a client is sent so far.
    sent: usize,
    /// How many bytes each of those takes.
    sizes: Vec<u32>,
    /// What a deferral may leave out of those.
    deferrable: DeferrableIndex,
    /// Where those last show each surface.
    surfaces: ShownSurfaces,
    finished_calls: FinishedCalls,
    ready: VecDeque<FeedEvent>,
}

impl Count {
    /// Counts `events`, just rendered, as `FinishedCalls` sends them.
    fn take(&mut self, events: Vec<FeedEvent>) {
        for event in events {
            if event.encoded_len().is_none() {
                self.unencodable.push(self.rendered);
            } else {
                self.finished_calls.push(event, &mut self.ready);
            }
            self.rendered += 1;
        }
        self.send_ready();
    }

    /// Counts the events `FinishedCalls` let go as sent.
    fn send_ready(&mut self) {
        for event in self.ready.drain(..) {
            let index = self.sent;
            self.sent += 1;
            // A joined call holds two encodable events, and one event is far
            // below 4 GiB.
            let size = event.encoded_len().unwrap_or_default();
            self.sizes.push(u32::try_from(size).unwrap_or(u32::MAX));
            self.deferrable.record(index, &event.event);
            self.surfaces.record(index, &event.event);
        }
    }

    /// How many events are sent so far, when no call open is held for its
    /// result, so those events show every row rendered so far.
    fn settled_at(&self) -> Option<usize> {
        self.finished_calls.is_settled().then_some(self.sent)
    }
}

/// The events replay renders of one [`SavedTurn`], those no client can be
/// sent dropped, a row at a time as they are taken. [`JoinedEvents`] sends
/// them on.
struct TurnEvents {
    turn: Arc<SavedTurn>,
    replay: Replay,
    /// The next row to render.
    row: usize,
    /// The next of the turn's calls to open.
    call: usize,
    finished: bool,
    /// Rendered and not taken yet.
    pending: VecDeque<FeedEvent>,
    /// How many events were rendered before `pending`'s first.
    rendered: usize,
}

impl TurnEvents {
    fn new(turn: Arc<SavedTurn>) -> Self {
        Self {
            replay: Replay::new(&turn.workspace, &turn.mcp_tools, turn.processes.clone()),
            turn,
            row: 0,
            call: 0,
            finished: false,
            pending: VecDeque::new(),
            rendered: 0,
        }
    }
}

impl Iterator for TurnEvents {
    type Item = FeedEvent;

    fn next(&mut self) -> Option<FeedEvent> {
        loop {
            if let Some(event) = self.pending.pop_front() {
                let index = self.rendered;
                self.rendered += 1;
                if self.turn.unencodable.binary_search(&index).is_err() {
                    return Some(event);
                }
                continue;
            }
            let mut calls = Recorded {
                calls: &self.turn.calls,
                next: &mut self.call,
            };
            match self.turn.rows.get(self.row) {
                Some(row) => {
                    self.replay.row(row, &mut calls);
                    self.row += 1;
                }
                None if !self.finished => {
                    self.replay.finish(&self.turn.plan);
                    self.finished = true;
                }
                None => {
                    // Rendering from the rows alone, the replay opens the
                    // calls capture recorded and sends what it counted.
                    debug_assert_eq!(self.call, self.turn.calls.len());
                    debug_assert_eq!(self.rendered, self.turn.rendered);
                    return None;
                }
            }
            self.pending.extend(self.replay.take_events());
        }
    }
}

/// The turns a session saved, in order, as a client that resets replays
/// them.
#[derive(Debug, Default)]
pub struct SavedTranscript {
    /// Shared with the replays under way, which render them as their
    /// clients take the events.
    turns: Vec<Arc<SavedTurn>>,
    /// How many events a replay sends.
    sent: usize,
    /// Where a replay's events pass each saved entry, counted from its
    /// first event, ascending.
    boundaries: Vec<Boundary>,
    /// How many bytes the replay's events through each take as JSON.
    totals: Vec<u64>,
    /// What a deferral may leave out of the replay's events.
    deferrable: DeferrableIndex,
    /// Where the replay's events last show each surface.
    surfaces: ShownSurfaces,
}

impl SavedTranscript {
    pub fn push(&mut self, mut turn: SavedTurn) {
        let offset = self.sent;
        self.boundaries
            .extend(turn.entries.boundaries().iter().map(|boundary| Boundary {
                index: offset + boundary.index,
                entry: boundary.entry.clone(),
            }));
        debug_assert_eq!(turn.sizes.len(), turn.sent, "one size per event sent");
        let mut total = self.totals.last().copied().unwrap_or_default();
        self.totals
            .extend(std::mem::take(&mut turn.sizes).into_iter().map(|size| {
                total += u64::from(size);
                total
            }));
        self.deferrable
            .append(offset, std::mem::take(&mut turn.deferrable));
        self.surfaces
            .append(offset, std::mem::take(&mut turn.surfaces));
        self.sent += turn.sent;
        self.turns.push(Arc::new(turn));
    }

    /// The events that replay the last turn pushed, as [`Self::events_from`]
    /// does.
    pub fn last_turn_events(&self) -> impl Iterator<Item = FeedEvent> + Send + Sync + 'static {
        self.turns.last().cloned().into_iter().flat_map(turn_events)
    }

    pub fn is_empty(&self) -> bool {
        self.sent == 0
    }

    /// How many events the transcript's replay sends.
    pub fn len(&self) -> usize {
        self.sent
    }

    /// Every turn's events, [`Self::events_from`] the first.
    #[cfg(any(test, feature = "test-support"))]
    pub fn events(&self) -> impl Iterator<Item = FeedEvent> + Send + Sync + 'static {
        self.events_from(0)
    }
}

/// The events that replay saved `turn`, rendered as they are taken.
fn turn_events(turn: Arc<SavedTurn>) -> JoinedEvents<TurnEvents> {
    let sent = turn.sent;
    JoinedEvents::new(TurnEvents::new(turn), sent)
}

/// Where replay gets the wire id and start metadata of each call it opens.
trait CallSource {
    /// The next call's: `call`, opened under saved id `saved`, or `None`
    /// for a result whose call history lost.
    fn open(&mut self, saved: &str, call: Option<&model::ToolCall>) -> OpenedCall;
}

/// Opens calls as a turn saves: numbered after the session's earlier calls,
/// with what the session's tools report for them now, recorded.
struct Capture<'a> {
    tools: SessionTools<'a>,
    ids: &'a mut CallIds,
    /// The saved results under each id, in the rows' order: those of the
    /// calls opened under the id, in theirs. They say what a call showed; one
    /// the rows hold no result for showed nothing.
    results: HashMap<&'a str, VecDeque<&'a ProjectedMessage>>,
    opened: Vec<OpenedCall>,
}

impl CallSource for Capture<'_> {
    fn open(&mut self, saved: &str, call: Option<&model::ToolCall>) -> OpenedCall {
        let start = call
            .and_then(|call| {
                let tool = self.tools.tool_named(&call.name)?;
                Some(tool.start_metadata(&call.arguments))
            })
            .unwrap_or_default();
        let result = call.and_then(|_| self.results.get_mut(saved)?.pop_front());
        let showed = result.is_some_and(|row| match &row.message {
            Message::ToolResult(result) => crate::tools::ui::showed(result),
            _ => false,
        });
        let surface = call
            .filter(|call| showed && call.name == crate::tools::ui::TOOL_NAME)
            .and_then(|call| {
                let request = SurfaceRequest::of_arguments(&call.arguments)?;
                self.tools.surfaces()?.show(saved, &request).ok()
            });
        let script_surfaces = result
            .and_then(|row| row.output.as_deref())
            .zip(self.tools.surfaces())
            .map(|(output, host)| {
                let shown = output.surfaces.iter();
                shown.filter(|shown| host.restore(shown)).cloned().collect()
            })
            .unwrap_or_default();
        let process = call
            .filter(|call| starts_process(&call.name, &call.arguments))
            .and_then(|_| self.tools.processes()?.process_started_by(saved));
        let opened = OpenedCall {
            id: self.ids.open(saved),
            start,
            surface,
            script_surfaces,
            process,
        };
        self.opened.push(opened.clone());
        opened
    }
}

/// Opens the calls a [`Capture`] recorded, in order.
struct Recorded<'a> {
    calls: &'a [OpenedCall],
    next: &'a mut usize,
}

impl CallSource for Recorded<'_> {
    fn open(&mut self, _saved: &str, _call: Option<&model::ToolCall>) -> OpenedCall {
        let opened = self
            .calls
            .get(*self.next)
            .cloned()
            .expect("a saved turn renders the calls its capture opened");
        *self.next += 1;
        opened
    }
}

/// Opens calls numbered from the session's first, with no start metadata:
/// enough to name them, which is all [`row_locations`] reads.
struct Numbered(CallIds);

impl CallSource for Numbered {
    fn open(&mut self, saved: &str, _call: Option<&model::ToolCall>) -> OpenedCall {
        OpenedCall {
            id: self.0.open(saved),
            start: ToolMetadata::default(),
            surface: None,
            script_surfaces: Vec::new(),
            process: None,
        }
    }
}

/// Where a reset's replay shows each of `rows`, a saved session's display
/// rows as a load replays them (`SavedHistory::display_rows`): the id of
/// the first event that shows the row, or `None` when no event with an id
/// does, as for a card. Renders the rows as [`SavedTurn::capture`] does,
/// calls numbered from the session's first, so session search can point a
/// client at the event its replay sent.
pub fn row_locations(rows: &[ProjectedMessage]) -> Vec<Option<SearchLocation>> {
    let mut replay = Replay::new(
        Path::new(""),
        &McpToolNames::default(),
        /*processes*/ None,
    );
    let mut calls = Numbered(CallIds::default());
    rows.iter()
        .map(|row| {
            replay.row(row, &mut calls);
            replay.take_events();
            replay.shown.take()
        })
        .collect()
}

/// The id replay gives the first message of the display row saved at
/// `origin`: a live user message saved there takes it too, so a client sees
/// one message whether it watched the prompt live or got it replayed.
pub(super) fn saved_message_id(DisplayRowOrigin { node, row }: &DisplayRowOrigin) -> MessageId {
    saved_id(&format!("{node}-{row}"), /*part*/ 0)
}

/// The id a replay gives the user message of the display row saved at
/// `origin` under `key`: the one the live turn that keyed it gave it, or
/// one derived from where it was saved.
pub fn row_user_message_id(origin: &DisplayRowOrigin, key: Option<&MessageKey>) -> MessageId {
    match key {
        Some(key) => super::user_message_id(key),
        None => saved_message_id(origin),
    }
}

/// The id of message `part` of the unkeyed row saved at `saved`.
fn saved_id(saved: &str, part: u32) -> MessageId {
    MessageId::new(format!("saved-{saved}-{part}"))
}

/// A replay of display rows under way: what it needs from the rows it
/// rendered to render the next.
struct Replay {
    /// Session working directory; titles show paths relative to it.
    workspace: PathBuf,
    /// The session's MCP tool names.
    mcp_tools: McpToolNames,
    /// Draws calls as the TUI draws them, for `ToolCallUpdate::display`.
    presenter: InteractiveToolPresenter,
    /// The session's background processes, as they run now: a call shows
    /// the terminal of the process it started only while it runs.
    processes: Option<ProcessManager>,
    /// The latest call opened under each saved id, for its results.
    calls: HashMap<String, ReplayedCall>,
    /// The saved ids of the scripts that showed surfaces and wait for their
    /// result.
    scripts: HashSet<String>,
    /// How many calls replay opened.
    opened: usize,
    message_ids: MessageIds,
    /// When the row being rendered was saved, which the events that show
    /// it carry ([`Self::push`]).
    saved_at: Option<u64>,
    /// How the turn whose final save holds the row being rendered ended.
    turn_end: Option<TurnEnd>,
    /// The run the row being rendered, an `agent` call's result, links, as
    /// saved with it.
    subagent: Option<SubagentLink>,
    /// Who wrote the row being rendered, a user message, when the person
    /// did not, as saved with it.
    message_origin: Option<MessageOrigin>,
    /// What the row being rendered, a tool result, showed that the model
    /// did not get, as saved for it.
    output: Option<Arc<ShownOutput>>,
    /// The id of the first event that showed the row being rendered, for
    /// [`row_locations`].
    shown: Option<SearchLocation>,
    /// Rendered since the last [`Self::take_events`].
    events: Vec<FeedEvent>,
}

/// A call replay opened, and what it shows so far.
struct ReplayedCall {
    id: ToolCallId,
    /// The saved call, or a stand-in for an orphan result's, which its
    /// results' cards are drawn from.
    call: model::ToolCall,
    status: ToolStatus,
    /// Its results so far, shared with the rows: a later result's content
    /// includes theirs.
    results: Vec<Arc<ToolResult>>,
    /// How many calls replay opened before it, for closing calls in order.
    opened_at: usize,
    /// The A2UI surface it showed, which every update of the call repeats.
    surface: Option<Arc<SurfaceContent>>,
    /// The terminal its process shows output in, which its results show
    /// after their own content.
    terminal: Option<rho_protocol::ToolContent>,
    /// The subagent it started, as saved with its result, which its
    /// results show last. A call saved by a daemon before 3.10 has none.
    subagent: Option<rho_protocol::SubagentRef>,
}

impl ReplayedCall {
    /// Without a card, so [`FinishedCalls`] keeps it apart from its open.
    fn closed(self) -> WireEvent {
        WireEvent::tool_call(status_update(self.id, Some(ToolStatus::Failed)))
    }

    /// The call's content: every result's, in order, then the surface it
    /// showed, the terminal of the process it started, the subagent it
    /// started, and the session it named.
    fn content(&self) -> Vec<rho_protocol::ToolContent> {
        self.results
            .iter()
            .flat_map(|result| result_content(&result.content, &result.images))
            .chain(self.surface.as_deref().map(SurfaceContent::wire))
            .chain(self.terminal.clone())
            .chain(
                self.subagent
                    .clone()
                    .map(rho_protocol::ToolContent::Subagent),
            )
            .chain(
                self.results.last().and_then(|result| {
                    tools::saved_session(&self.call, self.status, &result.content)
                }),
            )
            .collect()
    }
}

impl Replay {
    fn new(workspace: &Path, mcp_tools: &McpToolNames, processes: Option<ProcessManager>) -> Self {
        Self {
            processes,
            workspace: workspace.to_owned(),
            mcp_tools: mcp_tools.clone(),
            presenter: InteractiveToolPresenter::for_saved_calls(
                workspace.to_owned(),
                mcp_tools.clone(),
            ),
            calls: HashMap::new(),
            scripts: HashSet::new(),
            opened: 0,
            message_ids: MessageIds::default(),
            saved_at: None,
            turn_end: None,
            subagent: None,
            message_origin: None,
            output: None,
            shown: None,
            events: Vec::new(),
        }
    }

    /// Renders `row`, opening its calls from `calls`.
    fn row(&mut self, row: &ProjectedMessage, calls: &mut dyn CallSource) {
        self.message_ids
            .enter(row.origin.as_ref(), row.key.as_ref());
        self.saved_at = row.saved_at;
        self.turn_end = row.turn_end;
        self.subagent = row.subagent.clone();
        self.message_origin = row.message_origin.clone();
        self.output = row.output.clone();
        self.shown = None;
        self.message(&row.message, calls);
        if let Some(end) = row.settled.as_ref().and_then(past_turn_end) {
            self.push(end);
        }
    }

    /// Sends `event`, which shows the row being rendered, timed as the row
    /// was saved. What the replay adds of its own, such as closing a call
    /// it left open, goes to [`Self::events`] untimed.
    fn push(&mut self, event: impl Into<FeedEvent>) {
        let mut event = event.into();
        event.at = self.saved_at;
        if self.shown.is_none() {
            self.shown = location(&event.event);
        }
        self.events.push(event);
    }

    /// Ends the replay: closes the calls the rows left open, in the order
    /// they opened, then sends `plan` when it has entries.
    fn finish(&mut self, plan: &[PlanEntry]) {
        let mut unfinished: Vec<_> = std::mem::take(&mut self.calls)
            .into_values()
            .filter(|call| call.status == ToolStatus::InProgress)
            .collect();
        unfinished.sort_by_key(|call| call.opened_at);
        self.events.extend(
            unfinished
                .into_iter()
                .map(|call| FeedEvent::from(call.closed())),
        );
        if !plan.is_empty() {
            self.events.push(
                WireEvent::Plan {
                    entries: plan.to_vec(),
                }
                .into(),
            );
        }
    }

    fn take_events(&mut self) -> Vec<FeedEvent> {
        std::mem::take(&mut self.events)
    }

    fn message(&mut self, message: &Message, calls: &mut dyn CallSource) {
        // A result is kept, shared, until its call's last result.
        if let Message::ToolResult(result) = message {
            self.result(result, calls);
            return;
        }
        match message.semantic() {
            SemanticMessage::ToolResult(_) => unreachable!("matched above"),
            semantic @ (SemanticMessage::User(blocks) | SemanticMessage::BoundaryInput(blocks)) => {
                let content = user_content(blocks);
                if !content.is_empty() {
                    let message = self.message_ids.next(KeyedPart::Whole);
                    let mut event = FeedEvent::from(WireEvent::UserMessage {
                        message,
                        content,
                        steer: None,
                    });
                    event.origin = replayed_origin(&semantic, self.message_origin.as_ref());
                    self.push(event);
                }
            }
            SemanticMessage::Assistant(blocks) => self.agent(blocks, calls),
            SemanticMessage::EnrichedAssistant(assistant) => {
                // Reasoning streams before the text and calls it led to, so
                // it replays first too.
                if let Some(summary) = assistant
                    .reasoning_summary
                    .as_deref()
                    .filter(|summary| !summary.is_empty())
                {
                    let message = self.message_ids.next(KeyedPart::Thought);
                    self.push(WireEvent::ThoughtChunk {
                        message,
                        text: summary.to_owned(),
                    });
                }
                self.agent(&assistant.content, calls);
            }
            SemanticMessage::AbortedAssistant(assistant) => self.agent(&assistant.content, calls),
            SemanticMessage::System(text) => {
                let Some(transcript) = DisplayTranscript::from_display(text) else {
                    return;
                };
                for row in &transcript.0 {
                    let ids = &mut self.message_ids;
                    for event in rows::replayed_row(row, || ids.compaction()) {
                        self.push(event);
                    }
                }
            }
            // Display rows never hold model-only entries.
            SemanticMessage::CompactionSummary(_)
            | SemanticMessage::ModelContext(_)
            | SemanticMessage::ReasoningShift(_) => {}
        }
    }

    /// An assistant message: its text, as one message per run of text
    /// between tool calls (live text after a call is a new message too), and
    /// its calls. The wire's agent messages carry text only, so images an
    /// assistant message holds are not replayed.
    fn agent(&mut self, blocks: &[model::ContentBlock], calls: &mut dyn CallSource) {
        let mut text = String::new();
        for block in blocks {
            match block {
                model::ContentBlock::Text(part) => text.push_str(part),
                model::ContentBlock::Image(_) => {}
                model::ContentBlock::ToolCall(call) => {
                    self.agent_text(std::mem::take(&mut text));
                    self.call(call, calls);
                }
            }
        }
        self.agent_text(text);
    }

    fn agent_text(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        let message = self.message_ids.agent();
        self.push(WireEvent::AgentMessageChunk { message, text });
    }

    fn call(&mut self, call: &model::ToolCall, calls: &mut dyn CallSource) {
        let mut opened_as = calls.open(&call.id, Some(call));
        let script_surfaces = std::mem::take(&mut opened_as.script_surfaces);
        let OpenedCall {
            id,
            start: metadata,
            surface,
            ..
        } = &opened_as;
        // Drawn as live draws the call's start; an empty saved id cannot
        // start, so its proposal's card stands.
        let proposed = self.presenter.proposed(call.clone()).card;
        let card = rho_sdk::ToolCallId::from_string(call.id.as_str()).map_or(proposed, |call_id| {
            self.presenter
                .started(call_id, call.name.clone(), (*metadata).clone())
                .card
        });
        // Its result's card is drawn from the saved call.
        self.presenter.forget(&call.id);
        let post = call.name == crate::tools::message_channel::TOOL_NAME;
        let opened = ToolCallUpdate {
            display: (!post).then_some(Presentation::Card(card)),
            // A call that waited showed its surface before it had a result,
            // so [`FinishedCalls`] does not hold its open.
            content: surface
                .as_deref()
                .map(|surface| vec![SurfaceContent::wire(surface)]),
            ..opened_call(
                id.clone(),
                &call.name,
                (!post).then(|| call.arguments.clone()),
                metadata,
                &self.workspace,
                &self.mcp_tools,
            )
        };
        self.open(&call.id, opened_as, call.clone(), Vec::new(), opened);
        if !script_surfaces.is_empty() {
            self.scripts.insert(call.id.clone());
        }
        for shown in &script_surfaces {
            self.push(script_surface(shown, ScriptSurfaceState::Shown));
        }
    }

    /// A result updates the latest call opened under its id; results replace
    /// a call's content as a whole, so it keeps earlier output. An orphan
    /// result still opens a complete card.
    fn result(&mut self, result: &Arc<ToolResult>, calls: &mut dyn CallSource) {
        let status = result_status(result, self.turn_end);
        let ok = status == ToolStatus::Completed;
        let output = self.output.as_deref();
        self.scripts.remove(&result.id);
        if let Some(call) = self.calls.get_mut(&result.id) {
            call.status = status;
            call.results.push(Arc::clone(result));
            // Saved with the result, so a call under a reused id never
            // shows another's.
            if starts_subagent(&call.call.name) {
                if let Some(link) = &self.subagent {
                    call.subagent = Some(tools::subagent_ref(link));
                }
            }
            let shown = self
                .presenter
                .historical(&call.call, ok, &result.content, output);
            let post = call.call.name == crate::tools::message_channel::TOOL_NAME;
            let update = WireEvent::tool_call(ToolCallUpdate {
                content: Some(call.content()),
                display: (!post).then_some(shown.presentation),
                raw_input: (post && ok).then(|| call.call.arguments.clone()),
                ..status_update(call.id.clone(), Some(status))
            });
            self.push(update);
            return;
        }
        let opened_as = calls.open(&result.id, None);
        let id = opened_as.id.clone();
        // Drawn as the TUI draws a result whose call history lost.
        let call = model::ToolCall::new(
            result.id.clone(),
            "tool".into(),
            serde_json::Value::Object(Default::default()),
        );
        let shown = self
            .presenter
            .historical(&call, ok, &result.content, output);
        let orphan = ToolCallUpdate {
            title: Some(UNNAMED_TOOL_TITLE.to_owned()),
            kind: Some(rho_protocol::ToolKind::Other),
            content: Some(result_content(&result.content, &result.images)),
            display: Some(shown.presentation),
            ..status_update(id.clone(), Some(status))
        };
        self.open(
            &result.id,
            opened_as,
            call,
            vec![Arc::clone(result)],
            orphan,
        );
    }

    /// Sends `opened`, the card of `call` opened as `opened_as` under
    /// `saved` with `results` so far, first closing a call still open under
    /// the same saved id, which it supersedes.
    fn open(
        &mut self,
        saved: &str,
        opened_as: OpenedCall,
        call: model::ToolCall,
        results: Vec<Arc<ToolResult>>,
        opened: ToolCallUpdate,
    ) {
        let call = ReplayedCall {
            id: opened_as.id,
            call,
            status: opened.status.unwrap_or(ToolStatus::InProgress),
            results,
            opened_at: self.opened,
            surface: opened_as.surface,
            terminal: opened_as
                .process
                .and_then(|process| tools::terminal(self.processes.as_ref(), &process)),
            subagent: None,
        };
        self.opened += 1;
        if let Some(superseded) = self.calls.insert(saved.to_owned(), call) {
            if superseded.status == ToolStatus::InProgress {
                // The replay's own closing, which shows no saved row.
                self.events.push(superseded.closed().into());
            }
        }
        self.push(WireEvent::tool_call(opened));
    }
}

/// The status a saved result shows: a call a cancelled turn interrupted
/// ended `cancelled`, as live closes an attached one; any other failure
/// `failed`, as an interruption by a failed run or a lost process does live.
/// No rho tool runs detached (every `execution_mode` is `Sync`), so live and
/// replay agree. Only an SDK host with async tools differs: live shows a
/// detached job the cancel interrupted `failed`, since its failure arrives
/// before the run's cancel.
fn result_status(result: &ToolResult, turn_end: Option<TurnEnd>) -> ToolStatus {
    if !result.is_failure() {
        return ToolStatus::Completed;
    }
    match turn_end {
        Some(TurnEnd::Cancelled | TurnEnd::TimedOut | TurnEnd::ReasoningDeadline)
            if result.is_interrupted() =>
        {
            ToolStatus::Cancelled
        }
        Some(
            TurnEnd::Completed
            | TurnEnd::Refused
            | TurnEnd::TokenLimit
            | TurnEnd::StepLimit
            | TurnEnd::Cancelled
            | TurnEnd::TimedOut
            | TurnEnd::ReasoningDeadline
            | TurnEnd::Failed
            | TurnEnd::Unknown,
        )
        | None => ToolStatus::Failed,
    }
}

/// The id `event` gives what it shows, as session search names it.
fn location(event: &WireEvent) -> Option<SearchLocation> {
    match event {
        WireEvent::UserMessage { message, .. }
        | WireEvent::AgentMessageChunk { message, .. }
        | WireEvent::ThoughtChunk { message, .. } => Some(SearchLocation::Message {
            id: message.clone(),
        }),
        WireEvent::ToolCall(update) => Some(SearchLocation::ToolCall {
            id: update.id.clone(),
        }),
        _ => None,
    }
}

#[path = "replay_ends.rs"]
mod ends;
pub use ends::past_turn_end;
#[path = "replay_entries.rs"]
mod entries;
#[path = "replay_finished.rs"]
mod finished;
#[path = "replay_ids.rs"]
mod ids;
#[path = "replay_newest.rs"]
mod newest;
#[path = "replay_rows.rs"]
mod rows;
#[path = "replay_surfaces.rs"]
mod surfaces;

#[cfg(any(test, feature = "test-support"))]
#[path = "replay_fixtures.rs"]
pub(super) mod fixtures;
#[cfg(test)]
#[path = "replay_tests.rs"]
mod tests;
