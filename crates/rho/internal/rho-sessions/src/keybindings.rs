use std::{fmt, str::FromStr};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Configurable keyboard shortcuts used by the main TUI composer.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Keybindings {
    /// How plain keys edit the main composer. Vim mode adds a normal mode.
    /// Set from the `tui` client's `editing_mode` setting; `[keybindings]`
    /// in `tui.toml` holds only chords.
    #[serde(skip)]
    pub editing_mode: EditingMode,
    /// Starts a new session like `/new`. Unbound by default: a single chord
    /// that drops the conversation is too easy to hit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_conversation: Option<KeyBinding>,
    /// Opens a searchable picker over prompt history, like a shell's Ctrl+R.
    pub search_prompt_history: KeyBinding,
    /// Opens incremental find over the rendered transcript.
    pub search_transcript: KeyBinding,
    pub open_editor: KeyBinding,
    pub jump_to_bottom: KeyBinding,
    /// Shows the start of the session. This and the three below are unbound
    /// when omitted and another binding already has their default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jump_to_top: Option<KeyBinding>,
    /// Shows the message sent before the one at the top of the screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_message: Option<KeyBinding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_message: Option<KeyBinding>,
    /// Moves the keyboard to the transcript's tool cards and code blocks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub select_card: Option<KeyBinding>,
    pub toggle_tool_output: KeyBinding,
    /// Cycles cosmetic text streaming while idle or during a turn.
    pub cycle_streaming_mode: KeyBinding,
    /// Opens the right panel on its last tab, goes to it, or from inside
    /// closes it. Unbound when omitted and the
    /// Alt+J default is already taken by another binding, so existing
    /// configs keep loading.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub toggle_right_panel: Option<KeyBinding>,
    /// Cycles permission modes until Rho exits, queueing during a turn.
    /// Unbound when omitted and the Alt+M default is already taken by
    /// another binding, so existing configs keep loading.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cycle_permission_mode: Option<KeyBinding>,
    /// The same for the left panel. Unbound when
    /// omitted and the Ctrl+T default is already taken by another binding,
    /// so existing configs keep loading.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub toggle_left_panel: Option<KeyBinding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub narrow_panel: Option<KeyBinding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub widen_panel: Option<KeyBinding>,
    pub insert_newline: KeyBinding,
    /// Queues the composer contents as a follow-up while a turn is running.
    /// Ctrl+Enter is always accepted as a fallback because Windows Terminal,
    /// Windows Alacritty, and WezTerm bind Alt+Enter to fullscreen by default.
    pub queue_prompt: KeyBinding,
    pub paste_image: KeyBinding,
    pub edit_pending_input: KeyBinding,
    pub manage_pending_input: KeyBinding,
    /// Also pins/unpins the highlighted row while a model picker is open.
    pub cycle_pinned_model: KeyBinding,
    /// Needs a terminal that reports ctrl+shift (kitty keyboard protocol).
    pub cycle_pinned_model_back: KeyBinding,
    /// Reverts the newest composer edit.
    pub undo: KeyBinding,
    /// Reapplies the newest undone composer edit. The ctrl+shift default
    /// needs a terminal that reports it (kitty keyboard protocol).
    pub redo: KeyBinding,
}

/// Composer editing model, chosen with the `tui` client's `editing_mode`.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EditingMode {
    /// Keys type text; editing keys and chords act directly.
    #[default]
    Default,
    /// Vim-style modal editing: insert mode types, normal mode runs
    /// motions and operators.
    Vim,
}

