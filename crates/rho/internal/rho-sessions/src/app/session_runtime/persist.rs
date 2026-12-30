//! Saving sessions so a host's reload (ACP `session/load`) and the TUI's
//! `/resume` can replay them.
//!
//! A new session writes no file until it first saves. Hosts open sessions
//! they never prompt (T3 Code's provider refresh runs `session/new` every few
//! minutes), and each would otherwise leave an empty row in `/resume`. The
//! TUI defers its file the same way.
//!
//! Hosts restart agents by killing them: T3 Code sends SIGTERM, then SIGKILL
//! one second later. A reload must still replay the whole conversation,
//! so a turn saves at every SDK step boundary (before each provider request
//! and after each model reply), not only when it ends. The first save also
//! writes the user's message, so replay shows what was asked even when the
//! turn never finished. Each save adds the turn's new history rows (tool
//! calls, results, interim replies) to the display transcript, as the TUI
//! does, so a resumed session shows the work and not only the final answer.
//! Background results the run applied are saved as the rows the host was
//! shown for them, in place of the model's copy.
//!
//! A refusal (ACP's `refusal` stop reason) promises that the refused prompt
//! and everything after it leave the next prompt. A turn that only produced
//! model replies is rolled back after it is saved: the session moves back to
//! the node it started from, so the refused turn stays in the file as an
//! abandoned branch that neither the model nor a reload sees.
//!
//! An [`SessionPersistence::Ephemeral`] session (`rho run --no-save`) never
//! writes a file: its turns run the same way and save nothing, and a refusal
//! rolls back only its live history.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

use rho_protocol::MessageOrigin;
use rho_sdk::{
    model::{ContentBlock, Message, SemanticMessage},
    RunOutcome, SessionId, SessionSnapshot, SessionStore, SessionStoreFuture, UserInput,
};

use super::{
    events::{InsertedMessage, TurnKeys},
    left_out::LeftOut,
    saved_settings::SettingsRecord,
    shown_outputs::{FinishedCall, UnsavedOutputs},
    started_sessions::SharedChoice,
    subagent_links::linked_subagents,
    tree::SavedTree,
    turn_anchor::{last_row, Anchor},
    PromptScope, SessionRuntime,
};
use crate::{
    added_dirs::AddedDirs,
    app::{
        active_prompt::ActivePrompt, lost_work::ReadEnds, peer_sessions::Receipt,
        starter_report::StarterReport, subagent_manager::SubagentManager,
    },
    config::Config,
    display_transcript::{DisplayRow, DisplayTranscript},
    session::{
        settled_turn::{SettledTurn, TurnEnd, TurnMark, TurnSave, UserRow},
        tree::{DisplayMarks, NodeId},
        Session as StoredSession, SessionPersistence, SessionProvenance,
    },
    tools::todo::{is_restatement, TodoState},
};

/// Creates a new session's file on its first save.
pub(crate) type CreateStoredSession = Box<dyn Fn() -> anyhow::Result<StoredSession> + Send + Sync>;

/// A session's workspace and file. The file is absent until the first save
/// of a new session, and always for an ephemeral one.
pub struct SessionStorage {
    cwd: PathBuf,
    file: OnceLock<StoredSession>,
    create: Mutex<Option<CreateStoredSession>>,
    /// Reads the tree of `file` beside the runtime, from its first save on.
    tree: SavedTree,
}

impl SessionStorage {
    /// Storage for a new session `id` in `cwd`, created on first save and
    /// recording the `provenance` that opened it.
    pub(crate) fn deferred(
        cwd: PathBuf,
        id: String,
        agent: crate::session::SavedAgent,
        provenance: SessionProvenance,
    ) -> Self {
        let file_cwd = cwd.clone();
        Self::unsaved(
            cwd,
            Box::new(move || {
                StoredSession::create_with_id(&file_cwd, &id, &agent, provenance.clone())
            }),
        )
    }

    /// Storage in `cwd` whose file `create` makes on first save.
    pub(crate) fn unsaved(cwd: PathBuf, create: CreateStoredSession) -> Self {
        Self {
            cwd,
            file: OnceLock::new(),
            create: Mutex::new(Some(create)),
            tree: SavedTree::default(),
        }
    }

