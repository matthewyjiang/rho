use std::path::Path;

use anyhow::Context as _;
use rho_protocol::{
    RewindAction, RewindConversation, RewindFile, SessionRewindPreviewResponse, TreeNodeId,
};

use crate::tui::{daemon_requests::REWIND_FAILED, DefaultTerminal};

use rho_other_agents::subagent::unix_now_secs;
use rho_sessions::{
    commands::CommandInvocation,
    presentation::label::plural,
    session::{
        tree::NodeId,
        workspace_checkpoint::{WorkspaceCheckpointStore, WorkspaceCheckpointSummary},
    },
};

use super::{
    daemon_events::{Moved, PreviewAsked},
    picker::{DetailBlock, DetailField, DetailSheet, DetailTone, OverlayChrome},
    App, ComposerMode, Entry, PickerBadge, PickerBadgeTone, PickerItem, PickerLayout, UiPicker,
};

/// What a rewind confirmation's one row holds as its value: the checkpoint,
/// and the conversation's node its preview was planned at, which the
/// rewind is held to.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct RewindConfirmation {
    pub(super) checkpoint: TreeNodeId,
    pub(super) tip: TreeNodeId,
}

impl RewindConfirmation {
    pub(super) fn value(&self) -> String {
        format!("{} {}", self.checkpoint, self.tip)
    }

    /// Node ids are generated without spaces, so the tip is after the last.
    pub(super) fn parse(value: &str) -> anyhow::Result<Self> {
        let (checkpoint, tip) = value
            .rsplit_once(' ')
            .context("the rewind confirmation names no tip")?;
        Ok(Self {
            checkpoint: TreeNodeId::new(checkpoint),
            tip: TreeNodeId::new(tip),
        })
    }
}

/// A turn of the conversation's current branch that `/rewind` can undo.
struct RewindTurn {
    checkpoint: WorkspaceCheckpointSummary,
    prompt: String,
}

impl Moved {
    fn why(self) -> &'static str {
        match self {
            Self::Session => "the session moved on",
            Self::Conversation => "the conversation moved on since the rewind preview",
        }
    }
}

impl App {
    /// The rewind confirmation on screen, if one is, whatever its filter
    /// hides.
    pub(super) fn open_rewind_confirmation(&self) -> Option<RewindConfirmation> {
        match self.input_ui.composer() {
            ComposerMode::Picker(picker) if picker.is_confirm_rewind() => picker
                .items
                .first()
                .and_then(|item| RewindConfirmation::parse(&item.value).ok()),
            _ => None,
        }
    }

    /// Previews the rewind confirmation on screen again once the session
    /// came to rest, so it never confirms a preview from before a turn that
    /// since ended, or a conversation a reattach replayed moved.
    pub(super) fn refresh_rewind_confirmation(&mut self) {
        if let Some(open) = self.open_rewind_confirmation() {
            self.preview_rewind_again(open.checkpoint, Moved::Session);
        }
    }

    /// Whether a preview of `checkpoint`, asked for as `asked` says, may
    /// open its confirmation: over an empty composer, or a rewind
    /// confirmation it replaces, any for a checkpoint just picked, else only
    /// that checkpoint's; never over a draft, where the next Enter would
    /// confirm a rewind unseen, nor over another picker.
    fn can_show_rewind_preview(&self, checkpoint: &TreeNodeId, asked: PreviewAsked) -> bool {
        match (self.open_rewind_confirmation(), asked) {
            (Some(_), PreviewAsked::Picked) => true,
            (Some(open), PreviewAsked::Again(_)) => open.checkpoint == *checkpoint,
            (None, _) => {
                matches!(self.input_ui.composer(), ComposerMode::Input)
                    && self.input_ui.text().is_empty()
                    && self.input_ui.attachments().is_empty()
            }
        }
    }

    /// Asks the daemon to preview the rewind of `checkpoint` again, as
    /// `moved` says why, closing the confirmation on screen meanwhile so
    /// its stale plan cannot be confirmed. Only where the answer may open
    /// (see [`Self::can_show_rewind_preview`]); elsewhere it says to run
    /// `/rewind` again, as it does during a turn, whose end moves the
    /// session once more.
    pub(super) fn preview_rewind_again(&mut self, checkpoint: TreeNodeId, moved: Moved) {
        let why = moved.why();
        if !self.can_show_rewind_preview(&checkpoint, PreviewAsked::Again(moved)) {
            self.set_status(format!("{why}; run /rewind again"));
            return;
        }
        self.input_ui.set_composer(ComposerMode::Input);
        if self.daemon_turn_runs() {
            self.set_status(format!("{why}; run /rewind again"));
            return;
        }
        match self
            .info
            .session
            .daemon
            .preview_rewind(checkpoint, PreviewAsked::Again(moved))
        {
            Ok(()) => self.set_status(format!("{why}; previewing the rewind again")),
            Err(error) => self.set_status(format!(
                "{why}; the rewind can no longer be previewed: {error:#}"
            )),
        }
    }

