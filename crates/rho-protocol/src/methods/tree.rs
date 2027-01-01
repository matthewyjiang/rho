//! A session's conversation tree and workspace checkpoints, for a frontend
//! to offer [`super::SessionChange::SelectNode`] and [`SESSION_REWIND`],
//! whose ids only the session's files hold.
//!
//! [`SESSION_TREE`] lists the tree as rho's `/tree` does, one row for each
//! prompt, with the workspace checkpoints of the turns each row started, and
//! [`SESSION_REWIND_PREVIEW`] says what rewinding a checkpoint would do to
//! the files as they are now.

use std::{fmt, path::PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{is_zero, CompactionCounts, MessageId, SessionId};

/// List a session's conversation tree, and the workspace checkpoint of each
/// turn. A daemon that predates it answers
/// [`crate::ErrorCode::MethodNotFound`].
///
/// A session the daemon has not loaded is read from its saved file, whoever
/// has it open, without loading it or changing anything: every row's
/// [`SessionTreeRow::checkpoints`] is left out, as only a loaded session
/// rewinds. Attach to it, then ask again. A file that does not read is
/// [`crate::ErrorCode::SessionOpenFailed`]. A daemon before rho 3.32
/// answers [`crate::ErrorCode::SessionNotLoaded`] for every unloaded
/// session.
///
/// A session that an agent on another runtime than rho's runs has no such
/// tree, loaded or not, and is [`crate::ErrorCode::EngineUnsupported`]; an
/// unloaded one on a runtime the daemon does not know, or a run whose
/// record is gone, is `SessionOpenFailed`, as attaching to it is.
///
/// While a turn runs, or another job writes the session, the answer is the
/// tree as last saved, without waiting for the turn: every row's
/// [`SessionTreeRow::checkpoints`] is left out, as nothing rewinds then, and
/// [`SessionTreeResponse::current`] is the row the turn is saving to, whose
/// id changes as the turn saves. The turn's prompt is in it once the
/// daemon sent the prompt's [`super::SessionEvent::UserMessage`], unless it
/// ran a command that saves no prompt, such as `/compact`. Ask again once
/// the turn ends. A daemon that predates this answers
/// [`crate::ErrorCode::SessionBusy`] instead.
pub const SESSION_TREE: &str = "rho/session/tree";

/// Say what [`SESSION_REWIND`] of a checkpoint would do to the files as
/// they are now, writing nothing. An unloaded session is
/// [`crate::ErrorCode::SessionNotLoaded`], and one with a turn under way
/// [`crate::ErrorCode::SessionBusy`]. It is refused too as the rewind would
/// be: a checkpoint the session does not have, one off
/// the conversation's current branch, a session in plan mode, or one with
/// nothing saved is [`crate::ErrorCode::InvalidParams`]. A daemon that
/// predates it answers [`crate::ErrorCode::MethodNotFound`].
pub const SESSION_REWIND_PREVIEW: &str = "rho/session/rewind/preview";

/// Rewind a loaded session's workspace as a [`SESSION_REWIND_PREVIEW`]
/// showed: put back the files the turn of checkpoint `checkpoint` and every
/// later turn on the conversation's current branch changed, as one plan,
/// where they still hold what the last of those turns left, and, when every
/// one went back, continue the conversation from before that turn, as
/// [`super::SessionChange::SelectNode`] does. The answer says what became
/// of each file and of the conversation; every attached client also gets
/// it as a [`super::SessionEvent::Notice`], and, when the conversation
/// moved, is detached as [`super::DetachReason::Lagged`] first.
///
/// It is held to `tip`, the preview's [`SessionRewindPreviewResponse::tip`]:
/// once the conversation moved on, as when a turn ended, a node was
/// selected, or a change saved a row, it is
/// [`crate::ErrorCode::ConversationMoved`] and changes nothing, whatever
/// became of the checkpoint; preview again. A turn under way, waiting for
/// input included, runs first, as for [`super::SESSION_CONFIGURE`]. A
/// checkpoint the session does not have, one off the current branch, a
/// session in plan mode, or one with nothing saved is
/// [`crate::ErrorCode::InvalidParams`], and an unloaded session
/// [`crate::ErrorCode::SessionNotLoaded`]. A daemon that predates it
/// answers [`crate::ErrorCode::MethodNotFound`].
pub const SESSION_REWIND: &str = "rho/session/rewind";

/// One node of a session's saved tree: what [`SESSION_REWIND`] takes, and
/// [`super::SessionChange::SelectNode`] and
/// [`super::SessionChange::RewindWorkspace`] take as a string until the
/// next major (see [`super::SessionChange::SelectNode`]).
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct TreeNodeId(String);

impl TreeNodeId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TreeNodeId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Params of [`SESSION_TREE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionTreeParams {
    pub session: SessionId,
    /// Ask for a page of whole prompts instead of the summary tree. Older
    /// daemons ignore this and return prompts without [`TreePrompt::source`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_text: Option<TreeTextPage>,
}

impl SessionTreeParams {
    /// The whole tree with short prompts.
    pub fn new(session: SessionId) -> Self {
        Self {
            session,
            full_text: None,
        }
    }

    /// Read full prompts, starting with [`TreeTextPage::first`].
    pub fn with_full_text(mut self, page: TreeTextPage) -> Self {
        self.full_text = Some(page);
        self
    }
}

/// The page of full prompts [`SessionTreeParams::with_full_text`] requests.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct TreeTextPage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<TreeTextCursor>,
}

impl TreeTextPage {
    pub fn first() -> Self {
        Self::default()
    }

    /// Resume with the cursor from [`SessionTreeResponse::next`].
    pub fn from_cursor(cursor: TreeTextCursor) -> Self {
        Self {
            cursor: Some(cursor),
        }
    }
}

/// Where to continue a full-text tree read. Copy the previous page's
/// [`SessionTreeResponse::next`] unchanged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct TreeTextCursor {
    /// The first row of the following page.
    pub row: TreeNodeId,
    /// UTF-8 bytes of its prompt already sent. When nonzero, append that
    /// row's text to the preceding page's last row instead of adding a row.
    pub offset: u64,
}

impl TreeTextCursor {
    pub fn new(row: TreeNodeId, offset: u64) -> Self {
        Self { row, offset }
    }
}

/// Result of [`SESSION_TREE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionTreeResponse {
    /// Depth first: each row before the rows that follow it, and rows that
    /// follow the same one oldest first. Empty for a session that has saved
    /// nothing.
    pub rows: Vec<SessionTreeRow>,
    /// The row the conversation continues from; absent for a session that
    /// has saved nothing. While a turn runs, the row it last saved to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<TreeNodeId>,
    /// Another page follows. `current` names the same place in the whole
    /// tree on every page, not necessarily a row on this page. Each read
    /// sees the latest save: restart on [`crate::ErrorCode::ConversationMoved`]
    /// (the cursor row is gone), a changed `current` or a tree change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<TreeTextCursor>,
}

impl SessionTreeResponse {
    /// A tree with no further page.
    pub fn new(rows: Vec<SessionTreeRow>, current: Option<TreeNodeId>) -> Self {
        Self {
            rows,
            current,
            next: None,
        }
    }
}

/// One row of a session's tree: a prompt and all its turn saved, a
/// compaction, or where the session started.
///
/// A turn may save several nodes, one for each step, and a save that shows
/// no new message, such as a settings change, joins the row before it while
/// nothing branches between them. The row is named after its last node, the
/// conversation as it then stood, so selecting it continues after that
/// turn's reply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionTreeRow {
    pub id: TreeNodeId,
    /// The row this one follows; absent for a root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<TreeNodeId>,
    /// When the row's last node was saved, in Unix milliseconds, to the
    /// second; absent when its time does not read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_at: Option<u64>,
    pub content: TreeRowContent,
    /// The workspace checkpoints of the turns that started on this row,
    /// oldest first, which [`super::SessionChange::RewindWorkspace`]
    /// rewinds: a prompt's turn, then any turn that carried it on without
    /// a prompt of its own, such as one delivering background results.
    /// Empty when they took none, or only ones too old to rewind, and on
    /// every row of a tree answered while a turn runs or while the session
    /// is not loaded ([`SESSION_TREE`]): ask again once it ended, or loaded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checkpoints: Vec<TurnCheckpoint>,
}

impl SessionTreeRow {
    /// Builds it from each of its fields.
    pub fn new(
        id: TreeNodeId,
        parent: Option<TreeNodeId>,
        saved_at: Option<u64>,
        content: TreeRowContent,
        checkpoints: Vec<TurnCheckpoint>,
    ) -> Self {
        Self {
            id,
            parent,
            saved_at,
            content,
            checkpoints,
        }
    }
}

/// What a [`SessionTreeRow`] holds, tagged by `kind`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum TreeRowContent {
    /// The session as it was before its first prompt.
    SessionStart,
    /// A prompt and the turn it started.
    Turn(TreeTurn),
    /// A compaction of the conversation.
    Compaction(CompactionCounts),
    /// A handoff: a compaction that moved the session onto another model
    /// or runtime ([`super::CompactionTrigger::Handoff`]), with its counts
    /// and what it moved between. A daemon that predates it sends none.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): give TreeRowContent::Compaction an optional handoff and remove TreeRowContent::Handoff.
    ///
    /// `Compaction` is a newtype of [`CompactionCounts`], whose fields sit
    /// flat in the row, so giving it a handoff is a major change; until
    /// then a handoff's row is this variant, its counts flat in the row as
    /// a compaction's are.
    Handoff {
        #[serde(flatten)]
        counts: CompactionCounts,
        handoff: super::ContextHandoff,
    },
    /// A row a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// A [`TreeRowContent::Turn`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct TreeTurn {
    /// The prompt that started the turn; absent for a turn saved without
    /// one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<TreePrompt>,
    /// How the turn ended, or the last turn that carried it on; absent
    /// while it has not, and for turns saved before rho recorded it. A turn
    /// that compacted part way ends on the compaction's row, and still
    /// tells its end here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<TreeTurnEnd>,
}