    /// Storage for a session already on disk.
    pub(crate) fn saved(stored: StoredSession) -> Self {
        Self {
            cwd: stored.cwd().to_path_buf(),
            tree: SavedTree::of(&stored),
            file: OnceLock::from(stored),
            create: Mutex::new(None),
        }
    }

    /// Storage in `cwd` for a session that is never written.
    pub(crate) fn ephemeral(cwd: PathBuf) -> Self {
        Self {
            cwd,
            file: OnceLock::new(),
            create: Mutex::new(None),
            tree: SavedTree::default(),
        }
    }

    /// The session's workspace directory.
    pub(crate) fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// The session file, if it exists yet.
    pub(crate) fn file(&self) -> Option<&StoredSession> {
        self.file.get()
    }

    /// A child edit can make the first save without holding the runtime.
    /// Bind the sidecars then too, including files inherited by a fork.
    pub(super) fn bind_tools(&mut self, tools: &crate::tools::sdk_registry::AppToolSet) {
        let pending = self
            .create
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(create) = pending.take() {
            let bind = tools.storage_binding();
            *pending = Some(Box::new(move || {
                let stored = create()?;
                bind(Some(&stored));
                Ok(stored)
            }));
        } else if let Some(file) = self.file() {
            tools.bind_storage(Some(file));
        }
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, Option<CreateStoredSession>> {
        self.create
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn ensure_file(&self) -> anyhow::Result<Option<&StoredSession>> {
        if self.file().is_none() {
            // Release the tool handles on success, but keep them for a retry.
            let mut pending = self.pending();
            if let Some(create) = &*pending {
                let stored = create()?;
                self.tree.saved_as(&stored);
                let _ = self.file.set(stored);
                *pending = None;
            }
        }
        Ok(self.file())
    }

    /// The session's saved tree, for a reader that holds no runtime.
    pub(super) fn saved_tree(&self) -> &SavedTree {
        &self.tree
    }

    /// Whether the session is ever written, which the children it starts
    /// follow.
    pub(crate) fn persistence(&self) -> SessionPersistence {
        if self.pending().is_some() || self.file().is_some() {
            SessionPersistence::Saved
        } else {
            SessionPersistence::Ephemeral
        }
    }
}

impl SessionRuntime {
    /// The session file, created now if this is the session's first save,
    /// or `None` for an ephemeral session, which saves nothing.
    pub(super) fn stored(&mut self) -> anyhow::Result<Option<&StoredSession>> {
        self.storage.ensure_file()
    }

    /// The session's file and the node the conversation goes on from, which
    /// this saves first when nothing has, as for a new session or a fork.
    /// `None` for an ephemeral session.
    pub(super) fn saved_start(&mut self) -> anyhow::Result<Option<(StoredSession, NodeId)>> {
        let Some(stored) = self.stored()?.cloned() else {
            return Ok(None);
        };
        let active_leaf = || stored.with_session_tree(|tree| Ok(tree.active_leaf_id().cloned()));
        let start = match active_leaf()? {
            Some(leaf) => leaf,
            None => {
                self.started_sessions
                    .commit(self.durable_snapshot(), |snapshot| {
                        stored.save_snapshot(snapshot, &[])
                    })?;
                active_leaf()?
                    .ok_or_else(|| anyhow::anyhow!("session start was saved without a leaf"))?
            }
        };
        Ok(Some((stored, start)))
    }

    /// Saves the coming turn at every step boundary. Call while idle, with
    /// the message as shown (`display`), as the run sends it (`model`), and
    /// who wrote it when the person did not (`origin`); the returned
    /// checkpoint settles the turn in [`Self::persist_turn`].
    pub(super) fn install_turn_checkpoint(
        &mut self,
        display: &UserInput,
        model: &UserInput,
        origin: Option<MessageOrigin>,
    ) -> anyhow::Result<TurnCheckpoint> {
        let (stored, rollback) = match self.saved_start()? {
            Some((stored, base)) => {
                let rolled_back = Box::new(stored.clone());
                (
                    Some(stored),
                    Rollback::ToNode {
                        stored: rolled_back,
                        base,
                    },
                )
            }
            None => (None, Rollback::LiveHistory),
        };
        let display = TurnDisplay::new(
            Message::User(display.blocks().into()),
            Message::User(model.blocks().into()),
            self.built.session.history().len(),
            origin,
        );
        self.install_checkpoint(stored, rollback, display)
    }

    /// Saves a turn that continues the restored history at every step
    /// boundary, as [`Self::install_turn_checkpoint`] does for a prompt.
    /// The turn adds no user message and never rolls back.
    pub(super) fn install_continuation_checkpoint(&mut self) -> anyhow::Result<TurnCheckpoint> {
        let stored = self.stored()?.cloned();
        let history = self.built.session.history();
        // An empty conversation, as one rewound to before its first turn
        // with no system prompt, still takes the results a delivery brings.
        let anchor = match last_row(&history) {
            Some((at, last)) => Anchor::Input {
                message: last.clone(),
                at,
            },
            None => Anchor::Empty { first: None },
        };
        let display = TurnDisplay::continuing(anchor);
        self.install_checkpoint(stored, Rollback::Never, display)
    }

    fn install_checkpoint(
        &mut self,
        stored: Option<StoredSession>,
        rollback: Rollback,
        display: TurnDisplay,
    ) -> anyhow::Result<TurnCheckpoint> {
        let checkpoint = TurnCheckpoint(Arc::new(CheckpointStore {
            stored,
            rollback,
            state: self.durable_state(),
            subagents: self.built.tools.subagents().cloned(),
            report: self.starter_report().cloned(),
            read_ends: ReadEnds {
                processes: self.built.tools.processes().cloned(),
                subagents: self.built.tools.subagents().cloned(),
                lost: self.lost_work().cloned(),
                triggers: self.built.tools.triggers().cloned(),
            },
            display: Mutex::new(display),
        }));
        self.built
            .session
            .set_checkpoint_store(Some(checkpoint.0.clone()))?;
        Ok(checkpoint)
    }

    /// Saves the turn's user message before its run starts, as shown and as
    /// the model reads it, under the key `prompt` names for it, if any, and
    /// returns the message as inserted.
    pub(super) fn insert_user_message(
        &mut self,
        checkpoint: &TurnCheckpoint,
        prompt: &PromptScope,
    ) -> anyhow::Result<InsertedMessage> {
        let (model, user, origin) = {
            let display = checkpoint.0.lock_display();
            let (Some(user), Anchor::Input { message, .. }) =
                (display.unsaved_user.clone(), &display.anchor)
            else {
                return Ok(InsertedMessage::Unreplayed);
            };
            (Some(message.clone()), user, display.user_origin.clone())
        };
        let key = prompt.take_user_key();
        let (inserted, []) = self.save_user_rows(UserRow::Prompt, model, user, origin, key, [])?;
        checkpoint.0.lock_display().mark_user_written();
        Ok(inserted)
    }

    /// Saves the settled turn with the display rows its step checkpoints
    /// have not written yet, recording how it ended.
    /// `assistant_text` is the reply to show when the turn's history rows
    /// could not be followed.
    pub(super) fn persist_turn(
        &mut self,
        checkpoint: &TurnCheckpoint,
        settled: SettledTurn,
        assistant_text: Option<&str>,
    ) -> anyhow::Result<()> {
        let snapshot = self.durable_snapshot();
        let Some(stored) = self.stored()?.cloned() else {
            return Ok(());
        };
        let store = &checkpoint.0;
        let mut pending =
            store.pending_rows(&store.lock_display(), snapshot.history(), SaveScope::Settle);
        if pending.followed == Followed::Lost {
            // After the marked rows, so their places stand.
            pending.rows.extend(
                assistant_text
                    .filter(|text| !text.is_empty())
                    .map(Message::assistant_text),
            );
        }
        let turn = TurnMark::settling(store.lock_display().next_save, settled);
        let marks = std::mem::take(&mut pending.marks);
        self.started_sessions.commit(snapshot, |snapshot| {
            store.read_ends.save_with_processes(turn, |turn| {
                stored.save_turn(snapshot, &pending.rows, marks, turn)
            })
        })?;
        let saved = store.lock_display().mark_written(pending);
        saved.iter().for_each(Receipt::run);
        store.read_ends.notices_saved();
        Ok(())
    }

    /// Saves a completed turn, then rolls back a refused prompt as a
    /// refusal requires. A refused turn that ran tools or took other input
    /// stays, since its effects are already real.
    pub(super) fn settle_turn(
        &mut self,
        prompt: &PromptScope,
        checkpoint: &TurnCheckpoint,
        outcome: &RunOutcome,
    ) -> anyhow::Result<()> {
        let end = match outcome.stop_reason() {
            rho_sdk::StopReason::Refusal => TurnEnd::Refused,
            rho_sdk::StopReason::MaxTokens => TurnEnd::TokenLimit,
            rho_sdk::StopReason::MaxSteps => TurnEnd::StepLimit,
            // `StopReason` is non-exhaustive; a reason a newer SDK adds
            // still answered.
            _ => TurnEnd::Completed,
        };
        let settled = prompt.settle(end);
        self.persist_turn(checkpoint, settled, Some(outcome.text()))?;
        // Not for a turn cut off: a script it interrupted loses the answers
        // its calls got.
        checkpoint.0.read_ends.conversation_saved();
        if outcome.stop_reason() != rho_sdk::StopReason::Refusal {
            return Ok(());
        }
        let history = self.built.session.history();
        let Some(start) = checkpoint.0.lock_display().prompt_only_start(&history) else {
            return Ok(());
        };
        let (stored, base) = match &checkpoint.0.rollback {
            // A continuation added no prompt to roll back.
            Rollback::Never => return Ok(()),
            Rollback::LiveHistory => {
                // Nothing is saved, so only the live session forgets it.
                self.built
                    .session
                    .replace_history(history[..start].to_vec())?;
                return Ok(());
            }
            Rollback::ToNode { stored, base } => (stored, base),
        };
        // Durable first, as tree selection does: if the leaf commit fails, the
        // live session still matches the refusal branch the file selects.
        let refused_leaf = stored.with_session_tree(|tree| Ok(tree.active_leaf_id().cloned()))?;
        stored.set_leaf(base)?;
        if let Err(error) = self
            .built
            .session
            .replace_history(history[..start].to_vec())
        {
            if let Some(leaf) = refused_leaf {
                stored.set_leaf(&leaf)?;
            }
            return Err(error.into());
        }
        // A new node on the base keeps session state that changed since the base
        // was saved, such as the selected model, without the refused rows. If
        // it fails, the file still selects the base, which matches the live
        // history; only that session state waits for the next save.
        self.started_sessions
            .commit(self.durable_snapshot(), |snapshot| {
                stored.save_snapshot(snapshot, &[])
            })
    }

    /// Saves what a failed turn already showed, such as background results
    /// delivered before the failure. The turn's own error is the one to
    /// report, so a failed save is only logged.
    pub(super) fn persist_failed_turn(
        &mut self,
        prompt: &PromptScope,
        checkpoint: &TurnCheckpoint,
        error: &anyhow::Error,
        process_config: &Config,
    ) {
        let settled = SettledTurn {
            failure: Some(self.saved_failure(error, process_config)),
            ..prompt.settle(TurnEnd::Failed)
        };
        if let Err(error) = self.persist_turn(checkpoint, settled, /*assistant_text*/ None) {
            tracing::warn!(target: "rho_coding_agent::app::session_runtime::persist", %error, "could not save failed turn");
        }
    }

    /// The session state a later load restores, as it stands now.
    pub(super) fn durable_state(&self) -> DurableState {
        DurableState {
            prompt: self.built.prompt.clone(),
            todo: self.built.tools.todo_state(),
            added_dirs: self.added_dirs.clone(),
            left_out: self.build.launch.left_out,
            host_prompt: self.build.launch.host_prompt.clone(),
            auth: self.auth.clone(),
            settings: self.settings_record(),
            started_sessions: self.started_sessions.clone(),
            continuation: self.continuation.clone(),
        }
    }

    /// The live snapshot with the session state a later load restores.
    pub(super) fn durable_snapshot(&self) -> SessionSnapshot {
        self.durable_state().decorate(self.built.session.snapshot())
    }

    /// Saves the session's state now, if it has a file, as a revision that
    /// differs from its leaf only by state a load restores, such as its
    /// settings or what it leaves out. A new session's first save writes it.
    pub fn save_state(&mut self) -> anyhow::Result<()> {
        self.save_state_with(&[])
    }

    /// Saves `row`, which the person is shown between turns, also as the
    /// first of a new session. No model reads it.
    pub fn save_row(&mut self, row: DisplayRow) -> anyhow::Result<()> {
        self.stored()?;
        self.save_state_with(&[DisplayTranscript(vec![row]).display_message()])
    }

    fn save_state_with(&mut self, shown: &[Message]) -> anyhow::Result<()> {
        self.started_sessions.refresh_initial(self);
        let Some(stored) = self.storage.file() else {
            return Ok(());
        };
        self.built.session.advance_revision()?;
        self.started_sessions
            .commit(self.durable_snapshot(), |snapshot| {
                stored.save_snapshot(snapshot, shown)
            })
    }
}

/// The session state a load restores, which every durable save adds to the
/// SDK's snapshot. [`SessionRuntime::durable_state`] takes it from a
/// runtime.
pub(super) struct DurableState {
    pub(super) prompt: ActivePrompt,
    pub(super) todo: TodoState,
    pub(super) added_dirs: AddedDirs,
    pub(super) left_out: LeftOut,
    pub(super) host_prompt: Option<crate::prompt::HostPrompt>,
    pub(super) auth: String,
    /// The session's settings, once a host kept them.
    pub(super) settings: SettingsRecord,
    /// What the sessions it starts open with, kept whether or not it keeps
    /// its settings.
    pub(super) started_sessions: SharedChoice,
    pub(super) continuation: super::persistent::Continuation,
}

impl DurableState {
    /// `snapshot` with this state in its metadata.
    pub(super) fn decorate(&self, snapshot: SessionSnapshot) -> SessionSnapshot {
        let Self {
            prompt,
            todo,
            added_dirs,
            left_out,
            host_prompt,
            auth,
            settings,
            started_sessions: _,
            continuation,
        } = self;
        let snapshot = continuation.decorate(snapshot);
        let snapshot = todo.decorate(prompt.decorate(snapshot));
        let snapshot = super::host_prompt::decorate(host_prompt.as_ref(), snapshot);
        let snapshot = super::ran_on::decorate(auth, snapshot);
        settings.decorate(super::agent::decorate_model_override(
            left_out.decorate(added_dirs.decorate(snapshot)),
            auth,
        ))
    }
}

/// One turn's SDK checkpoint store, installed by
/// [`SessionRuntime::install_turn_checkpoint`].
#[derive(Clone)]
pub(super) struct TurnCheckpoint(Arc<CheckpointStore>);

impl std::fmt::Debug for TurnCheckpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TurnCheckpoint").finish_non_exhaustive()
    }
}