    /// The followed session's checkpoint store, or `None` when it has saved
    /// nothing or keeps no checkpoints.
    fn checkpoint_store(&self) -> anyhow::Result<Option<WorkspaceCheckpointStore>> {
        match self.current_session_id() {
            Some(id) => rho_sessions::session::Session::workspace_checkpoint_store_by_id(
                &self.info.runtime.cwd,
                &id,
            ),
            None => Ok(None),
        }
    }

    /// The turns `/rewind` can undo, oldest first. A rewind undoes turns of
    /// the conversation's current branch, so only those are listed.
    ///
    /// The daemon holds the session open; its checkpoints and tree are read
    /// from the files both share.
    fn rewind_turns(&self) -> anyhow::Result<Vec<RewindTurn>> {
        let (Some(id), Some(store)) = (self.current_session_id(), self.checkpoint_store()?) else {
            return Ok(Vec::new());
        };
        let tree = rho_sessions::session::Session::tree_by_id(&self.info.runtime.cwd, &id)?;
        let path = tree.active_path_ids()?;
        Ok(store
            .list()?
            .into_iter()
            .filter(|checkpoint| path.contains(&checkpoint.node_id))
            .map(|checkpoint| RewindTurn {
                // A turn's checkpoint names the node the turn ended on,
                // which later saves, such as a settings change, may follow.
                prompt: tree
                    .turn_prompt(&checkpoint.node_id)
                    .unwrap_or_else(|| "turn".into()),
                checkpoint,
            })
            .collect())
    }

    /// The prompt of the turn `checkpoint` was taken of, or for a turn rho
    /// started itself, of the turn before it. `None` when that has no text
    /// or the session's file cannot be read, as a preview stands without it.
    fn turn_prompt(&self, checkpoint: &TreeNodeId) -> Option<String> {
        let id = self.current_session_id()?;
        let node = NodeId::from_string(checkpoint.as_str()).ok()?;
        rho_sessions::session::Session::tree_by_id(&self.info.runtime.cwd, &id)
            .ok()?
            .turn_prompt(&node)
    }

    pub(super) fn execute_rewind_command(
        &mut self,
        invocation: CommandInvocation,
    ) -> anyhow::Result<()> {
        if self.info.session.no_save {
            self.set_status("workspace rewind unavailable with --no-save");
            return Ok(());
        }
        let turns = self.rewind_turns()?;
        // The session takes the setting when it opens, so one opened after
        // a change may have checkpoints the configured setting would not
        // expect: the setting only explains an empty list. A config that
        // cannot be read explains nothing.
        if turns.is_empty()
            && self
                .info
                .services
                .config_repository
                .load_unsettled()
                .is_ok_and(|config| !config.workspace_rewind)
        {
            self.set_status(
                "workspace rewind is off; set behavior.workspace_rewind = true and start a new session",
            );
            return Ok(());
        }
        if turns.is_empty() {
            self.set_status("no turns to rewind on this branch");
            return Ok(());
        }
        if !invocation.args.is_empty() {
            let matching = turns
                .iter()
                .map(|turn| turn.checkpoint.node_id.as_str())
                .filter(|id| id.starts_with(&invocation.args))
                .collect::<Vec<_>>();
            anyhow::ensure!(
                matching.len() == 1,
                "turn '{}' must match exactly one workspace checkpoint",
                invocation.args
            );
            return self.submit_rewind_preview(matching[0]);
        }

        let now = unix_now_secs();
        let items = turns
            .into_iter()
            .rev()
            .map(|turn| rewind_item(turn, now))
            .collect();
        let picker = UiPicker::rewind_checkpoint("Workspace rewind", items)
            .with_layout(PickerLayout::Overlay)
            .with_overlay_chrome(OverlayChrome {
                nav_label: " TURNS".into(),
                detail_label: Some("DETAILS".into()),
                nav_keys_hint: "↑↓ turns".into(),
            })
            .with_confirm_verb("preview");
        self.input_ui.set_composer(ComposerMode::Picker(picker));
        self.set_status("select a turn");
        Ok(())
    }

