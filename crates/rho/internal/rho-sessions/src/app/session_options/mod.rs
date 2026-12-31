//! What a session offers its host to show and change, as `rho-protocol`'s
//! [`wire::SessionOptions`]: its settings, with the choices it has for each
//! (model, reasoning level, fast mode, permission mode), and the commands a
//! prompt may run.
//!
//! The daemon sends them as they are, and the TUI client reads them (#1667).
//! The ACP adapter renders them as config options and
//! `available_commands_update` (`rho_acp::options`). Each host parses its own
//! change requests and applies them through the [`SessionRuntime`]'s
//! settings cores (`set_permission_mode`, `switch_model`,
//! `set_reasoning_level`, `set_fast_mode`), then rebuilds these: a model
//! switch adds or drops the per-model reasoning levels and fast mode.

use rho_protocol as wire;
use rho_providers::{
    model::catalog,
    provider::{resolve_auth_mode, ProviderAuthKind},
    providers::fast_mode::supports_fast_mode,
};
use rho_sdk::ReasoningLevel;

use crate::{
    app::{
        session_commands::{CommandScope, CommandSet},
        session_runtime::{CurrentModel, SessionRuntime},
    },
    config::Config,
};
use rho_other_agents::permission::PermissionMode;

mod commands;
mod draft;
mod models;
mod reasoning;

pub use commands::{available_commands, CommandMenu, DAEMON_COMMANDS};
pub use draft::{
    config_for_new_session, read_config_file, DraftOptions, LaunchFlag, SettingOrigin,
    SettingOrigins,
};
pub use models::{model_choices, resolve_model, AuthPick, ModelIds, ModelRefused, OfferedModels};
pub use reasoning::{reasoning_from_wire, reasoning_to_wire};

/// `runtime`'s options now: the choices `process_config` gives it, the
/// models of `available_auths` (the credential store's
/// `available_auth_modes`, which a host reads where blocking is allowed:
/// it may wait on the OS keyring), and the commands of `commands` its
/// prompts may run.
pub(crate) fn of(
    runtime: &SessionRuntime,
    process_config: &Config,
    available_auths: &[String],
    commands: CommandSet,
) -> wire::SessionOptions {
    let home = rho_other_agents::paths::home_dir();
    let scope = CommandScope::of(runtime, home.as_deref(), process_config);
    listing(
        runtime,
        process_config,
        available_auths,
        available_commands(&scope, commands),
    )
}

/// [`of`], listing `commands`, which the host listed itself.
pub fn listing(
    runtime: &SessionRuntime,
    process_config: &Config,
    available_auths: &[String],
    commands: Vec<wire::SessionCommand>,
) -> wire::SessionOptions {
    let mut options = build(
        Some(&runtime.current_model()),
        process_config,
        available_auths,
        runtime.reasoning_level(),
        wire::FastModeOptions {
            enabled: runtime.fast_mode(),
        },
        runtime.permission_mode(),
        commands,
    );
    options.added_dirs = runtime.added_dirs().as_slice().to_vec();
    options
}

/// The options of a session on `current` at `reasoning` in
/// `permission_mode`, offering `commands`: the models of every auth in
/// `available_auths`, ordered by `process_config`'s favorites, and
/// `current`'s reasoning levels. `fast_mode` is the session's fast-mode
/// preference, reported only when `current` has fast mode; the preference
/// stays on the session across a model switch, like the TUI's `/fast`, so a
/// switch back to a fast model shows it again.
fn build(
    current: Option<&CurrentModel>,
    process_config: &Config,
    available_auths: &[String],
    reasoning: ReasoningLevel,
    fast_mode: wire::FastModeOptions,
    permission_mode: PermissionMode,
    commands: Vec<wire::SessionCommand>,
) -> wire::SessionOptions {
    wire::SessionOptions {
        model: models::model_options(
            current,
            &process_config.favorite_models,
            catalog::available_models_for_auths(available_auths),
        ),
        reasoning: reasoning::reasoning_options(current, reasoning),
        fast_mode: current
            .is_some_and(|current| {
                supports_fast_mode(&current.provider, &current.model, &current.auth)
            })
            .then_some(fast_mode),
        permission_mode: wire::PermissionModeOptions {
            current: permission_mode.into(),
            available: permission_modes(permission_mode, process_config),
        },
        commands,
        added_dirs: Vec::new(),
    }
}

/// The modes a session in `current` may run in. Auto runs only with a
/// classifier model, so a host offers it only then, or while the session
/// already runs it.
pub fn permission_modes(
    current: PermissionMode,
    process_config: &Config,
) -> Vec<wire::PermissionMode> {
    PermissionMode::ALL
        .into_iter()
        .filter(|mode| {
            *mode != PermissionMode::Auto
                || current == PermissionMode::Auto
                || crate::permission_classifier::model_configured(process_config)
        })
        .map(Into::into)
        .collect()
}

/// Whether the daemon's sign-in to auth profile `auth` finishes only once
/// the provider approved it, or a key it checked is saved. An Ollama Cloud
/// device key is saved as soon as the user is asked to approve it at
/// ollama.com, and nothing reports the approval, so an ACP host, which
/// takes a finished sign-in as signed in, does not offer it, and a TUI
/// following a daemon session asks for it only once the user says they
/// approved (`tui/daemon_login.rs`).
pub fn confirms_sign_in(auth: &str) -> bool {
    !matches!(
        resolve_auth_mode(auth).map(|(_, mode)| mode.auth_kind),
        Some(ProviderAuthKind::OllamaDeviceKey { .. })
    )
}

/// The auths `credentials` can use, whose models a session may switch to.
pub async fn available_auths(
    credentials: std::sync::Arc<dyn rho_providers::credentials::CredentialStore>,
) -> Vec<String> {
    rho_other_agents::read_worker::read_off_workers(move || {
        rho_providers::credentials::available_auth_modes(credentials.as_ref())
    })
    .await
    .unwrap_or_default()
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