impl TurnCheckpoint {
    /// The names its saves key the turn's messages with.
    pub(super) fn keys(&self) -> TurnKeys {
        self.0.lock_display().turn_keys.clone()
    }

    /// Records the row shown for a background result the run applied as
    /// `input`, so saves write it in place of the model's copy.
    pub(super) fn record_display(&self, input: &UserInput, shown: Message) {
        self.0
            .lock_display()
            .applied
            .push_back((Message::BoundaryInput(input.blocks().into()), shown));
    }

    /// Records a finished call, for a save to write what it showed that the
    /// model did not get.
    pub(super) fn record_finished(&self, finished: FinishedCall) {
        self.0.lock_display().outputs.record(finished);
    }
}

/// What a refusal of one turn rolls back to.
enum Rollback {
    /// `stored`'s node before the turn; see
    /// [`SessionRuntime::saved_start`].
    ToNode {
        stored: Box<StoredSession>,
        base: NodeId,
    },
    /// The live history before the prompt, for an ephemeral session.
    LiveHistory,
    /// Nothing: a continuation added no prompt.
    Never,
}

struct CheckpointStore {
    /// The session file, or `None` for an ephemeral session.
    stored: Option<StoredSession>,
    rollback: Rollback,
    /// The session state as the turn began. Only the host changes it, such
    /// as its settings, between turns, but for where the parts of its prompt
    /// came from: a compaction of this turn may change its agent's, which
    /// the save that settles the turn writes. The choice for the sessions
    /// it starts is shared, and may change during the turn.
    state: DurableState,
    /// The session's subagents, whose runs saves link the rows of the
    /// `agent` calls that started them to.
    subagents: Option<SubagentManager>,
    /// Where the turn makes its reports, for a session that reports to its
    /// starter. The run saves each model reply as it is complete, before
    /// anything makes the turn go on past it.
    report: Option<StarterReport>,
    /// The ends of the session's work that the saves settle.
    read_ends: ReadEnds,
    /// Never held while a save writes: the run's pump and whoever steers the
    /// turn take it on async workers. So only the turn's order keeps its
    /// saves one at a time, and two at once would write the same rows.
    display: Mutex<TurnDisplay>,
}