impl Default for Keybindings {
    fn default() -> Self {
        Self {
            editing_mode: EditingMode::Default,
            reset_conversation: None,
            search_prompt_history: KeyBinding::control('r'),
            search_transcript: KeyBinding::control('f'),
            open_editor: KeyBinding::control('g'),
            jump_to_bottom: KeyBinding::control_code(KeyCode::End),
            jump_to_top: Some(KeyBinding::control_code(KeyCode::Home)),
            previous_message: Some(KeyBinding::alt(KeyCode::PageUp)),
            next_message: Some(KeyBinding::alt(KeyCode::PageDown)),
            select_card: Some(KeyBinding::alt(KeyCode::Char('o'))),
            toggle_tool_output: KeyBinding::control('o'),
            cycle_streaming_mode: KeyBinding::alt(KeyCode::Char('s')),
            toggle_right_panel: Some(KeyBinding::alt(KeyCode::Char('j'))),
            cycle_permission_mode: Some(KeyBinding::alt(KeyCode::Char('m'))),
            toggle_left_panel: Some(KeyBinding::control('t')),
            narrow_panel: Some(KeyBinding::alt(KeyCode::Char('-'))),
            widen_panel: Some(KeyBinding::alt(KeyCode::Char('='))),
            insert_newline: KeyBinding::control('j'),
            queue_prompt: KeyBinding::alt(KeyCode::Enter),
            paste_image: KeyBinding::control('v'),
            edit_pending_input: KeyBinding::alt(KeyCode::Up),
            manage_pending_input: KeyBinding::alt(KeyCode::Char('q')),
            cycle_pinned_model: KeyBinding::control('p'),
            cycle_pinned_model_back: KeyBinding::control_shift('p'),
            undo: KeyBinding::control('z'),
            redo: KeyBinding::control_shift('z'),
        }
    }
}

impl Keybindings {
    /// The keys `[keybindings]` takes.
    pub fn names() -> Vec<String> {
        // Unset by default, and two former names.
        let unsaved = ["reset_conversation", "open_background", "open_sessions"];
        let saved = toml::Table::try_from(Self::default()).unwrap_or_default();
        let saved = saved.into_iter().map(|(name, _)| name);
        saved.chain(unsaved.map(str::to_owned)).collect()
    }

    /// Ctrl+Enter fallback for terminals that steal Alt+Enter (Windows Terminal,
    /// Windows Alacritty, WezTerm fullscreen). Always accepted in addition to
    /// the configured `queue_prompt` chord.
    pub fn queue_prompt_fallback() -> KeyBinding {
        KeyBinding::control_code(KeyCode::Enter)
    }

    pub fn reset_conversation_matches(&self, event: KeyEvent) -> bool {
        self.reset_conversation
            .as_ref()
            .is_some_and(|binding| binding.matches(event))
    }

    pub fn cycle_permission_mode_matches(&self, event: KeyEvent) -> bool {
        self.cycle_permission_mode
            .as_ref()
            .is_some_and(|binding| binding.matches(event))
    }

    pub fn select_card_matches(&self, event: KeyEvent) -> bool {
        self.select_card
            .as_ref()
            .is_some_and(|binding| binding.matches(event))
    }

    pub fn queue_prompt_matches(&self, event: KeyEvent) -> bool {
        self.queue_prompt.matches(event) || Self::queue_prompt_fallback().matches(event)
    }
}

const CYCLE_PERMISSION_MODE: &str = "cycle_permission_mode";
const PREVIOUS_MESSAGE: &str = "previous_message";
const NEXT_MESSAGE: &str = "next_message";

#[derive(Deserialize, Default)]
struct PartialKeybindings {
    // NEXT_MAJOR(config): drop the two aliases, the names `toggle_right_panel`
    // and `toggle_left_panel` had when each opened one panel.
    reset_conversation: Option<KeyBinding>,
    search_prompt_history: Option<KeyBinding>,
    search_transcript: Option<KeyBinding>,
    open_editor: Option<KeyBinding>,
    jump_to_bottom: Option<KeyBinding>,
    jump_to_top: Option<KeyBinding>,
    previous_message: Option<KeyBinding>,
    next_message: Option<KeyBinding>,
    select_card: Option<KeyBinding>,
    toggle_tool_output: Option<KeyBinding>,
    cycle_streaming_mode: Option<KeyBinding>,
    #[serde(alias = "open_background")]
    toggle_right_panel: Option<KeyBinding>,
    cycle_permission_mode: Option<KeyBinding>,
    #[serde(alias = "open_sessions")]
    toggle_left_panel: Option<KeyBinding>,
    narrow_panel: Option<KeyBinding>,
    widen_panel: Option<KeyBinding>,
    insert_newline: Option<KeyBinding>,
    queue_prompt: Option<KeyBinding>,
    paste_image: Option<KeyBinding>,
    edit_pending_input: Option<KeyBinding>,
    manage_pending_input: Option<KeyBinding>,
    cycle_pinned_model: Option<KeyBinding>,
    cycle_pinned_model_back: Option<KeyBinding>,
    undo: Option<KeyBinding>,
    redo: Option<KeyBinding>,
}

