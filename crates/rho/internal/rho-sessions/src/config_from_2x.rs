//! Tells a `config.toml` Rho 2.x wrote, which only Rho 3 converts, from one
//! with a mistake in it.

use super::{load, ConfigDocument, ConfigError};
use std::{fmt::Display, path::Path};

/// What only Rho 2.x read and Rho 3.46 moves or removes, by key. Never a table
/// 3.46 can leave behind, as it does one with a comment or an unknown key:
/// running it again would change nothing.
const KEYS: &[&str] = &[
    "auth",
    "auto_compact",
    "behavior.check_for_updates",
    "behavior.experimental_workspace_rewind",
    "check_for_updates",
    "compact_target_percent",
    "compact_threshold_percent",
    "display.cache_miss_notices",
    "display.max_tool_output_lines",
    "display.notifications",
    "display.output_streaming",
    "display.prompt_history_limit",
    "display.show_header_hints",
    "display.show_reasoning_output",
    "display.theme",
    "display.zen_mode",
    "enable_subagents",
    "fast_mode",
    "favorite_models",
    "inline_shell",
    "keybindings",
    "max_output_bytes",
    "max_tool_output_lines",
    "permission_mode",
    "provider",
    "reasoning",
    "reasoning_effort",
    "rtk",
    "show_reasoning_output",
    "title.auth",
    "title.model",
    "title.provider",
    "title_auth",
    "title_model",
    "title_provider",
    "web_search.brave_api_key",
    "web_search.exa_api_key",
    "web_search.hosted",
    "web_search.openai_api_key",
    "web_search.provider",
    "web_search_brave_api_key",
    "web_search_exa_api_key",
    "web_search_openai_api_key",
    "web_search_provider",
    "zen_mode",
];

/// What to tell a person whose config file, shown as `path`, does not load
/// because it is from Rho 2.x; `None` when `doc` holds nothing only 2.x read.
/// `file` is where it is saved, if it is: one 3.46 can't convert there is
/// changed at its source, by hand.
pub fn from_2x(path: impl Display, file: Option<&Path>, doc: &ConfigDocument) -> Option<String> {
    let keys = keys_only_2x_read(doc);
    if keys.is_empty() {
        return None;
    }
    Some(if file.is_some_and(in_read_only_folder) {
        let keys: Vec<_> = keys.iter().map(|key| format!("`{key}`")).collect();
        format!(
            "{path} is from Rho 2.x and is read-only, so Rho can't convert it; run Rho 3.46 once to see where these keys moved, then update the file's source: {}",
            keys.join(", ")
        )
    } else {
        format!(
            "{path} is from Rho 2.x; install and run Rho 3.46 once to convert it, then update to 4.0"
        )
    })
}

fn keys_only_2x_read(doc: &ConfigDocument) -> Vec<String> {
    // 2.x held the model's id alone; now `[model]` is a table.
    let model_id = doc.get("model").is_some_and(|model| model.is_str());
    let known = KEYS.iter().filter(|key| doc.get(key).is_some());
    model_id
        .then_some("model")
        .into_iter()
        .chain(known.copied())
        .map(str::to_owned)
        .chain(keys_naming_hashline(doc))
        .collect()
}

/// Whether the folder that holds `file`, past any link, can't be written, as
/// the Nix store can't. Rho 3.46 replaces a file through its folder, so a
/// read-only file alone doesn't stop it.
fn in_read_only_folder(file: &Path) -> bool {
    #[cfg(unix)]
    {
        use rustix::fs::{access, Access};
        rho_atomic_file::link_destination(file)
            .parent()
            .is_some_and(|folder| access(folder, Access::WRITE_OK).is_err())
    }
    #[cfg(not(unix))]
    {
        let _ = file;
        false
    }
}

/// Each `edit_tool`, the global one or a custom provider's, that names the
/// edit format only 2.x had, where 3.46 rewrites it.
fn keys_naming_hashline(doc: &ConfigDocument) -> Vec<String> {
    let custom = doc
        .get("providers.custom")
        .and_then(|custom| custom.as_table_like());
    let custom = custom.into_iter().flat_map(|table| table.iter());
    std::iter::once("behavior.edit_tool".to_owned())
        .chain(custom.map(|(name, _)| format!("providers.custom.{name}.edit_tool")))
        .filter(|key| {
            let tool = doc.get(key).and_then(|tool| tool.as_str());
            tool.is_some_and(|tool| tool.trim().eq_ignore_ascii_case("hashline"))
        })
        .collect()
}

/// Why `doc`, the file at `path`, does not load: that it is from Rho 2.x,
/// or else its `errors`.
pub(super) fn load_error(
    path: &Path,
    doc: &ConfigDocument,
    errors: &[ConfigError],
) -> anyhow::Error {
    if let Some(from_2x) = from_2x(path.display(), Some(path), doc) {
        return anyhow::anyhow!(from_2x);
    }
    load::errors_error(errors).context(format!("invalid config file {}", path.display()))
}