impl CheckpointStore {
    fn lock_display(&self) -> std::sync::MutexGuard<'_, TurnDisplay> {
        self.display
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Saves `snapshot` to the session file.
    fn save_now(&self, snapshot: SessionSnapshot) -> anyhow::Result<()> {
        if let Some(report) = &self.report {
            if let Some(last) = snapshot.history().last() {
                report.saved(last);
            }
        }
        let snapshot = self.state.decorate(snapshot);
        if let Some(stored) = &self.stored {
            let mut pending =
                self.pending_rows(&self.lock_display(), snapshot.history(), SaveScope::Step);
            let turn = self.lock_display().next_save.into();
            let marks = std::mem::take(&mut pending.marks);
            self.state.started_sessions.commit(snapshot, |snapshot| {
                self.read_ends.save_with_processes(turn, |turn| {
                    stored.save_turn(snapshot, &pending.rows, marks, turn)
                })
            })?;
            let saved = self.lock_display().mark_written(pending);
            saved.iter().for_each(Receipt::run);
            // No call runs during a save, so it has every answer.
            self.read_ends.conversation_saved();
        }
        Ok(())
    }

    /// The rows a save of `history` adds, as `display` has them, marked
    /// with their keys, with the runs the `agent` call results among them
    /// link, and with what results showed that the model did not get.
    fn pending_rows(
        &self,
        display: &TurnDisplay,
        history: &[Message],
        scope: SaveScope,
    ) -> PendingRows {
        let mut pending = display.pending_rows(history, scope);
        pending.marks.outputs = display.outputs.of(&pending.rows);
        pending.marks.subagents = linked_subagents(&pending.rows, history, self.subagents.as_ref());
        pending
    }
}

