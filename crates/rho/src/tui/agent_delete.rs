//! Delete a user-defined agent from the `/agents` picker.
//!
//! Delete on an editable agent (`~/.rho/agents` or a trusted project
//! `.agents/agents`) asks for confirmation, then removes the definition file.
//! Shared, built-in, workflow, and internal agents are refused.

use super::{
    App, ComposerMode, Entry, InlineChoice, InlineChoiceOption, InlineChoicePending, UiPicker,
};
use rho_sessions::agent::UserAgentFile;

impl App {
    /// Handles Delete in the `/agents` picker.
    pub(super) fn prompt_delete_selected_agent(&mut self) -> anyhow::Result<()> {
        let Some(id) = self.selected_view_agent_id() else {
            return Ok(());
        };
        if super::agent_picker::is_skipped_file(&id) {
            self.set_status("skipped files cannot be deleted here");
            return Ok(());
        }
        let Some(catalog) = self.load_agents_or_report() else {
            return Ok(());
        };
        let Ok(target) = UserAgentFile::find(&catalog, &id) else {
            self.set_status("only your agents can be deleted");
            return Ok(());
        };
        let choice = InlineChoice::new(
            format!("Delete agent {id}?"),
            format!(
                "Removes {}. This cannot be undone.",
                rho_other_agents::paths::display(&target.path)
            ),
            vec![
                InlineChoiceOption::available(
                    "delete",
                    'd',
                    "Delete",
                    "Permanently remove this agent definition",
                ),
                InlineChoiceOption::available(
                    "cancel",
                    'c',
                    "Cancel",
                    "Keep the agent and return to the picker",
                )
                .with_alternate_shortcut('n'),
            ],
        )?;
        self.open_choice_over_picker(
            choice,
            InlineChoicePending::DeleteAgent(target),
            "confirm delete agent",
        )
    }

    /// Answers an agent delete confirmation. Any value but `delete` returns
    /// to the agents picker unchanged.
    pub(super) fn submit_delete_agent_choice(
        &mut self,
        value: &str,
        target: UserAgentFile,
        parent: Option<Box<UiPicker>>,
    ) {
        if value != "delete" {
            self.restore_agent_delete_parent(parent);
            return;
        }
        let cursor = parent.as_deref().map(UiPicker::cursor);
        // Re-authorized: the directory may have changed behind the prompt.
        let removed = target.delete(
            &self.info.runtime.cwd,
            rho_other_agents::paths::home_dir().as_deref(),
            /*unchanged*/ |_| true,
        );
        if let Err(error) = removed {
            self.insert_entry(&Entry::Error(format!(
                "could not delete agent {}: {error}",
                target.id
            )));
            self.restore_agent_delete_parent(parent);
            self.set_status("agent delete failed");
            return;
        }
        self.insert_entry(&Entry::Notice(format!(
            "deleted agent {}: {}",
            target.id,
            rho_other_agents::paths::display(&target.path)
        )));
        // Deleting an override may reveal another definition, so the picker
        // comes from the effective catalog.
        let Some(mut picker) = self.agents_picker_after_change() else {
            return;
        };
        if let Some(cursor) = cursor {
            picker.restore_cursor(&cursor);
        }
        let still_listed = picker.items.iter().any(|item| item.value == target.id);
        self.input_ui.set_composer(ComposerMode::Picker(picker));
        self.set_status(if still_listed {
            format!(
                "deleted agent {}; another definition now applies",
                target.id
            )
        } else {
            format!("deleted agent {}", target.id)
        });
    }

    /// Returns to the agents picker after a cancelled or failed delete.
    pub(super) fn restore_agent_delete_parent(&mut self, parent: Option<Box<UiPicker>>) {
        if !self.restore_choice_parent(parent) {
            self.input_ui.set_composer(ComposerMode::Input);
        }
    }

    fn selected_view_agent_id(&self) -> Option<String> {
        match self.input_ui.composer() {
            ComposerMode::Picker(picker) if picker.is_view_agent() => {
                picker.selected_item().map(|item| item.value.clone())
            }
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "agent_delete_tests.rs"]
mod tests;