impl TreeTurn {
    /// Builds it from each of its fields.
    pub fn new(prompt: Option<TreePrompt>, end: Option<TreeTurnEnd>) -> Self {
        Self { prompt, end }
    }
}

/// The prompt of a [`TreeTurn`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct TreePrompt {
    /// The id the prompt's [`super::SessionEvent::UserMessage`] carries,
    /// live and replayed alike, so a client finds it in its transcript.
    pub message: MessageId,
    /// The prompt's text, cut to its first 200 characters with a trailing
    /// `…` when longer; empty for a prompt with no text, such as an image
    /// alone. Of one from Discord, what its asker wrote. With
    /// [`SessionTreeParams::with_full_text`], the entire text, split only
    /// for a prompt too large for a message (see [`TreeTextCursor`]).
    pub text: String,
    /// Who wrote it, as the saved conversation records. Absent on older
    /// daemons: do not infer a source from the text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<TreePromptSource>,
}

impl TreePrompt {
    /// A prompt without a recorded source.
    pub fn new(message: MessageId, text: String) -> Self {
        Self {
            message,
            text,
            source: None,
        }
    }

    pub fn with_source(mut self, source: TreePromptSource) -> Self {
        self.source = Some(source);
        self
    }
}

/// Who wrote a tree prompt, without copying the message's origin or any
/// surrounding conversation into the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TreePromptSource {
    /// A person, including on Discord, or an unmarked prompt not recognized as Rho’s.
    Person,
    /// Another session or a Discord bot sent it.
    Agent,
    /// Rho wrote it, such as a restart notice.
    Automatic,
    /// A source this version does not recognize.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// How a [`TreeTurn`] ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TreeTurnEnd {
    Completed,
    Cancelled,
    Failed,
    /// An end a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// The workspace checkpoint a turn took: the files its native file tools