impl SessionStore for CheckpointStore {
    fn load<'a>(&'a self, id: &'a SessionId) -> SessionStoreFuture<'a, Option<SessionSnapshot>> {
        match &self.stored {
            Some(stored) => SessionStore::load(stored, id),
            None => Box::pin(async { Ok(None) }),
        }
    }

    fn save<'a>(&'a self, snapshot: SessionSnapshot) -> SessionStoreFuture<'a, ()> {
        Box::pin(async move {
            self.save_now(snapshot)
                .map_err(|error| rho_sdk::Error::Persistence {
                    message: format!("{error:#}"),
                    source: None,
                })
        })
    }
}

/// The display rows one turn has and has not written.
///
/// The turn's rows follow its [`Anchor`] in history: the model's copy of the
/// user's message, which the run pushes before its first save, then
/// everything the run appends. Display shows the user's message as sent in
/// its place, then the appended rows as they are, except that background
/// results show the rows recorded for them and a compaction's checklist
/// restatement, which is for the model alone, shows nothing.
/// A compaction can rewrite history before or during the turn. The unwritten
/// rows then follow the last written one, if it kept that; else they are lost
/// and the turn falls back to its recorded results and final reply.
#[derive(Debug)]
struct TurnDisplay {
    /// Where in the turn its next save is.
    next_save: TurnSave,
    /// The user's message as sent, until a save writes it.
    unsaved_user: Option<Message>,
    /// Who wrote the user's message, when the person did not.
    user_origin: Option<MessageOrigin>,
    /// What the turn's rows follow in history.
    anchor: Anchor,
    followed: Followed,
    /// The row of history the unwritten ones follow, once there is one; see
    /// [`last_row`].
    last: Option<Message>,
    /// Background results applied and not yet written: the model's copy
    /// and the row shown for it, in the order the run applied them.
    applied: VecDeque<(Message, Message)>,
    steered: Steers,
    /// What finished calls showed that the model did not get.
    outputs: UnsavedOutputs,
    /// What saves key the rows of model replies and steers with.
    turn_keys: TurnKeys,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Followed {
    /// History extends this turn; this many of its rows are written,
    /// with `counted` replies and steers among them.
    Tracking { written: usize, counted: Counted },
    /// History stopped extending this turn, so its reply must be shown from
    /// the run outcome instead.
    Lost,
}

/// Which save is writing the turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveScope {
    /// A step checkpoint mid-run. A background result or steer not recorded
    /// yet may still get its row, so the save stops before it.
    Step,
    /// The turn is over: write everything, including inputs that never got
    /// a recorded row.
    Settle,
}