    /// Asks the daemon to preview the rewind of the picked checkpoint
    /// `value`. It goes behind the changes this TUI queued before it, such
    /// as a `!` command's context, so it plans against the conversation
    /// those left, which the rewind is then held to; read from the session's
    /// file instead, it could miss a row the daemon had yet to save.
    pub(super) fn submit_rewind_preview(&mut self, value: &str) -> anyhow::Result<()> {
        self.input_ui.set_composer(ComposerMode::Input);
        self.info
            .session
            .daemon
            .preview_rewind(TreeNodeId::new(value), PreviewAsked::Picked)?;
        self.set_status("previewing workspace rewind");
        Ok(())
    }

    /// Opens the confirmation of the daemon's `answer` to a preview of
    /// `checkpoint`, where it may open (see
    /// [`Self::can_show_rewind_preview`]), or says why it did not.
    pub(super) fn show_rewind_preview(
        &mut self,
        checkpoint: TreeNodeId,
        asked: PreviewAsked,
        answer: Result<Box<SessionRewindPreviewResponse>, String>,
    ) {
        let preview = match (answer, asked) {
            (Ok(preview), _) => preview,
            (Err(error), PreviewAsked::Picked) => {
                self.insert_entry(&Entry::Error(format!(
                    "could not preview the workspace rewind: {error}"
                )));
                return;
            }
            (Err(error), PreviewAsked::Again(moved)) => {
                // Asking again closed it, but an answer to an earlier ask
                // may have opened it since.
                if self
                    .open_rewind_confirmation()
                    .is_some_and(|open| open.checkpoint == checkpoint)
                {
                    self.input_ui.set_composer(ComposerMode::Input);
                }
                self.set_status(format!(
                    "{}; the rewind can no longer be previewed: {error}",
                    moved.why()
                ));
                return;
            }
        };
        if !self.can_show_rewind_preview(&checkpoint, asked) {
            self.set_status(match asked {
                PreviewAsked::Picked => {
                    "the rewind preview arrived while the composer was in use; run /rewind again"
                        .into()
                }
                PreviewAsked::Again(moved) => format!("{}; run /rewind again", moved.why()),
            });
            return;
        }
        let root = self.info.runtime.cwd.clone();
        let prompt = self.turn_prompt(&checkpoint);
        let detail = rewind_preview_detail(prompt, &preview, &root);
        let blocked = !matches!(preview.conversation, RewindConversation::Moves { .. });
        let confirmation = RewindConfirmation {
            checkpoint,
            tip: preview.tip,
        };
        let item = PickerItem {
            detail: Some(detail.into()),
            badge: blocked.then_some(PickerBadge {
                text: "partial".into(),
                tone: PickerBadgeTone::Warning,
            }),
            ..PickerItem::new("Rewind".into(), confirmation.value())
        };
        let picker = UiPicker::confirm_rewind("Confirm workspace rewind", vec![item])
            .with_layout(PickerLayout::Overlay)
            .with_overlay_chrome(OverlayChrome {
                nav_label: " CONFIRM".into(),
                detail_label: Some("DETAILS".into()),
                // One row: nothing to move between.
                nav_keys_hint: String::new(),
            })
            .with_confirm_verb("rewind");
        self.input_ui.set_composer(ComposerMode::Picker(picker));
        self.set_status(match asked {
            PreviewAsked::Picked => "confirm workspace rewind".into(),
            PreviewAsked::Again(moved) => format!("{}; review the rewind again", moved.why()),
        });
    }

    /// The daemon restores the files, says what became of each, and has
    /// every client replay the conversation it returned to.
    pub(super) async fn submit_rewind_confirmation(
        &mut self,
        value: &str,
        _terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let RewindConfirmation { checkpoint, tip } = RewindConfirmation::parse(value)?;
        self.input_ui.set_composer(ComposerMode::Input);
        if let Err(error) = self.info.session.daemon.rewind(checkpoint, tip) {
            self.insert_entry(&Entry::Error(format!("{REWIND_FAILED}: {error}")));
        }
        Ok(())
    }
}

/// How long before `now` the unix second `at` was: `3 min ago`.
fn age(at: u64, now: u64) -> String {
    let past = usize::try_from(now.saturating_sub(at)).unwrap_or(usize::MAX);
    match past {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", past / 60),
        3600..86_400 => format!("{} ago", plural(past / 3600, "hour")),
        _ => format!("{} ago", plural(past / 86_400, "day")),
    }
}