impl<'de> Deserialize<'de> for Keybindings {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let partial = PartialKeybindings::deserialize(deserializer)?;
        let legacy_jump_shortcut = KeyBinding::control('g');
        let migrate_legacy_jump = partial.open_editor.is_none()
            && partial.jump_to_bottom.as_ref() == Some(&legacy_jump_shortcut);
        // Rho saves every binding, so a config written before history search
        // carries the old `reset_conversation = "ctrl+r"` default. Drop it so
        // Ctrl+R reaches history search.
        let legacy_reset_shortcut = KeyBinding::control('r');
        let migrate_legacy_reset = partial.search_prompt_history.is_none()
            && partial.reset_conversation.as_ref() == Some(&legacy_reset_shortcut);
        let defaults = Self::default();
        // Newer than configs that may already use their defaults, each with
        // whether the config sets it.
        let mut newer = [
            (
                CYCLE_PERMISSION_MODE,
                partial.cycle_permission_mode.is_some(),
                partial
                    .cycle_permission_mode
                    .or(defaults.cycle_permission_mode),
            ),
            (
                "toggle_right_panel",
                partial.toggle_right_panel.is_some(),
                partial.toggle_right_panel.or(defaults.toggle_right_panel),
            ),
            (
                "toggle_left_panel",
                partial.toggle_left_panel.is_some(),
                partial.toggle_left_panel.or(defaults.toggle_left_panel),
            ),
            (
                "narrow_panel",
                partial.narrow_panel.is_some(),
                partial.narrow_panel.or(defaults.narrow_panel),
            ),
            (
                "widen_panel",
                partial.widen_panel.is_some(),
                partial.widen_panel.or(defaults.widen_panel),
            ),
            (
                "jump_to_top",
                partial.jump_to_top.is_some(),
                partial.jump_to_top.or(defaults.jump_to_top),
            ),
            (
                PREVIOUS_MESSAGE,
                partial.previous_message.is_some(),
                partial.previous_message.or(defaults.previous_message),
            ),
            (
                NEXT_MESSAGE,
                partial.next_message.is_some(),
                partial.next_message.or(defaults.next_message),
            ),
            (
                "select_card",
                partial.select_card.is_some(),
                partial.select_card.or(defaults.select_card),
            ),
        ];
        let mut keybindings = Self {
            editing_mode: EditingMode::Default,
            reset_conversation: partial.reset_conversation.filter(|_| !migrate_legacy_reset),
            search_prompt_history: partial
                .search_prompt_history
                .unwrap_or(defaults.search_prompt_history),
            search_transcript: partial
                .search_transcript
                .unwrap_or(defaults.search_transcript),
            open_editor: partial.open_editor.unwrap_or(defaults.open_editor),
            jump_to_bottom: if migrate_legacy_jump {
                defaults.jump_to_bottom
            } else {
                partial.jump_to_bottom.unwrap_or(defaults.jump_to_bottom)
            },
            jump_to_top: None,
            previous_message: None,
            next_message: None,
            select_card: None,
            toggle_tool_output: partial
                .toggle_tool_output
                .unwrap_or(defaults.toggle_tool_output),
            cycle_streaming_mode: partial
                .cycle_streaming_mode
                .unwrap_or(defaults.cycle_streaming_mode),
            toggle_right_panel: None,
            cycle_permission_mode: None,
            toggle_left_panel: None,
            narrow_panel: None,
            widen_panel: None,
            insert_newline: partial.insert_newline.unwrap_or(defaults.insert_newline),
            queue_prompt: partial.queue_prompt.unwrap_or(defaults.queue_prompt),
            paste_image: partial.paste_image.unwrap_or(defaults.paste_image),
            edit_pending_input: partial
                .edit_pending_input
                .unwrap_or(defaults.edit_pending_input),
            manage_pending_input: partial
                .manage_pending_input
                .unwrap_or(defaults.manage_pending_input),
            cycle_pinned_model: partial
                .cycle_pinned_model
                .unwrap_or(defaults.cycle_pinned_model),
            cycle_pinned_model_back: partial
                .cycle_pinned_model_back
                .unwrap_or(defaults.cycle_pinned_model_back),
            undo: partial.undo.unwrap_or(defaults.undo),
            redo: partial.redo.unwrap_or(defaults.redo),
        };
        if keybindings.open_editor == keybindings.jump_to_bottom {
            return Err(serde::de::Error::custom(
                "open_editor and jump_to_bottom must use different keys",
            ));
        }
        if keybindings.reset_conversation.as_ref() == Some(&keybindings.search_prompt_history) {
            return Err(serde::de::Error::custom(
                "reset_conversation and search_prompt_history must use different keys",
            ));
        }
        for at in 0..newer.len() {
            let (name, explicit, ref binding) = newer[at];
            // Undo and redo run after every other chord, so an explicit cycle
            // key wins over them instead of failing startup. Saved configs
            // spell out the undo defaults, so explicit undo is no signal.
            let undo_yields = name == CYCLE_PERMISSION_MODE && explicit;
            // A default yields to a key the config sets, and to one before it.
            let others = newer
                .iter()
                .enumerate()
                .filter(|(other, (_, explicit, _))| *other < at || (*other > at && *explicit))
                .filter_map(|(_, (name, _, binding))| Some((*name, binding.as_ref()?)));
            let taken_by = binding.as_ref().and_then(|key| {
                keybindings
                    .required()
                    .into_iter()
                    .filter(|(name, _)| !(undo_yields && matches!(*name, "undo" | "redo")))
                    .chain(others)
                    .find(|(_, binding)| *binding == key)
                    .map(|(name, _)| name)
            });
            newer[at].2 = resolve_optional(name, binding.clone(), explicit, taken_by)
                .map_err(serde::de::Error::custom)?;
        }
        let [(.., cycle), (.., right_panel), (.., left_panel), (.., narrow_panel), (.., widen_panel), (.., top), (.., previous), (.., next), (.., card)] =
            newer;
        keybindings.cycle_permission_mode = cycle;
        keybindings.toggle_right_panel = right_panel;
        keybindings.toggle_left_panel = left_panel;
        keybindings.narrow_panel = narrow_panel;
        keybindings.widen_panel = widen_panel;
        keybindings.jump_to_top = top;
        keybindings.previous_message = previous;
        keybindings.next_message = next;
        keybindings.select_card = card;
        Ok(keybindings)
    }
}

