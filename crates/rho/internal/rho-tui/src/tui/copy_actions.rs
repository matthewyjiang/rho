//! Read-only output selection from the displayed conversation, including unsaved text.

use super::{
    bot_talk::Speaker, picker::OverlayChrome, App, ComposerMode, Entry, PickerItem, PickerLayout,
    UiPicker,
};

impl App {
    pub(super) fn execute_copy_command(&mut self) -> anyhow::Result<()> {
        if self.has_earlier_history() {
            self.info
                .session
                .daemon
                .load_history(super::daemon_session::Load::Copy);
            return Ok(());
        }
        let mut items: Vec<PickerItem> = Vec::new();
        let mut prompt = None;
        let mut turn = 0;
        let mut previous_output: Option<usize> = None;
        let only_messages = self.info.runtime.shows_only_messages();
        for entry in self.chat.entries() {
            let output = match entry {
                Entry::Assistant(assistant) if !only_messages => &assistant.text,
                Entry::Said(said) if said.by == Speaker::Bot => &said.text,
                Entry::Said(said) if said.by == Speaker::Unsent && only_messages => &said.text,
                _ => "",
            };
            match entry {
                Entry::User(text) => {
                    turn += 1;
                    prompt = Some(format!(
                        "{turn}. {}",
                        text.split_whitespace().collect::<Vec<_>>().join(" ")
                    ));
                    previous_output = None;
                }
                _ if !output.trim().is_empty() => {
                    if let Some(index) = previous_output {
                        items[index].label = items[index].label.replacen("└─", "├─", 1);
                    }
                    let preview = output.trim().lines().next().unwrap_or_default();
                    previous_output = Some(items.len());
                    items.push(PickerItem {
                        section: prompt.clone(),
                        detail: Some(output.to_owned().into()),
                        allow_filter_completion: false,
                        // Snapshot the payload as the value so incoming stream updates cannot
                        // change which text Enter copies while the picker is open.
                        ..PickerItem::new(format!("└─ {preview}"), output.to_owned())
                    });
                }
                Entry::Assistant(_)
                | Entry::Said(_)
                | Entry::Reasoning(_)
                | Entry::Tool(_)
                | Entry::Surface(_)
                | Entry::Reaction(_)
                | Entry::Notice(_)
                | Entry::Alert(_)
                | Entry::Changelog(_)
                | Entry::Error(_) => {}
            }
        }
        if items.is_empty() {
            self.set_status("no assistant message to copy");
            return Ok(());
        }
        let selected = items.len() - 1;
        let mut picker = UiPicker::copy_output("Copy output", items)
            .with_layout(PickerLayout::Overlay)
            .with_overlay_chrome(OverlayChrome {
                nav_label: " TREE".into(),
                detail_label: Some(" OUTPUT".into()),
                nav_keys_hint: "↑↓ outputs".into(),
            });
        picker.selected = selected;
        self.input_ui.set_composer(ComposerMode::Picker(picker));
        self.set_status("select output to copy");
        Ok(())
    }
}
