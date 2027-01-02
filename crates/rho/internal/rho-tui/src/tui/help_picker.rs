use rho_sessions::keybindings::{EditingMode, Keybindings};

use super::{
    picker::{OverlayChrome, OverlayShape},
    window::{Resize, Side},
    App, ComposerMode, PickerBadge, PickerBadgeTone, PickerItem, PickerLayout, UiPicker,
};

pub(super) fn help_picker(keybindings: &Keybindings) -> UiPicker {
    let items = help_items(keybindings);
    UiPicker::dismiss("Keyboard shortcuts", items)
        .with_layout(PickerLayout::Overlay)
        // Room for a key and its name.
        .with_overlay_shape(OverlayShape::Viewer)
        .with_overlay_chrome(OverlayChrome {
            nav_label: " KEYS".into(),
            detail_label: Some(" DETAILS".into()),
            nav_keys_hint: "↑↓ keys".into(),
        })
        .with_confirm_verb("close")
}

fn help_items(keybindings: &Keybindings) -> Vec<PickerItem> {
    let search_history = keybindings.search_prompt_history.chrome_label();
    let search_transcript = keybindings.search_transcript.chrome_label();
    let editor = keybindings.open_editor.chrome_label();
    let jump = keybindings.jump_to_bottom.chrome_label();
    let toggle_tools = keybindings.toggle_tool_output.chrome_label();
    let cycle_streaming = keybindings.cycle_streaming_mode.chrome_label();
    let newline = keybindings.insert_newline.chrome_label();
    let queue_prompt = keybindings.queue_prompt.chrome_label();
    let paste_image = keybindings.paste_image.chrome_label();
    let edit_pending = keybindings.edit_pending_input.chrome_label();
    let manage_pending = keybindings.manage_pending_input.chrome_label();
    let cycle_pinned = keybindings.cycle_pinned_model.chrome_label();
    let cycle_pinned_back = keybindings.cycle_pinned_model_back.chrome_label();
    let undo = keybindings.undo.chrome_label();
    let redo = keybindings.redo.chrome_label();

    let mut items = vec![
        entry(
            "/",
            "Show commands",
            "Type / at the start of the composer to open the command palette. Keep typing to filter, tab to complete, and enter to run.",
        ),
        entry(
            "@",
            "Reference file",
            "Type @ to open workspace file path autocomplete. Keep typing to fuzzy-search, then tab or enter to insert an @path reference.",
        ),
        entry(
            "$",
            "Use skill",
            "Type $ to open skill autocomplete. Tab or Enter inserts the skill; sending the prompt loads it.",
        ),
        entry(
            "!",
            "Run shell",
            "Prefix a command with ! to run it in the configured inline shell. Output is shown in the transcript and included in model context. Press tab to complete a workspace path.",
        ),
        entry(
            "!!",
            "Run local shell",
            "Prefix a command with !! to run it locally without adding the output to model context. The composer uses a distinct label for this mode.",
        ),
        entry(
            "Enter",
            "Send, run, steer",
            "Send the composer contents. While a model turn is running, enter queues a steering message for after the current assistant turn. In pickers, enter confirms the selection.",
        ),
        entry(
            "Esc",
            "Cancel or close",
            "Press twice within two seconds to stop a running turn. Press once to cancel an inline shell command, leave shell mode, or close a palette or picker.",
        ),
        entry(
            "Shift+Tab",
            "Cycle reasoning",
            "Move through the configured reasoning levels for the active model and save the selection.",
        ),
        entry(
            cycle_pinned.clone(),
            "Next pinned model",
            format!(
                "Switch to the next pinned model. {cycle_pinned_back} goes backward, where the terminal reports it. Does nothing when no models are pinned. In a model picker, {cycle_pinned} pins or unpins the highlighted model."
            ),
        ),
        entry(
            "Ctrl+C",
            "Clear composer",
            "Clear the message box on the first press. While idle, press again to quit Rho.",
        ),
        entry(
            newline,
            "New line",
            format!(
                "Insert a newline in the composer without sending. Shift+Enter also inserts a newline. While idle, {queue_prompt} inserts a newline too."
            ),
        ),
        entry(
            "Shift+Enter",
            "New line",
            "Insert a newline in the composer without sending.",
        ),
        entry(
            queue_prompt.clone(),
            "Queue/newline",
            format!(
                "While idle, insert a newline. While a model turn is running, queue the composer contents as a message for a turn of its own. {} always works too, for terminals that reserve {queue_prompt} (Windows Terminal, Windows Alacritty, WezTerm).",
                Keybindings::queue_prompt_fallback().chrome_label()
            ),
        ),
        entry(
            paste_image,
            "Paste image",
            "Paste a clipboard image as an attachment when a supported host helper is available. alt+v is also accepted as a fallback.",
        ),
        entry(
            search_history,
            "Search history",
            "Search previous prompts, newest first. Type to filter, then Enter recalls the prompt into the composer; Down returns to your draft.",
        ),
        entry(
            search_transcript,
            "Find in transcript",
            "Search the rendered transcript, highlighting matches as you type. Up/Down move between matches and scroll to each one. Enter keeps the current position; Esc returns to where you started.",
        ),
        entry(
            editor,
            "External editor",
            "Open the composer contents in VISUAL, falling back to EDITOR when VISUAL is unset or empty. Warns with EDITOR is not set when neither is configured. Rho restores its screen when the editor exits.",
        ),
        entry(
            jump,
            "Jump to bottom",
            "Jump the transcript viewport back to the live bottom and resume following new output. Also available from the on-screen jump control when scrolled up.",
        ),
    ];
    items.extend(
        [
            (
                &keybindings.jump_to_top,
                "Jump to top",
                "Go to the start of the session.",
            ),
            (
                &keybindings.previous_message,
                "Prior message",
                "Go to the message you sent before the one at the top of the screen.",
            ),
            (
                &keybindings.next_message,
                "Next message",
                "Go to the next message you sent. After the last one, go to the end.",
            ),
            (
                &keybindings.select_card,
                "Select card",
                "Move the keyboard to the tool cards and code blocks. Up/Down go to another one, Enter opens or closes it, c copies all of it, and Esc returns to the message box.",
            ),
        ]
        .into_iter()
        .filter_map(|(binding, label, help)| {
            Some(entry(binding.as_ref()?.chrome_label(), label, help))
        }),
    );
    items.extend([
        entry(
            toggle_tools.clone(),
            "Toggle tools",
            format!(
                "Expand or collapse the latest tool output block when output is truncated. In a model picker, {toggle_tools} switches the list between all models and pinned models."
            ),
        ),
        entry(
            "Alt+U",
            "Use surface",
            "Go to the next part that needs you, then the latest surface. Tab, Shift+Tab, and the arrow keys move between its controls. Enter or Space presses a button, toggles a choice, or edits a field. Left/Right move a slider or switch tabs. Esc returns to the composer.",
        ),
        entry(
            cycle_streaming,
            "Cycle streaming",
            "Cycle live → paragraph → off → live text display for this TUI, including during a turn; set the saved default in /config → Display → Output streaming. Switching reveals held text. Only assistant and reasoning text display changes, not generation or tools.",
        ),
        entry(
            edit_pending,
            "Edit queued",
            "Take a steering or queued message back into the composer: the latest, or the first of those that wait for your next message.",
        ),
        entry(
            manage_pending,
            "Manage queue",
            "Move to the list of steering and queued messages to edit or remove one.",
        ),
        entry(
            undo,
            "Undo edit",
            format!(
                "Undo the last composer edit. Typing undoes a word at a time, and a run of Backspace or Delete undoes together. {redo} redoes."
            ),
        ),
        entry(
            redo,
            "Redo edit",
            "Redo the last undone composer edit, on terminals that report the chord. A new edit clears the redo history.",
        ),
        entry(
            "Up/Down",
            "History or nav",
            "In the composer, re-enter previous prompts. In pickers and palettes, move the selection.",
        ),
        entry(
            "PgUp/PgDn",
            "Scroll view",
            "Scroll the transcript viewport. In overlay pickers, page through the focused nav or detail pane.",
        ),
        entry(
            "mouse wheel",
            "Scroll view",
            "Scroll the transcript viewport with the mouse wheel.",
        ),
        entry(
            "click + drag",
            "Copy text",
            "Left-click and drag across transcript or /info text to select it. Releasing copies the selection to the clipboard.",
        ),
        entry(
            "right-click",
            "Paste text",
            "Paste clipboard text into the composer.",
        ),
    ]);
    if keybindings.editing_mode == EditingMode::Vim {
        items.push(entry(
            "Esc",
            "Vim normal mode",
            "Leave insert mode. Normal mode moves with h j k l, w b e, 0 ^ $, f t, gg G; edits with x, d c y plus a motion or iw/aw, dd cc yy, p P, r; and returns to insert with i a I A o O. u undoes. Enter still sends. In normal mode, press Esc twice to stop a running turn.",
        ));
    }
    for side in Side::BOTH {
        let Some(toggle) = side.toggle(keybindings) else {
            continue;
        };
        let side_name = match side {
            Side::Left => "left",
            Side::Right => "right",
        };
        items.push(entry(
            toggle.chrome_label(),
            side.toggle_title(),
            format!(
                "Open the {side_name} panel on the tab you used last. Press again to close it. In a panel, ? shows its keys."
            ),
        ));
    }
    let resize: Vec<_> = Resize::bindings(keybindings)
        .map(|(key, _)| key.chrome_label())
        .collect();
    if !resize.is_empty() {
        items.push(entry(
            resize.join("/"),
            "Resize panel",
            "Make the focused panel narrower or wider.",
        ));
    }
    if let Some(cycle_permission) = &keybindings.cycle_permission_mode {
        items.push(entry(
            cycle_permission.chrome_label(),
            "Permission mode",
            "Cycle Plan → Supervised → Allow edits → Auto → Bypass → Plan until Rho exits. Skip Auto without a configured classifier. During a turn, queue the change for the next turn; repeated presses advance the queued mode. Does not save config.",
        ));
    }
    if let Some(reset) = &keybindings.reset_conversation {
        items.push(entry(
            reset.chrome_label(),
            "New session",
            "Start a new session, like /new. A running turn goes on in the session you leave.",
        ));
    }
    items
}

fn entry(keys: impl Into<String>, summary: &str, detail: impl Into<String>) -> PickerItem {
    let keys = keys.into();
    PickerItem {
        detail: Some(super::picker::PickerDetail::Text(detail.into())),
        badge: Some(PickerBadge {
            text: summary.into(),
            tone: PickerBadgeTone::Selected,
        }),
        ..PickerItem::new(keys.clone(), keys)
    }
}

impl App {
    pub(super) fn execute_help_command(&mut self) -> anyhow::Result<()> {
        self.input_ui.set_composer(ComposerMode::Picker(help_picker(
            &self.info.runtime.keybindings,
        )));
        self.set_status("keyboard shortcuts");
        Ok(())
    }
}

#[cfg(test)]
#[path = "help_picker_tests.rs"]
mod tests;