/// What one save writes, and the display state once it lands.
struct PendingRows {
    rows: Vec<Message>,
    /// The keys of `rows` that are model replies or steers, and, once
    /// [`CheckpointStore::pending_rows`] links them, the runs of those that
    /// are `agent` call results.
    marks: DisplayMarks,
    applied_written: usize,
    /// The steers among `rows`, by their place in [`Steers`].
    steers_written: Vec<usize>,
    /// How many outputs the display held as the save took its own from
    /// them.
    outputs_recorded: usize,
    followed: Followed,
    /// The first of the turn's rows in history, once it has one, for an
    /// [`Anchor::Empty`] turn that has yet to hold to it.
    first: Option<Message>,
    /// The [`last_row`] of those the save writes, if any.
    last: Option<Message>,
}

impl TurnDisplay {
    fn new(
        user: Message,
        input: Message,
        history_start: usize,
        user_origin: Option<MessageOrigin>,
    ) -> Self {
        Self {
            next_save: TurnSave::Start,
            unsaved_user: Some(user),
            user_origin,
            last: Some(input.clone()),
            anchor: Anchor::Input {
                message: input,
                at: history_start,
            },
            followed: Followed::Tracking {
                written: 0,
                counted: Counted::default(),
            },
            applied: VecDeque::new(),
            steered: Steers::default(),
            outputs: UnsavedOutputs::default(),
            turn_keys: TurnKeys::new(),
        }
    }