/// changed, captured before their first change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct TurnCheckpoint {
    /// What [`super::SessionChange::RewindWorkspace`] and
    /// [`SESSION_REWIND_PREVIEW`] take: the node the turn ended on. It may
    /// be an earlier node of the row than [`SessionTreeRow::id`], or, for a
    /// turn that compacted part way, a node of the compaction's row.
    pub id: TreeNodeId,
    /// How many files it captured.
    pub files: u32,
    /// The tools the turn ran whose effects it did not capture, each once.
    pub untracked: Vec<UntrackedEffect>,
}

impl TurnCheckpoint {
    /// Builds it from each of its fields.
    pub fn new(id: TreeNodeId, files: u32, untracked: Vec<UntrackedEffect>) -> Self {
        Self {
            id,
            files,
            untracked,
        }
    }
}

/// A tool a turn ran whose effects its checkpoint does not capture, so a
/// rewind does not undo them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct UntrackedEffect {
    pub kind: UntrackedEffectKind,
    /// The tool's name, such as `bash`; not what it ran.
    pub tool: String,
}

impl UntrackedEffect {
    /// Builds it from each of its fields.
    pub fn new(kind: UntrackedEffectKind, tool: String) -> Self {
        Self { kind, tool }
    }
}

/// What kind of effect an [`UntrackedEffect`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum UntrackedEffectKind {
    /// Shell commands.
    Shell,
    /// Another tool that changes things, such as a process or a subagent.
    Tool,
    /// A kind a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`SESSION_REWIND_PREVIEW`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionRewindPreviewParams {
    pub session: SessionId,
    /// A [`TurnCheckpoint::id`].
    pub checkpoint: TreeNodeId,
}