impl Keybindings {
    /// Every binding with its config name, but those that yield their
    /// default to these.
    fn required(&self) -> Vec<(&'static str, &KeyBinding)> {
        let mut bindings = vec![
            ("search_prompt_history", &self.search_prompt_history),
            ("search_transcript", &self.search_transcript),
            ("open_editor", &self.open_editor),
            ("jump_to_bottom", &self.jump_to_bottom),
            ("toggle_tool_output", &self.toggle_tool_output),
            ("cycle_streaming_mode", &self.cycle_streaming_mode),
            ("insert_newline", &self.insert_newline),
            ("queue_prompt", &self.queue_prompt),
            ("paste_image", &self.paste_image),
            ("edit_pending_input", &self.edit_pending_input),
            ("manage_pending_input", &self.manage_pending_input),
            ("cycle_pinned_model", &self.cycle_pinned_model),
            ("cycle_pinned_model_back", &self.cycle_pinned_model_back),
            ("undo", &self.undo),
            ("redo", &self.redo),
        ];
        if let Some(reset) = &self.reset_conversation {
            bindings.push(("reset_conversation", reset));
        }
        bindings
    }
}

/// `binding` of the setting `name`, unless `taken_by` names another setting
/// with the same key: a default yields to it, so configs written before the
/// setting existed keep loading, and an `explicit` one is an error, as one
/// on a key the composer reserves is.
fn resolve_optional(
    name: &str,
    binding: Option<KeyBinding>,
    explicit: bool,
    taken_by: Option<&str>,
) -> Result<Option<KeyBinding>, String> {
    let Some(binding) = binding else {
        return Ok(None);
    };
    if let Some(other) = taken_by {
        return if explicit {
            Err(format!("{name} and {other} must use different keys"))
        } else {
            Ok(None)
        };
    }
    match ReservedComposerKey::from_key(KeyEvent::new(binding.code, binding.modifiers)) {
        // These run before PageUp and PageDown scroll.
        Some(ReservedComposerKey::HistoryPageUp | ReservedComposerKey::HistoryPageDown)
            if matches!(name, PREVIOUS_MESSAGE | NEXT_MESSAGE)
                && binding
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            Ok(Some(binding))
        }
        Some(reserved) => Err(format!(
            "{name} conflicts with a reserved composer key: {}",
            reserved.reason()
        )),
        None => Ok(Some(binding)),
    }
}