    /// Rows a save of `history` must add to the display transcript.
    fn pending_rows(&self, history: &[Message], scope: SaveScope) -> PendingRows {
        let mut rows: Vec<Message> = self.unsaved_user.iter().cloned().collect();
        // The user's message, while unsaved, is the save's first row.
        let mut marks = DisplayMarks {
            origins: match (&self.unsaved_user, &self.user_origin) {
                (Some(_), Some(origin)) => vec![(0, origin.clone())],
                _ => Vec::new(),
            },
            ..DisplayMarks::default()
        };
        let mut applied = self.applied.iter().peekable();
        let mut steers_written = Vec::new();
        let Some((appended, written, mut counted)) = self.appended(history) else {
            let applied_written = match scope {
                SaveScope::Step => 0,
                SaveScope::Settle => {
                    rows.extend(applied.map(|(_, shown)| shown.clone()));
                    self.applied.len()
                }
            };
            self.add_read_steers(&mut rows, &mut marks, &mut steers_written, &[]);
            return PendingRows {
                rows,
                // History no longer shows which reply is which.
                marks,
                applied_written,
                steers_written,
                outputs_recorded: self.outputs.recorded(),
                followed: Followed::Lost,
                first: None,
                last: None,
            };
        };
        // History's first row is the turn's own once it has one.
        let first = match &self.anchor {
            Anchor::Empty { first: None } => history.first().cloned(),
            Anchor::Empty { first: Some(_) } | Anchor::Input { .. } => None,
        };
        let mut taken = 0;
        for row in appended {
            let new_steer = self.steered.unwritten(row, &steers_written);
            let steered = new_steer.map(|at| self.steered.at(at));
            if let Some((_, shown)) = applied.next_if(|(model, _)| model == row) {
                rows.push(shown.clone());
            } else if steered.is_none() && is_restatement(row) {
                // Passed over, so the rows after it are saved.
            } else if scope == SaveScope::Step
                && matches!(
                    row.semantic(),
                    SemanticMessage::User(_) | SemanticMessage::BoundaryInput(_)
                )
                && steered.is_none()
            {
                // Its display row may not be recorded yet; a later save
                // writes it.
                break;
            } else {
                let shown = steered.map(|steered| &steered.shown);
                if let Some(origin) = steered.and_then(|steered| steered.origin.clone()) {
                    marks.origins.push((rows.len(), origin));
                }
                let key = match (shown, is_reply(row)) {
                    (Some(_), _) => {
                        counted.steers += 1;
                        steers_written.extend(new_steer);
                        let kept = new_steer.and_then(|at| self.steered.at(at).kept.as_ref());
                        Some(match kept {
                            Some(kept) => kept.key.clone(),
                            None => self.turn_keys.steer(counted.steers),
                        })
                    }
                    (None, true) => {
                        counted.replies += 1;
                        Some(self.turn_keys.reply(counted.replies))
                    }
                    (None, false) => None,
                };
                marks.keys.extend(key.map(|key| (rows.len(), key)));
                rows.push(shown.unwrap_or(row).clone());
            }
            taken += 1;
        }
        let later = &appended[taken..];
        self.add_read_steers(&mut rows, &mut marks, &mut steers_written, later);
        PendingRows {
            rows,
            marks,
            applied_written: self.applied.len() - applied.len(),
            steers_written,
            outputs_recorded: self.outputs.recorded(),
            followed: Followed::Tracking {
                written: written + taken,
                counted,
            },
            first,
            last: last_row(&appended[..taken]).map(|(_, row)| row.clone()),
        }
    }