impl SessionRewindPreviewParams {
    /// Builds it from each of its fields.
    pub fn new(session: SessionId, checkpoint: TreeNodeId) -> Self {
        Self {
            session,
            checkpoint,
        }
    }
}

/// Result of [`SESSION_REWIND_PREVIEW`]: what the rewind would do were it
/// sent now. The daemon plans it again when it rewinds, and checks each
/// file again before it writes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionRewindPreviewResponse {
    /// The checkpoints the rewind would undo, oldest first: the one asked
    /// about, then every later one on the conversation's current branch, as
    /// they are now. A turn that ends after the preview is refused by
    /// [`SESSION_REWIND`], held to [`Self::tip`], and undone too by
    /// [`super::SessionChange::RewindWorkspace`], which takes the turns
    /// again when it runs.
    pub turns: Vec<TreeNodeId>,
    /// The conversation's current node, which the plan was made against:
    /// what [`SESSION_REWIND`] takes as `tip`, so the rewind undoes only
    /// what this preview shows.
    pub tip: TreeNodeId,
    /// How many later turns on the branch took no checkpoint, as when
    /// capture paused at the session's checkpoint budget: what they wrote
    /// stays, though the conversation moves back past them. Left out when
    /// none.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub uncaptured_turns: u32,
    /// Each file those turns' checkpoints captured, in path order, once.
    pub files: Vec<RewindFile>,
    /// What those turns ran that the rewind would not undo.
    pub untracked: Vec<UntrackedEffect>,
    pub conversation: RewindConversation,
}

impl SessionRewindPreviewResponse {
    /// Builds it from each of its fields.
    pub fn new(
        turns: Vec<TreeNodeId>,
        tip: TreeNodeId,
        uncaptured_turns: u32,
        files: Vec<RewindFile>,
        untracked: Vec<UntrackedEffect>,
        conversation: RewindConversation,
    ) -> Self {
        Self {
            turns,
            tip,
            uncaptured_turns,
            files,
            untracked,
            conversation,
        }
    }
}

/// A file a rewind would put back, or leave.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RewindFile {
    /// The file's absolute path on the daemon's machine.
    pub path: PathBuf,
    pub action: RewindAction,
    /// Present when the file was larger than the checkpoint's per-file
    /// capture budget, so it was not captured and the rewind leaves it
    /// ([`RewindAction::Unsupported`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub over_budget: Option<CaptureBudget>,
}

impl RewindFile {
    /// Builds it from each of its fields.
    pub fn new(path: PathBuf, action: RewindAction, over_budget: Option<CaptureBudget>) -> Self {
        Self {
            path,
            action,
            over_budget,
        }
    }
}

/// The per-file capture budget a file exceeded: `limit` bytes, and the
/// `asked` bytes the file held.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct CaptureBudget {
    pub asked: u64,
    pub limit: u64,
}

impl CaptureBudget {
    /// Builds it from each of its fields.
    pub fn new(asked: u64, limit: u64) -> Self {
        Self { asked, limit }
    }
}

