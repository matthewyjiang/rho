//! Settings the interactive TUI owns.
//!
//! `~/.rho/clients/tui.toml` holds the `tui` client's settings, declared in
//! [`TUI_SETTINGS`] with the same mechanics as the agent registry. Following a
//! daemon session, the TUI registers them with the daemon, which stores them
//! there and serves them back (see `daemon_settings`). `~/.rho/tui.toml` holds
//! the theme, which `/theme` saves, and the `[keybindings]` chords, which stay
//! hand-edited. Missing files are the defaults.

use std::{collections::BTreeMap, path::Path};

use anyhow::{bail, Context};

use rho_protocol::{SettingChange, SettingEntry, SettingKey, SettingSpec};

use serde::Deserialize;

use rho_atomic_file::{link_destination, replace_if_unchanged, ReplacedAccess, Replacement};
use rho_sessions::config::{
    any_value, emit_warnings, load_settings, unknown_keys, write_changes, AnySetting, Apply,
    ConfigDocument, ConfigError, IconMode, IntegerSpec, Setting, SettingMeta, StreamingMode,
};
use rho_sessions::edit_lock::acquire_edit_lock;
use rho_sessions::keybindings::{EditingMode, Keybindings};

/// Sent composer prompts kept by default.
pub(crate) const DEFAULT_PROMPT_HISTORY_LIMIT: usize = 1000;
/// Ceiling for `prompt_history_limit`; the 2.x loader clamped to it.
pub(crate) const MAX_PROMPT_HISTORY_LIMIT: usize = 10_000;

/// Everything the TUI reads from its two files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TuiSettings {
    /// Hide tool cards, reasoning, and activity chrome so only message text remains.
    pub zen_mode: bool,
    pub show_reasoning_output: bool,
    /// Reveal received text live, by paragraph, or at response completion.
    pub(crate) output_streaming: StreamingMode,
    /// Show the keyboard hint block in the session header. Signed-out
    /// sessions keep their `/login` hints regardless.
    pub show_header_hints: bool,
    /// Notify through the terminal (OSC 9 or BEL) when a turn finishes or
    /// needs the user while the terminal is unfocused. Ignored under Herdr.
    pub notifications: bool,
    /// Name the terminal window after the session (OSC 2).
    pub(crate) window_title: bool,
    pub max_tool_output_lines: usize,
    /// Sent composer prompts kept in the shared prompt-history database.
    /// `0` disables persistence.
    pub prompt_history_limit: usize,
    pub check_for_updates: bool,
    /// Color theme id (`terminal`, built-in, or custom file stem), from `tui.toml`.
    pub(crate) theme: String,
    /// Chords from `tui.toml`; `editing_mode` comes from the client file.
    pub keybindings: Keybindings,
    /// Draw on the terminal's main screen and keep the transcript in its
    /// native scrollback. Read once at startup.
    pub minimal_mode: bool,
    /// Whether Nerd Font icons show.
    pub icons: IconMode,
}

impl Default for TuiSettings {
    fn default() -> Self {
        Self {
            zen_mode: false,
            show_reasoning_output: true,
            output_streaming: StreamingMode::default(),
            show_header_hints: true,
            notifications: true,
            window_title: true,
            max_tool_output_lines: 10,
            prompt_history_limit: DEFAULT_PROMPT_HISTORY_LIMIT,
            check_for_updates: true,
            theme: "terminal".into(),
            keybindings: Keybindings::default(),
            minimal_mode: false,
            icons: IconMode::default(),
        }
    }
}