    /// A turn that continues history from `anchor`: there is no user
    /// message to write, and the rows the run appends after it are the
    /// turn's.
    fn continuing(anchor: Anchor) -> Self {
        Self {
            next_save: TurnSave::Start,
            unsaved_user: None,
            user_origin: None,
            last: match &anchor {
                Anchor::Input { message, .. } => Some(message.clone()),
                Anchor::Empty { .. } => None,
            },
            anchor,
            followed: Followed::Tracking {
                written: 0,
                counted: Counted::default(),
            },
            applied: VecDeque::new(),
            steered: Steers::default(),
            outputs: UnsavedOutputs::default(),
            turn_keys: TurnKeys::new(),
        }
    }

    /// Records that the user's message was saved ahead of the turn's rows.
    fn mark_user_written(&mut self) {
        self.next_save = TurnSave::Step;
        self.unsaved_user = None;
    }

    /// Records that a save wrote `pending`'s rows. Returns the receipts of
    /// the kept steers among them.
    #[must_use]
    fn mark_written(&mut self, pending: PendingRows) -> Vec<Receipt> {
        self.next_save = TurnSave::Step;
        self.unsaved_user = None;
        self.outputs
            .mark_written(&pending.rows, pending.outputs_recorded);
        self.applied.drain(..pending.applied_written);
        self.followed = pending.followed;
        if let (Anchor::Empty { first }, Some(row)) = (&mut self.anchor, pending.first) {
            *first = Some(row);
        }
        self.last = pending.last.or_else(|| self.last.take());
        self.steered.mark_written(&pending.steers_written)
    }

    /// Where this turn's input sits in `history` when everything after it is
    /// model replies without tool calls; `None` once the turn ran tools, took
    /// steering or background input, or was compacted.
    fn prompt_only_start(&self, history: &[Message]) -> Option<usize> {
        // An empty anchor has no input row to roll back to.
        let Anchor::Input { message, at: start } = &self.anchor else {
            return None;
        };
        let start = *start;
        if history.get(start) != Some(message) {
            return None;
        }
        history[start + 1..]
            .iter()
            .all(|row| {
                row.completed_assistant_content().is_some_and(|content| {
                    !content
                        .iter()
                        .any(|block| matches!(block, ContentBlock::ToolCall(_)))
                })
            })
            .then_some(start)
    }

    /// The turn's rows that no save has written, how many
    /// before them were, and the replies and steers among those. `None` once
    /// history no longer extends this turn.
    fn appended<'h>(&self, history: &'h [Message]) -> Option<(&'h [Message], usize, Counted)> {
        let Followed::Tracking { written, counted } = self.followed else {
            return None;
        };
        let expected = self.anchor.rows_start(history).map(|start| start + written);
        let start = match &self.last {
            None => expected?,
            Some(last) => expected
                .filter(|start| {
                    let before = history.get(..*start).and_then(last_row);
                    before.is_some_and(|(_, row)| row == last)
                })
                .or_else(|| Some(history.iter().rposition(|row| row == last)? + 1))
                .or(expected)?,
        };
        Some((history.get(start..)?, written, counted))
    }
}

/// Model replies and steers among a turn's rows, which [`TurnKeys`]
/// numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counted {
    replies: u32,
    steers: u32,
}

/// Whether `row` is a model reply: what one step of the run answered, whole
/// or as it streamed before the run ended. A host's batch of calls
/// (`Message::Assistant`) is none.
fn is_reply(row: &Message) -> bool {
    matches!(
        row,
        Message::EnrichedAssistant(_) | Message::AbortedAssistant(_)
    )
}

#[path = "persist_steers.rs"]
mod steers;
pub use steers::KeptSteer;
use steers::Steers;

#[cfg(test)]
#[path = "persist_tests.rs"]
mod tests;
