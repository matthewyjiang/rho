//! Selection identity and action policy for an open picker.
//!
//! Feature modules construct a picker through [`super::UiPicker`] named
//! constructors. Matching on [`PickerAction`] stays in `crate::tui::picker_actions`.

use super::{PickerItem, UiPicker};

/// What confirming the highlighted row should do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) enum PickerAction {
    SelectModel,
    SelectInternalAgentModel,
    LoginGroup,
    LoginProvider,
    LoginFlow(Box<crate::tui::login_flow::LoginFlowTarget>),
    LogoutProvider,
    InsertSkillCommand,
    Extensions(Box<crate::tui::extensions::Page>),
    /// Prompt history search; confirming recalls the prompt into the composer.
    RecallPrompt,
    ViewAgent,
    /// A page of `/mcp`, with the servers it shows, which background
    /// refreshes replace.
    Mcp(Box<crate::tui::mcp_marks::McpPage>),
    SelectTreeNode,
    CopyOutput,
    SelectRewindCheckpoint,
    ConfirmRewindCheckpoint,
    Config,
    SelectTheme,
    EditAgent,
    Workflow,
    AttachAgent,
    /// Read-only `/diff` viewer. Distinct from `Dismiss` so selection changes
    /// can load the highlighted file's patch.
    ViewDiff,
    Dismiss,
}

/// How typed filter text selects and orders picker rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum PickerFilterMode {
    /// Case-insensitive regex over every visible row field; keeps row order.
    Regex,
    /// Subsequence match ranked by score.
    Fuzzy,
    /// Case-insensitive substring of the label or a search term; keeps row order.
    Literal,
}

/// Whether a picker commit runs idle or during a model turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum PickerTurn {
    Idle,
    DuringTurn,
}

/// Config row to re-select after a child picker closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum ConfigParentRow {
    ConversationModel,
    Theme,
}

/// What confirming a row does while a model turn is running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum DuringTurnSelect {
    Apply,
    CloseOnly,
    Unavailable(&'static str),
}

impl PickerAction {
    /// How typed filter text matches rows unless the picker overrides it.
    pub(in crate::tui) fn filter_mode(&self) -> PickerFilterMode {
        match self {
            PickerAction::SelectModel
            | PickerAction::SelectInternalAgentModel
            | PickerAction::SelectTheme => PickerFilterMode::Fuzzy,
            // Prompts are prose and code: `vec.push(` must search, not fail
            // as a regex, and recency order must survive filtering.
            PickerAction::RecallPrompt => PickerFilterMode::Literal,
            PickerAction::LoginGroup
            | PickerAction::LoginProvider
            | PickerAction::LoginFlow(_)
            | PickerAction::LogoutProvider
            | PickerAction::InsertSkillCommand
            | PickerAction::ViewAgent
            | PickerAction::Mcp(_)
            | PickerAction::Extensions(_)
            | PickerAction::SelectTreeNode
            | PickerAction::CopyOutput
            | PickerAction::SelectRewindCheckpoint
            | PickerAction::ConfirmRewindCheckpoint
            | PickerAction::Config
            | PickerAction::EditAgent
            | PickerAction::Workflow
            | PickerAction::AttachAgent
            | PickerAction::ViewDiff
            | PickerAction::Dismiss => PickerFilterMode::Regex,
        }
    }