/// Fixed composer key classes that a configurable shortcut must not shadow.
/// Shared with dispatch so modifier-insensitive handlers stay in sync with validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReservedComposerKey {
    ReasoningCycle,
    TabCompletion,
    HistoryPageUp,
    HistoryPageDown,
    TextInput(char),
    /// Enter and editing or navigation keys that the composer handles
    /// without Ctrl or Alt.
    ComposerEditing,
    CancelOrClose,
    QueuePromptFallback,
    PasteImageFallback,
}

impl ReservedComposerKey {
    pub fn from_key(key: KeyEvent) -> Option<Self> {
        match (key.modifiers, key.code) {
            (_, KeyCode::BackTab) => Some(Self::ReasoningCycle),
            (modifiers, KeyCode::Tab) if modifiers.contains(KeyModifiers::SHIFT) => {
                Some(Self::ReasoningCycle)
            }
            (_, KeyCode::Tab) => Some(Self::TabCompletion),
            (_, KeyCode::PageUp) => Some(Self::HistoryPageUp),
            (_, KeyCode::PageDown) => Some(Self::HistoryPageDown),
            (modifiers, KeyCode::Char(ch))
                if !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                Some(Self::TextInput(ch))
            }
            (_, KeyCode::Esc) => Some(Self::CancelOrClose),
            (modifiers, _) if !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                Some(Self::ComposerEditing)
            }
            _ if Keybindings::queue_prompt_fallback().matches(key) => {
                Some(Self::QueuePromptFallback)
            }
            (KeyModifiers::ALT, KeyCode::Char('v' | 'V')) => Some(Self::PasteImageFallback),
            _ => None,
        }
    }

    fn reason(self) -> &'static str {
        match self {
            Self::ReasoningCycle => "Shift+Tab and BackTab cycle reasoning",
            Self::TabCompletion => "Tab is reserved for composer completion",
            Self::HistoryPageUp | Self::HistoryPageDown => {
                "PageUp and PageDown scroll history regardless of modifiers"
            }
            Self::TextInput(_) => "characters without Ctrl or Alt are composer text input",
            Self::ComposerEditing => {
                "Enter and editing keys without Ctrl or Alt belong to the composer"
            }
            Self::CancelOrClose => "Esc cancels or closes",
            Self::QueuePromptFallback => "Ctrl+Enter is the queue_prompt fallback",
            Self::PasteImageFallback => "Alt+V is the paste_image fallback",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyBinding {
    modifiers: KeyModifiers,
    code: KeyCode,
}

impl KeyBinding {
    /// The binding as a key hint names it: `Ctrl+P`, `PgUp`, `Enter`. A
    /// bare letter stays lowercase, as `q`.
    pub fn hint(&self) -> String {
        let binding = self.to_string();
        let modified = binding.contains('+');
        binding
            .split('+')
            .map(|part| match part {
                "pageup" => "PgUp".to_owned(),
                "pagedown" => "PgDn".to_owned(),
                _ if !modified && part.chars().count() == 1 => part.to_owned(),
                _ => {
                    let mut chars = part.chars();
                    chars
                        .next()
                        .map(|first| first.to_uppercase().chain(chars).collect())
                        .unwrap_or_default()
                }
            })
            .collect::<Vec<String>>()
            .join("+")
    }

    const fn control(ch: char) -> Self {
        Self {
            modifiers: KeyModifiers::CONTROL,
            code: KeyCode::Char(ch),
        }
    }

    const fn control_shift(ch: char) -> Self {
        Self {
            modifiers: KeyModifiers::CONTROL.union(KeyModifiers::SHIFT),
            code: KeyCode::Char(ch),
        }
    }

    const fn control_code(code: KeyCode) -> Self {
        Self {
            modifiers: KeyModifiers::CONTROL,
            code,
        }
    }

    const fn alt(code: KeyCode) -> Self {
        Self {
            modifiers: KeyModifiers::ALT,
            code,
        }
    }

    /// The press it stands for.
    pub fn key(&self) -> KeyEvent {
        KeyEvent::new(self.code, self.modifiers)
    }

    pub fn matches(&self, event: KeyEvent) -> bool {
        self.modifiers == event.modifiers && key_codes_match(self.code, event.code)
    }

    /// Capitalised form for picker footers, row details, and `/help` key labels (`Ctrl+P`).
    ///
    /// [`Display`] stays lowercase (`ctrl+p`) so config files keep the parseable spelling.
    pub fn chrome_label(&self) -> String {
        self.to_string()
            .split('+')
            .map(|part| {
                let mut chars = part.chars();
                match chars.next() {
                    Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join("+")
    }
}

fn key_codes_match(configured: KeyCode, received: KeyCode) -> bool {
    match (configured, received) {
        (KeyCode::Char(configured), KeyCode::Char(received)) => {
            configured.eq_ignore_ascii_case(&received)
        }
        (configured, received) => configured == received,
    }
}

impl fmt::Display for KeyBinding {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts = Vec::new();
        if self.modifiers.contains(KeyModifiers::CONTROL) {
            parts.push("ctrl".to_string());
        }
        if self.modifiers.contains(KeyModifiers::ALT) {
            parts.push("alt".to_string());
        }
        if self.modifiers.contains(KeyModifiers::SHIFT) {
            parts.push("shift".to_string());
        }
        parts.push(match self.code {
            KeyCode::Char(ch) if self.modifiers.contains(KeyModifiers::SHIFT) => {
                ch.to_ascii_lowercase().to_string()
            }
            KeyCode::Char(ch) => ch.to_string(),
            KeyCode::Enter => "enter".into(),
            KeyCode::Backspace => "backspace".into(),
            KeyCode::Delete => "delete".into(),
            KeyCode::Esc => "esc".into(),
            KeyCode::Tab => "tab".into(),
            KeyCode::Up => "up".into(),
            KeyCode::Down => "down".into(),
            KeyCode::Left => "left".into(),
            KeyCode::Right => "right".into(),
            KeyCode::Home => "home".into(),
            KeyCode::End => "end".into(),
            KeyCode::PageUp => "pageup".into(),
            KeyCode::PageDown => "pagedown".into(),
            _ => return Err(fmt::Error),
        });
        formatter.write_str(&parts.join("+"))
    }
}

impl FromStr for KeyBinding {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let parts = value.trim().to_ascii_lowercase();
        let mut modifiers = KeyModifiers::NONE;
        let mut code = None;
        for part in parts.split('+') {
            match part.trim() {
                "ctrl" | "control" => modifiers.insert(KeyModifiers::CONTROL),
                "alt" => modifiers.insert(KeyModifiers::ALT),
                "shift" => modifiers.insert(KeyModifiers::SHIFT),
                "enter" => set_code(&mut code, KeyCode::Enter)?,
                "backspace" => set_code(&mut code, KeyCode::Backspace)?,
                "delete" => set_code(&mut code, KeyCode::Delete)?,
                "esc" | "escape" => set_code(&mut code, KeyCode::Esc)?,
                "tab" => set_code(&mut code, KeyCode::Tab)?,
                "up" => set_code(&mut code, KeyCode::Up)?,
                "down" => set_code(&mut code, KeyCode::Down)?,
                "left" => set_code(&mut code, KeyCode::Left)?,
                "right" => set_code(&mut code, KeyCode::Right)?,
                "home" => set_code(&mut code, KeyCode::Home)?,
                "end" => set_code(&mut code, KeyCode::End)?,
                "pageup" => set_code(&mut code, KeyCode::PageUp)?,
                "pagedown" => set_code(&mut code, KeyCode::PageDown)?,
                part if part.chars().count() == 1 => {
                    set_code(&mut code, KeyCode::Char(part.chars().next().unwrap()))?;
                }
                _ => {
                    return Err(
                        "a key binding is one key, such as \"g\" or \"pageup\", after any of ctrl, alt and shift, joined by +"
                            .into(),
                    )
                }
            }
        }
        let code = code.ok_or("key binding has no key")?;
        Ok(Self { modifiers, code })
    }
}

fn set_code(current: &mut Option<KeyCode>, code: KeyCode) -> Result<(), String> {
    if current.replace(code).is_some() {
        return Err("key binding must contain exactly one key".into());
    }
    Ok(())
}

impl Serialize for KeyBinding {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for KeyBinding {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
#[path = "permission_keybinding_tests.rs"]
mod permission_tests;

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use super::{KeyBinding, Keybindings};

    #[test]
    fn key_binding_round_trips() {
        for value in ["ctrl+r", "alt+enter", "ctrl+shift+g", "pageup"] {
            let binding: KeyBinding = value.parse().unwrap();
            assert_eq!(binding.to_string(), value);
        }
        for invalid in ["ctrl", "ctrl+r+g"] {
            assert!(invalid.parse::<KeyBinding>().is_err(), "{invalid}");
        }
    }

    #[test]
    fn key_binding_hint_follows_key_hint_copy() {
        for (binding, hint) in [
            ("ctrl+p", "Ctrl+P"),
            ("ctrl+shift+g", "Ctrl+Shift+G"),
            ("alt+enter", "Alt+Enter"),
            ("pageup", "PgUp"),
            ("ctrl+pagedown", "Ctrl+PgDn"),
            ("q", "q"),
            ("esc", "Esc"),
        ] {
            let parsed: KeyBinding = binding.parse().unwrap();
            assert_eq!(parsed.hint(), hint, "{binding}");
        }
    }

    #[test]
    fn shifted_character_binding_matches_terminal_event() {
        let binding: KeyBinding = "ctrl+shift+g".parse().unwrap();
        let event = KeyEvent::new(
            KeyCode::Char('G'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        );

        assert!(binding.matches(event));
        assert_eq!(binding.to_string(), "ctrl+shift+g");
    }

    // Covers: configs saved before history search keep their persisted
    // `reset_conversation = "ctrl+r"`, which must not shadow history search,
    // while deliberate reset bindings survive and collisions fail loudly.
    // Owner: keybinding config parsing.
    #[test]
    fn reset_binding_migrates_off_ctrl_r() {
        let ctrl_r: KeyBinding = "ctrl+r".parse().unwrap();
        let alt_r: KeyBinding = "alt+r".parse().unwrap();
        let alt_h: KeyBinding = "alt+h".parse().unwrap();
        let cases = [
            (
                "legacy saved default",
                r#"reset_conversation = "ctrl+r""#,
                Ok((None, ctrl_r.clone())),
            ),
            (
                "deliberate reset key",
                r#"reset_conversation = "alt+r""#,
                Ok((Some(alt_r), ctrl_r.clone())),
            ),
            (
                "ctrl+r reset after moving search",
                "reset_conversation = \"ctrl+r\"\nsearch_prompt_history = \"alt+h\"",
                Ok((Some(ctrl_r.clone()), alt_h)),
            ),
            (
                "collision",
                "reset_conversation = \"ctrl+r\"\nsearch_prompt_history = \"ctrl+r\"",
                Err(()),
            ),
        ];
        for (case, text, expected) in cases {
            let parsed = crate::toml_text::from_str::<Keybindings>(text)
                .map(|keys| (keys.reset_conversation, keys.search_prompt_history))
                .map_err(|_| ());
            assert_eq!(parsed, expected, "{case}");
        }
    }

    #[test]
    fn saved_defaults_reload_unchanged() {
        let saved = toml::to_string(&Keybindings::default()).unwrap();
        assert_eq!(
            crate::toml_text::from_str::<Keybindings>(&saved).unwrap(),
            Keybindings::default()
        );
    }

    #[test]
    fn queue_prompt_matches_configured_chord_and_ctrl_enter_fallback() {
        let keys = Keybindings::default();
        let alt_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT);
        let ctrl_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL);
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);

        assert!(keys.queue_prompt_matches(alt_enter));
        assert!(keys.queue_prompt_matches(ctrl_enter));
        assert!(!keys.queue_prompt_matches(enter));

        let remapped = Keybindings {
            queue_prompt: "ctrl+k".parse().unwrap(),
            ..Keybindings::default()
        };
        let ctrl_k = KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL);
        assert!(remapped.queue_prompt_matches(ctrl_k));
        assert!(remapped.queue_prompt_matches(ctrl_enter));
        assert!(!remapped.queue_prompt_matches(alt_enter));
    }
}