/// What a rewind would do to a [`RewindFile`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RewindAction {
    /// Put back what it held before the first rewound turn changed it.
    Restore,
    /// Make it again, as the turns deleted it.
    Recreate,
    /// Delete it, as the turns created it.
    Delete,
    /// Leave it: it changed since the last turn that changed it, or between
    /// two of the rewound turns, outside them.
    Conflict,
    /// Leave it: the checkpoint could not capture it, such as a symlink or
    /// a file over the capture budget.
    Unsupported,
    /// Leave it: it already holds what it held before the turns.
    Unchanged,
    /// An action a newer daemon sends that this crate does not know;
    /// daemons never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Where a rewind would leave the conversation, tagged by `kind`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum RewindConversation {
    /// Every file would go back, so the conversation would continue from
    /// before the first rewound turn, in row `to`: the row before that
    /// turn's row, or,
    /// for a checkpoint of a turn that carried a row on without a prompt,
    /// that row, part way along it.
    Moves { to: TreeNodeId },
    /// Some file would stay as it is ([`RewindAction::Conflict`] or
    /// [`RewindAction::Unsupported`]), so the conversation would stay where
    /// it is, though the other files go back.
    Stays,
    /// An outcome a newer daemon sends that this crate does not know;
    /// daemons never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`SESSION_REWIND`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionRewindParams {
    pub session: SessionId,
    /// A [`TurnCheckpoint::id`], as the preview was asked about.
    pub checkpoint: TreeNodeId,
    /// The preview's [`SessionRewindPreviewResponse::tip`].
    pub tip: TreeNodeId,
}

impl SessionRewindParams {
    /// Builds it from each of its fields.
    pub fn new(session: SessionId, checkpoint: TreeNodeId, tip: TreeNodeId) -> Self {
        Self {
            session,
            checkpoint,
            tip,
        }
    }
}

/// Result of [`SESSION_REWIND`]: what became of the files the rewound turns
/// changed, and of the conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionRewindResponse {
    /// The checkpoints it undid, oldest first, as the preview listed them.
    pub turns: Vec<TreeNodeId>,
    /// Each file those turns' checkpoints captured, in path order, once.
    pub files: Vec<RewoundFile>,
    /// What those turns ran that the rewind did not undo.
    pub untracked: Vec<UntrackedEffect>,
    /// How many later turns on the branch took no checkpoint: what they
    /// wrote stayed. Left out when none.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub uncaptured_turns: u32,
    pub conversation: RewoundConversation,
}

impl SessionRewindResponse {
    /// Builds it from each of its fields.
    pub fn new(
        turns: Vec<TreeNodeId>,
        files: Vec<RewoundFile>,
        untracked: Vec<UntrackedEffect>,
        uncaptured_turns: u32,
        conversation: RewoundConversation,
    ) -> Self {
        Self {
            turns,
            files,
            untracked,
            uncaptured_turns,
            conversation,
        }
    }
}

/// A file a rewind put back, or left.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RewoundFile {
    /// The file's absolute path on the daemon's machine.
    pub path: PathBuf,
    /// What the rewind found when it came to the file, checked again before
    /// its write, so `conflict` where the preview may have said otherwise.
    pub action: RewindAction,
    pub result: RewoundFileResult,
}

impl RewoundFile {
    /// Builds it from each of its fields.
    pub fn new(path: PathBuf, action: RewindAction, result: RewoundFileResult) -> Self {
        Self {
            path,
            action,
            result,
        }
    }
}

/// What became of a [`RewoundFile`], tagged by `kind`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum RewoundFileResult {
    /// Its action was carried out: restored, recreated, or deleted.
    Written,
    /// It was left as it is, as its action, `conflict` among them, says.
    Left,
    /// Writing it failed; `error` says why. It may hold what it held.
    Failed { error: String },
    /// A result a newer daemon sends that this crate does not know;
    /// daemons never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Where a rewind left the conversation, tagged by `kind`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum RewoundConversation {
    /// Every file went back, so the conversation continues from before the
    /// first rewound turn, in row `to`, as
    /// [`RewindConversation::Moves`] said; its clients were detached and
    /// replay it.
    Moved { to: TreeNodeId },
    /// Some file was left or failed to be written, so the conversation
    /// stayed where it was, though the other files went back.
    Stayed,
    /// Every file went back, but the conversation could not be moved;
    /// `error` says why. It stayed where it was.
    MoveFailed { error: String },
    /// An outcome a newer daemon sends that this crate does not know;
    /// daemons never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[cfg(test)]
#[path = "tree_tests.rs"]
mod tests;