/// `turn`'s row in the list of turns to rewind.
fn rewind_item(turn: RewindTurn, now: u64) -> PickerItem {
    let RewindTurn { checkpoint, prompt } = turn;
    let mut blocks = vec![DetailBlock::Muted(format!(
        "{} · {}",
        age(checkpoint.finalized_at, now),
        plural(checkpoint.file_count, "file")
    ))];
    // Above the prompt, which may be long.
    blocks.extend(not_undone(
        checkpoint
            .limitations
            .iter()
            .map(|effect| effect.source.clone())
            .collect(),
    ));
    blocks.push(DetailBlock::Paragraph(prompt.clone()));
    PickerItem {
        detail: Some(DetailSheet { blocks }.into()),
        badge: (!checkpoint.limitations.is_empty()).then_some(PickerBadge {
            text: "limited".into(),
            tone: PickerBadgeTone::Warning,
        }),
        // `/rewind` takes the turn id too.
        search_terms: vec![checkpoint.node_id.to_string()],
        ..PickerItem::new(prompt, checkpoint.node_id.to_string())
    }
}

/// The confirmation's detail: what the daemon's `preview` of rewinding the
/// turn that asked `prompt` would do, with paths shown relative to
/// `workspace`.
fn rewind_preview_detail(
    prompt: Option<String>,
    preview: &SessionRewindPreviewResponse,
    workspace: &Path,
) -> DetailSheet {
    let mut blocks = Vec::new();
    blocks.extend(prompt.map(|text| DetailBlock::Title { text, tag: None }));
    // Files it leaves are not undone, nor any turn while the conversation stays.
    let changed = preview
        .files
        .iter()
        .filter(|file| {
            matches!(
                file.action,
                RewindAction::Restore | RewindAction::Recreate | RewindAction::Delete
            )
        })
        .count();
    let files = plural(changed, "file");
    let uncaptured = usize::try_from(preview.uncaptured_turns).unwrap_or(usize::MAX);
    blocks.push(DetailBlock::Muted(match preview.conversation {
        RewindConversation::Moves { .. } => format!(
            "undoes {} · {files}",
            plural(preview.turns.len().saturating_add(uncaptured), "turn")
        ),
        _ => format!("undoes {files}"),
    }));
    blocks.push(DetailBlock::Paragraph(
        match preview.conversation {
            RewindConversation::Moves { .. } => "Conversation returns to before this turn",
            RewindConversation::Stays => "Conversation stays where it is",
            _ => "Unknown where the conversation goes",
        }
        .into(),
    ));
    blocks.push(DetailBlock::Fields(
        preview
            .files
            .iter()
            .map(|file| file_field(file, workspace))
            .collect(),
    ));
    let mut left: Vec<_> = preview
        .untracked
        .iter()
        .map(|effect| effect.tool.clone())
        .collect();
    if uncaptured > 0 {
        left.push(format!(
            "file changes of {}",
            plural(uncaptured, "later turn")
        ));
    }
    blocks.extend(not_undone(left));
    DetailSheet { blocks }
}

/// What a rewind would do to `file`.
fn file_field(file: &RewindFile, workspace: &Path) -> DetailField {
    let path = rho_tools::compact_display_path(workspace, &file.path.to_string_lossy());
    let field = |action, tone| DetailField::new(action, path, tone);
    match file.action {
        RewindAction::Restore => field("restore", DetailTone::Normal),
        RewindAction::Recreate => field("recreate", DetailTone::Normal),
        RewindAction::Delete => field("delete", DetailTone::Normal),
        RewindAction::Conflict => {
            field("keep", DetailTone::Warning).with_note("changed outside these turns")
        }
        RewindAction::Unsupported => {
            field("keep", DetailTone::Warning).with_note(match file.over_budget {
                Some(budget) => format!(
                    "too large to restore: {} bytes, limit {}",
                    budget.asked, budget.limit
                ),
                None => "can't be restored".into(),
            })
        }
        RewindAction::Unchanged => field("skip", DetailTone::Muted).with_note("nothing to undo"),
        _ => field("unknown", DetailTone::Warning),
    }
}

/// The line naming what a rewind leaves as it is, when anything.
fn not_undone(left: Vec<String>) -> Option<DetailBlock> {
    (!left.is_empty()).then(|| {
        DetailBlock::Fields(vec![DetailField::new(
            "Not undone",
            left.join(", "),
            DetailTone::Warning,
        )])
    })
}

#[cfg(test)]
#[path = "rewind_actions_tests.rs"]
mod tests;