    pub(in crate::tui) fn default_confirm_verb(&self) -> &'static str {
        match self {
            PickerAction::Config => "change",
            PickerAction::Dismiss
            | PickerAction::Mcp(_)
            | PickerAction::ViewAgent
            | PickerAction::ViewDiff => "close",
            PickerAction::CopyOutput => "copy",
            PickerAction::SelectModel
            | PickerAction::SelectInternalAgentModel
            | PickerAction::SelectTheme
            | PickerAction::LoginGroup
            | PickerAction::LoginProvider
            | PickerAction::LoginFlow(_)
            | PickerAction::LogoutProvider
            | PickerAction::InsertSkillCommand
            | PickerAction::RecallPrompt
            | PickerAction::SelectTreeNode
            | PickerAction::SelectRewindCheckpoint
            | PickerAction::ConfirmRewindCheckpoint
            | PickerAction::EditAgent
            | PickerAction::Workflow
            | PickerAction::Extensions(_)
            | PickerAction::AttachAgent => "select",
        }
    }

    pub(in crate::tui) fn is_model_list(&self) -> bool {
        matches!(
            self,
            PickerAction::SelectModel | PickerAction::SelectInternalAgentModel
        )
    }

    pub(in crate::tui) fn keeps_composer_open(&self, turn: PickerTurn) -> bool {
        match turn {
            PickerTurn::Idle => matches!(
                self,
                PickerAction::Config
                    | PickerAction::LoginGroup
                    | PickerAction::LoginProvider
                    | PickerAction::ViewAgent
                    | PickerAction::EditAgent
                    | PickerAction::SelectRewindCheckpoint
                    | PickerAction::ConfirmRewindCheckpoint
                    | PickerAction::Workflow
                    | PickerAction::Mcp(_)
                    | PickerAction::Extensions(_)
            ),
            PickerTurn::DuringTurn => {
                matches!(
                    self,
                    PickerAction::Config | PickerAction::Mcp(_) | PickerAction::Extensions(_)
                )
            }
        }
    }

    pub(in crate::tui) fn during_turn_select(&self) -> DuringTurnSelect {
        match self {
            PickerAction::InsertSkillCommand
            | PickerAction::RecallPrompt
            | PickerAction::CopyOutput
            | PickerAction::AttachAgent
            | PickerAction::Config
            | PickerAction::Mcp(_)
            | PickerAction::Extensions(_)
            | PickerAction::SelectModel
            | PickerAction::SelectTheme => DuringTurnSelect::Apply,
            PickerAction::Dismiss | PickerAction::ViewAgent | PickerAction::ViewDiff => {
                DuringTurnSelect::CloseOnly
            }
            PickerAction::SelectInternalAgentModel | PickerAction::EditAgent => {
                DuringTurnSelect::Unavailable(
                    "agent editing is unavailable while a model turn is running",
                )
            }
            PickerAction::SelectTreeNode
            | PickerAction::SelectRewindCheckpoint
            | PickerAction::ConfirmRewindCheckpoint
            | PickerAction::Workflow => DuringTurnSelect::Unavailable(
                "workflows and rewinding are unavailable while a model turn is running",
            ),
            PickerAction::LoginGroup
            | PickerAction::LoginProvider
            | PickerAction::LoginFlow(_)
            | PickerAction::LogoutProvider => DuringTurnSelect::Unavailable(
                "that picker action is unavailable while a model turn is running",
            ),
        }
    }

    pub(in crate::tui) fn config_parent_row(&self) -> Option<ConfigParentRow> {
        match self {
            PickerAction::SelectModel => Some(ConfigParentRow::ConversationModel),
            PickerAction::SelectTheme => Some(ConfigParentRow::Theme),
            PickerAction::LogoutProvider
            | PickerAction::SelectInternalAgentModel
            | PickerAction::LoginGroup
            | PickerAction::LoginProvider
            | PickerAction::LoginFlow(_)
            | PickerAction::InsertSkillCommand
            | PickerAction::RecallPrompt
            | PickerAction::ViewAgent
            | PickerAction::Mcp(_)
            | PickerAction::Extensions(_)
            | PickerAction::SelectTreeNode
            | PickerAction::CopyOutput
            | PickerAction::SelectRewindCheckpoint
            | PickerAction::ConfirmRewindCheckpoint
            | PickerAction::Config
            | PickerAction::EditAgent
            | PickerAction::Workflow
            | PickerAction::AttachAgent
            | PickerAction::ViewDiff
            | PickerAction::Dismiss => None,
        }
    }
}

/// The pickers whose action carries what its feature needs.
impl UiPicker {
    pub(in crate::tui) fn login_flow(
        title: impl Into<String>,
        items: Vec<PickerItem>,
        target: crate::tui::login_flow::LoginFlowTarget,
    ) -> Self {
        Self::new(title, items, PickerAction::LoginFlow(Box::new(target)))
    }

    pub(in crate::tui) fn extensions(
        title: impl Into<String>,
        items: Vec<PickerItem>,
        page: crate::tui::extensions::Page,
    ) -> Self {
        Self::new(title, items, PickerAction::Extensions(Box::new(page)))
    }

    pub(in crate::tui) fn extension_page(&self) -> Option<&crate::tui::extensions::Page> {
        match &self.action {
            PickerAction::Extensions(page) => Some(page),
            _ => None,
        }
    }

    pub(in crate::tui) fn mcp(
        title: impl Into<String>,
        items: Vec<PickerItem>,
        page: crate::tui::mcp_marks::McpPage,
    ) -> Self {
        Self::new(title, items, PickerAction::Mcp(Box::new(page)))
    }

    /// The page of `/mcp` this picker shows, if it is one.
    pub(in crate::tui) fn mcp_page(&self) -> Option<&crate::tui::mcp_marks::McpPage> {
        match &self.action {
            PickerAction::Mcp(page) => Some(page),
            _ => None,
        }
    }
}