impl TuiSettings {
    /// Reads `tui.toml` under `rho_dir` and, where an earlier Rho kept the
    /// client settings apart, `clients/tui.toml`, which wins. Reports every
    /// wrong value of the first file with one, and warns of keys it
    /// does not know.
    pub fn load(rho_dir: &Path) -> anyhow::Result<Self> {
        let mut settings = Self::default();

        let local_path = rho_dir.join("tui.toml");
        let local = match std::fs::read_to_string(&local_path) {
            Ok(text) => {
                rho_sessions::toml_text::from_str::<TuiLocal>(&text).map_err(|problem| {
                    anyhow::anyhow!("invalid {}: {problem}", local_path.display())
                })?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => TuiLocal::default(),
            Err(error) => {
                return Err(anyhow::Error::new(error)
                    .context(format!("could not read {}", local_path.display())))
            }
        };
        if let Some(theme) = local.theme {
            if theme.trim().is_empty() {
                anyhow::bail!("invalid {}: `theme` is empty", local_path.display());
            }
            settings.theme = theme.trim().to_owned();
        }
        if let Some(keybindings) = local.keybindings {
            settings.keybindings = keybindings;
        }

        let client_path = rho_sessions::paths::client_settings_path(rho_dir, "tui");
        let chords = Keybindings::names().into_iter();
        let chords: Vec<_> = chords.map(|name| format!("keybindings.{name}")).collect();
        let local_keys = ["theme", "cache_miss_notices"].into_iter();
        let local_keys: Vec<_> = local_keys
            .chain(chords.iter().map(String::as_str))
            .collect();
        for path in [&local_path, &client_path] {
            let doc = ConfigDocument::read_client(path)?;
            let (others, renamed): (&[&str], &[_]) = if *path == local_path {
                (&local_keys, &Keybindings::RENAMED)
            } else {
                (REMOVED_KEYS, &[])
            };
            let (warnings, mut errors) = unknown_keys(&doc, TUI_SETTINGS, others, renamed);
            emit_warnings(&path.display().to_string(), &warnings);
            load_settings(TUI_SETTINGS, &doc, &mut settings, &mut errors);
            if !errors.is_empty() {
                anyhow::bail!(
                    "invalid {}:\n{}",
                    path.display(),
                    errors
                        .iter()
                        .map(ConfigError::to_string)
                        .collect::<Vec<_>>()
                        .join("\n")
                );
            }
        }
        Ok(settings)
    }
}

impl TuiSettings {
    /// These settings with every `tui` client setting taken from `values`,
    /// as the daemon serves them; the theme and chords stay. A value the
    /// codec refuses keeps this one's.
    pub(crate) fn with_client_values(&self, values: &BTreeMap<SettingKey, SettingEntry>) -> Self {
        let changes = values
            .iter()
            .filter_map(|(key, entry)| {
                Some(SettingChange::Set {
                    key: key.clone(),
                    value: entry.value.clone()?,
                })
            })
            .collect::<Vec<_>>();
        let mut doc = ConfigDocument::default();
        // A refused change leaves its key out of `doc`, so it keeps this
        // one's value below.
        let _ = write_changes(&mut doc, &tui_setting_specs(), &changes);
        let mut settings = self.clone();
        load_settings(TUI_SETTINGS, &doc, &mut settings, &mut Vec::new());
        settings
    }
}

/// Saves `id` as the `theme` of `tui.toml` under `rho_dir`, keeping the rest
/// of the file as written, a link to it, and its permissions. A file that is
/// not TOML, is read-only, or was edited meanwhile, is an error and stays as
/// it is.
pub(super) fn save_theme(rho_dir: &Path, id: &str) -> anyhow::Result<()> {
    let path = link_destination(&rho_dir.join("tui.toml"));
    let shown = || rho_other_agents::paths::display(&path);
    let _lock = acquire_edit_lock(&path).with_context(shown)?;
    // Asked first: a file deleted since is then not made again.
    let is_there = path.exists();
    let mut doc = ConfigDocument::read_client(&path)?;
    let before = doc.text();
    doc.set_value("theme", id.into());
    let text = doc.text();
    if text == before {
        return Ok(());
    }
    let read = is_there.then(|| doc.source().as_bytes());
    match replace_if_unchanged(&path, read, text.as_bytes(), ReplacedAccess::KeptOrPrivate)
        .with_context(shown)?
    {
        Replacement::Done => Ok(()),
        Replacement::Changed => bail!("{} was edited meanwhile; try again", shown()),
    }
}

/// The `tui` setting the streaming shortcut changes without saving.
pub(super) const OUTPUT_STREAMING_KEY: &str = "output_streaming";

/// The `tui` setting whose lowering deletes saved prompts.
pub(super) const PROMPT_HISTORY_LIMIT_KEY: &str = "prompt_history_limit";

/// The `tui` client's settings, as the TUI registers them with the daemon.
pub(crate) fn tui_setting_specs() -> Vec<SettingSpec> {
    TUI_SETTINGS.iter().map(|setting| setting.spec()).collect()
}

/// What `~/.rho/tui.toml` holds besides the client settings.
#[derive(Default, Deserialize)]
struct TuiLocal {
    theme: Option<String>,
    keybindings: Option<Keybindings>,
}

/// Every `tui` client setting, in schema order.
pub(crate) static TUI_SETTINGS: &[&dyn AnySetting<TuiSettings>] = &[
    &ZEN_MODE,
    &SHOW_REASONING_OUTPUT,
    &OUTPUT_STREAMING,
    &SHOW_HEADER_HINTS,
    &NOTIFICATIONS,
    &WINDOW_TITLE,
    &MAX_TOOL_OUTPUT_LINES,
    &PROMPT_HISTORY_LIMIT,
    &EDITING_MODE,
    &CHECK_FOR_UPDATES,
    &MINIMAL_MODE,
    &ICONS,
];

/// Settings rho no longer has, which a file written before may still set.
/// Loading skips them without a warning; an older rho still reads them.
const REMOVED_KEYS: &[&str] = &["cache_miss_notices"];

const fn meta(label: &'static str, help: &'static str) -> SettingMeta {
    SettingMeta {
        category: "display",
        section: None,
        label,
        help,
        applies: Apply::Immediately,
        overridable_per_project: false,
        per_machine: false,
        changed_through: None,
    }
}

static ZEN_MODE: Setting<TuiSettings, bool> = Setting {
    key: "zen_mode",
    meta: meta(
        "Zen mode",
        "Show only message text. Hides tool cards, reasoning, and the Thinking... placeholder.",
    ),
    spec: (),
    get: |settings| settings.zen_mode,
    set: |settings, enabled| settings.zen_mode = enabled,
    validate: any_value,
};

static SHOW_REASONING_OUTPUT: Setting<TuiSettings, bool> = Setting {
    key: "show_reasoning_output",
    meta: meta(
        "Show reasoning output",
        "Show model reasoning text in the transcript.",
    ),
    spec: (),
    get: |settings| settings.show_reasoning_output,
    set: |settings, shown| settings.show_reasoning_output = shown,
    validate: any_value,
};

static OUTPUT_STREAMING: Setting<TuiSettings, StreamingMode> = Setting {
    key: OUTPUT_STREAMING_KEY,
    meta: meta(
        "Output streaming",
        "Reveal text live, by paragraph, or at message boundaries.",
    ),
    spec: (),
    get: |settings| settings.output_streaming,
    set: |settings, mode| settings.output_streaming = mode,
    validate: any_value,
};

static SHOW_HEADER_HINTS: Setting<TuiSettings, bool> = Setting {
    key: "show_header_hints",
    meta: meta(
        "Header hints",
        "Show the keyboard hint block in the session header. Sign-in hints stay while signed out.",
    ),
    spec: (),
    get: |settings| settings.show_header_hints,
    set: |settings, shown| settings.show_header_hints = shown,
    validate: any_value,
};

static NOTIFICATIONS: Setting<TuiSettings, bool> = Setting {
    key: "notifications",
    meta: meta(
        "Notifications",
        "Desktop notification, or a terminal bell, when a session finishes, fails or needs you while the terminal is unfocused.",
    ),
    spec: (),
    get: |settings| settings.notifications,
    set: |settings, enabled| settings.notifications = enabled,
    validate: any_value,
};

static WINDOW_TITLE: Setting<TuiSettings, bool> = Setting {
    key: "window_title",
    meta: meta(
        "Window title",
        "The session's title, after how many sessions need you.",
    ),
    spec: (),
    get: |settings| settings.window_title,
    set: |settings, shown| settings.window_title = shown,
    validate: any_value,
};

static MAX_TOOL_OUTPUT_LINES: Setting<TuiSettings, u64> = Setting {
    key: "max_tool_output_lines",
    meta: meta(
        "Max tool output lines",
        "Maximum collapsed tool output lines shown in the transcript.",
    ),
    // The 2.x loader raised anything lower to 1.
    spec: IntegerSpec {
        min: 1,
        max: None,
        unit: Some(rho_protocol::IntegerUnit::Lines),
    },
    get: |settings| settings.max_tool_output_lines as u64,
    set: |settings, lines| settings.max_tool_output_lines = lines as usize,
    validate: any_value,
};

static PROMPT_HISTORY_LIMIT: Setting<TuiSettings, u64> = Setting {
    key: PROMPT_HISTORY_LIMIT_KEY,
    meta: meta(
        "Prompt history limit",
        "Saved composer prompts kept for up-arrow recall across sessions. 0 disables saving.",
    ),
    spec: IntegerSpec {
        min: 0,
        max: Some(MAX_PROMPT_HISTORY_LIMIT as u64),
        unit: None,
    },
    get: |settings| settings.prompt_history_limit as u64,
    set: |settings, limit| settings.prompt_history_limit = limit as usize,
    validate: any_value,
};

static EDITING_MODE: Setting<TuiSettings, EditingMode> = Setting {
    key: "editing_mode",
    meta: meta(
        "Editing mode",
        "Vim adds a normal mode to the composer; Esc enters it.",
    ),
    spec: (),
    get: |settings| settings.keybindings.editing_mode,
    set: |settings, mode| settings.keybindings.editing_mode = mode,
    validate: any_value,
};

static CHECK_FOR_UPDATES: Setting<TuiSettings, bool> = Setting {
    key: "check_for_updates",
    meta: meta(
        "Check for updates",
        "Check GitHub releases at startup and show an update notice when available.",
    ),
    spec: (),
    get: |settings| settings.check_for_updates,
    set: |settings, enabled| settings.check_for_updates = enabled,
    validate: any_value,
};

static MINIMAL_MODE: Setting<TuiSettings, bool> = Setting {
    key: "minimal_mode",
    meta: SettingMeta {
        applies: Apply::Restart,
        ..meta(
            "Minimal mode",
            "Draw on the terminal's main screen and keep the transcript in its native scrollback. Turns off mouse capture, in-app scrolling, transcript search, and inline images.",
        )
    },
    spec: (),
    get: |settings| settings.minimal_mode,
    set: |settings, enabled| settings.minimal_mode = enabled,
    validate: any_value,
};

static ICONS: Setting<TuiSettings, IconMode> = Setting {
    key: "icons",
    meta: meta(
        "Icons",
        "Nerd Font file-type icons before linked file paths. Auto shows them in terminals known to ship Nerd Font symbols. Off in minimal mode.",
    ),
    spec: (),
    get: |settings| settings.icons,
    set: |settings, mode| settings.icons = mode,
    validate: any_value,
};

#[cfg(test)]
#[path = "client_settings_tests.rs"]
mod tests;
