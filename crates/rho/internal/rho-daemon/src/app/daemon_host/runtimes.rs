//! The daemon's side of `rho/runtime/list`: the runtimes a session may run
//! on, whether the client's machine can run each, and the models a session
//! on each may run, as far as the daemon knows them without one.
//!
//! Rho's models are `rho/model/list`'s. Claude Code's are the list rho
//! ships, the CLI's default first, as `rho/model/list`'s `claude_cli`
//! offers them for a model setting. Antigravity lists its models only in a
//! session's config options, so they are the ones its last new session
//! offered, by a run or a `rho/model/refresh` probe, and unlisted before
//! one ([`rho_other_agents::antigravity_runtime::models`]). Devin's and Kiro's are
//! likewise the ones their last new session offered, by a run alone
//! ([`rho_other_agents::devin_runtime::models`], [`rho_other_agents::kiro_runtime::models`]).
//!
//! The options it lists for each ([`rho_other_agents::runtime_options`]) are the ones
//! a person chooses among those its agent offered its last new session, by
//! any run, unlisted before one; a session may name any its agent offers.
//! The permission modes it lists for each are a person's new session's
//! ([`super::sessions::new_session_modes`]). Devin's sign-in is the one
//! the last background `devin auth status` saw
//! ([`rho_other_agents::devin_runtime::auth::signed_out`]), and Kiro's the last
//! `kiro-cli whoami`'s ([`rho_other_agents::kiro_runtime::auth::signed_out`]).

use rho_protocol::{self as wire, ModelChoice, ModelRef, RpcError, RuntimeListParams};

use super::{
    runtime_installs::install_command,
    sessions::{new_session_modes, session_environment},
    settings::ConfigStore,
};
use rho_other_agents::{
    acp_runtime::{
        adapters::{AdapterFacts, ADAPTERS},
        seen_options::{SeenOptions, SeenOptionsCache},
    },
    agent_runtime::AgentRuntime,
    ambient::Ambient,
    claude_runtime::{auth::ClaudeAuthError, models::offered_models},
    cli_runtime::CliExecutable,
    runtime_options::RuntimeOptions,
};
use rho_sessions::app::session_events::runtime_model;

/// Answers `rho/runtime/list` for the client whose environment `params`
/// carries: every runtime, rho's first.
pub(super) async fn list(
    params: RuntimeListParams,
    settings: &ConfigStore,
) -> Result<wire::RuntimeListResponse, RpcError> {
    let ambient = session_environment(&params.environment)?;
    let mut modes = new_session_modes(settings, &ambient).await;
    let runtimes = AgentRuntime::ALL
        .into_iter()
        .map(|runtime| {
            let permission_modes = modes
                .remove(&runtime)
                .map(|modes| modes.into_iter().map(Into::into).collect());
            let program = executable(runtime, &ambient);
            let signed_out = match &program {
                Some(Ok(program)) if params.probe_sign_in => match runtime {
                    AgentRuntime::Devin => {
                        rho_other_agents::devin_runtime::auth::signed_out(program, &ambient)
                    }
                    AgentRuntime::Kiro => {
                        rho_other_agents::kiro_runtime::auth::signed_out(program, &ambient)
                    }
                    AgentRuntime::Rho | AgentRuntime::ClaudeCli | AgentRuntime::Antigravity => None,
                },
                _ => None,
            };
            let (unavailable, install) = match program.and_then(Result::err) {
                Some(Missing { why, install }) => (Some(why), install),
                None => (None, None),
            };
            let info = wire::RuntimeInfo::new(runtime.into(), unavailable, models(runtime))
                .with_install(install)
                .with_preview(runtime.is_preview())
                .with_signed_out(signed_out)
                .with_permission_modes(permission_modes);
            match options(runtime) {
                Some(options) => info.with_options(options),
                None => info,
            }
        })
        .collect();
    Ok(wire::RuntimeListResponse::new(runtimes))
}

/// Why `ambient`'s machine cannot run a session on `runtime`: its program
/// is missing. Signed out is not a reason: the agent signs in
/// itself, or its first turn says how, and the session
/// still opens.
pub(super) fn unavailable(runtime: AgentRuntime, ambient: &Ambient) -> Option<String> {
    Some(executable(runtime, ambient)?.err()?.why)
}

/// A runtime whose program cannot run.
struct Missing {
    /// Why, for a person.
    why: String,
    /// How to install it, where `rho/runtime/install` can
    /// ([`super::runtime_installs`]).
    install: Option<wire::RuntimeInstall>,
}

impl Missing {
    /// A program only a person can install.
    fn by_hand(why: impl ToString) -> Self {
        Self {
            why: why.to_string(),
            install: None,
        }
    }

    /// Claude Code's adapter. Installing it again would not bring the
    /// Node.js an installed one lacks.
    fn claude(missing: ClaudeAuthError) -> Self {
        let install = matches!(missing, ClaudeAuthError::BinaryMissing { .. })
            .then(|| install_command(AgentRuntime::ClaudeCli))
            .flatten()
            .map(wire::RuntimeInstall::new);
        Self {
            install,
            ..Self::by_hand(missing)
        }
    }
}

/// What the ACP adapter a session on `runtime` runs from `ambient` said,
/// once this process ran it; `None` for rho's own loop.
pub(in crate::app::daemon_host) fn adapter(
    runtime: AgentRuntime,
    ambient: &Ambient,
) -> Option<AdapterFacts> {
    ADAPTERS.known(executable(runtime, ambient)?.ok()?.path())
}

/// The program a session on `runtime` runs from `ambient`, found as its
/// turns find it, or why it is missing; `None` for rho's own loop.
fn executable(runtime: AgentRuntime, ambient: &Ambient) -> Option<Result<CliExecutable, Missing>> {
    let found = match runtime {
        AgentRuntime::Rho => return None,
        AgentRuntime::ClaudeCli => {
            rho_other_agents::claude_runtime::executable::resolve(ambient).map_err(Missing::claude)
        }
        AgentRuntime::Antigravity => {
            rho_other_agents::antigravity_runtime::executable::resolve(ambient)
                .map_err(Missing::by_hand)
        }
        AgentRuntime::Devin => {
            rho_other_agents::devin_runtime::executable::resolve(ambient).map_err(Missing::by_hand)
        }
        AgentRuntime::Kiro => {
            rho_other_agents::kiro_runtime::executable::resolve(ambient).map_err(Missing::by_hand)
        }
    };
    Some(found)
}

/// The models a session on `runtime` may run, as the daemon knows them
/// before one runs.
fn models(runtime: AgentRuntime) -> wire::RuntimeModels {
    match runtime {
        AgentRuntime::Rho => wire::RuntimeModels::ModelList,
        AgentRuntime::ClaudeCli => {
            // Named as the session's options name them, the CLI's default
            // included.
            let models = offered_models()
                .map(|(model, _)| {
                    let model = runtime_model(model);
                    ModelChoice {
                        model: runtime_ref(runtime, model),
                        label: model.to_owned(),
                        reasoning: None,
                    }
                })
                .collect();
            wire::RuntimeModels::Static {
                models,
                default: runtime_ref(runtime, runtime_model(None)),
            }
        }
        AgentRuntime::Antigravity => last_seen_models(
            runtime,
            &rho_other_agents::antigravity_runtime::models::CACHE,
            rho_other_agents::antigravity_runtime::models::MODEL_CONFIG_ID,
        ),
        AgentRuntime::Devin => last_seen_models(
            runtime,
            &rho_other_agents::devin_runtime::models::CACHE,
            rho_other_agents::devin_runtime::models::MODEL_CONFIG_ID,
        ),
        AgentRuntime::Kiro => last_seen_models(
            runtime,
            &rho_other_agents::kiro_runtime::models::CACHE,
            rho_other_agents::kiro_runtime::models::MODEL_CONFIG_ID,
        ),
    }
}

/// The models `runtime`'s agent offered the last new session in its select
/// `option`, kept in `cache`, or unlisted before one did.
fn last_seen_models(
    runtime: AgentRuntime,
    cache: &SeenOptionsCache,
    option: &str,
) -> wire::RuntimeModels {
    match cache.last_seen().and_then(|seen| seen.models(option)) {
        Some(seen) => wire::RuntimeModels::LastSeen {
            models: seen
                .models
                .into_iter()
                .map(|model| ModelChoice {
                    model: runtime_ref(runtime, &model.model),
                    label: model.name,
                    reasoning: None,
                })
                .collect(),
            default: runtime_ref(runtime, &seen.default),
            seen_at: seen.seen_at,
        },
        None => wire::RuntimeModels::Unlisted,
    }
}

/// The options a person chooses for a session on `runtime`, as its agent
/// offered them the last new session; `None` for rho's own loop, and
/// before any session showed them.
fn options(runtime: AgentRuntime) -> Option<wire::SeenRuntimeOptions> {
    let seen = last_seen_options(runtime)?;
    let options = rho_other_agents::runtime_options::person_options(runtime, &seen.options)
        .map(|option| {
            let values = option
                .values
                .into_iter()
                .map(|value| {
                    let wire = wire::RuntimeOptionValue::new(value.value, value.name);
                    match value.description {
                        Some(description) => wire.with_description(description),
                        None => wire,
                    }
                })
                .collect();
            let wire = wire::RuntimeOption::new(option.id, option.name, values, option.current);
            match option.description {
                Some(description) => wire.with_description(description),
                None => wire,
            }
        })
        .collect();
    Some(wire::SeenRuntimeOptions::new(options, seen.seen_at))
}

fn last_seen_options(runtime: AgentRuntime) -> Option<SeenOptions> {
    rho_other_agents::runtime_options::seen(runtime)?.last_seen()
}

/// Checks `options` for a session on `runtime`, against the options its
/// agent offered the last new session once one did
/// ([`rho_other_agents::runtime_options::check`]).
pub(super) fn check_runtime_options(
    runtime: AgentRuntime,
    options: &RuntimeOptions,
) -> Result<(), String> {
    if options.is_empty() {
        return Ok(());
    }
    let seen = last_seen_options(runtime);
    rho_other_agents::runtime_options::check(
        runtime,
        options,
        seen.as_ref().map(|seen| seen.options.as_slice()),
    )
    .map_err(|error| error.to_string())
}

/// Reads again the models of each runtime that lists them as last seen,
/// whose program `ambient`'s machine has, for a full `rho/model/refresh`.
/// A failure is logged and leaves the models last seen, as a provider's
/// failed list leaves the others.
pub(super) async fn refresh_models(ambient: &Ambient) {
    let refreshes = AgentRuntime::ALL.into_iter().map(|runtime| async move {
        match runtime {
            // Rho's are the provider lists the refresh fetches; Claude
            // Code's ship with rho. Devin's and Kiro's come from their runs
            // alone: a session opened just to list them would be a cloud
            // session of its own, or stay in the person's Kiro sessions.
            AgentRuntime::Rho
            | AgentRuntime::ClaudeCli
            | AgentRuntime::Devin
            | AgentRuntime::Kiro => {}
            AgentRuntime::Antigravity => {
                if unavailable(runtime, ambient).is_some() {
                    return;
                }
                if let Err(error) =
                    rho_other_agents::antigravity_runtime::models::probe(ambient).await
                {
                    tracing::warn!(target: "rho_coding_agent::app::daemon_host::runtimes", "could not list antigravity's models: {error}");
                }
            }
        }
    });
    futures_util::future::join_all(refreshes).await;
}

/// Checks that `model` is one a person may choose for sessions on
/// `runtime`, another than rho's: one its list carries, as
/// `rho/runtime/list` shows it. A runtime whose models the daemon does not
/// know yet takes any of its own, which its turn checks.
pub(super) fn check_listed_model(runtime: AgentRuntime, model: &ModelRef) -> Result<(), String> {
    if model_runtime(model) != runtime {
        return Err(format!(
            "{}/{} is not a model of {}",
            model.provider,
            model.model,
            runtime.display_name()
        ));
    }
    let listed = match models(runtime) {
        wire::RuntimeModels::Static { models, .. }
        | wire::RuntimeModels::LastSeen { models, .. } => models,
        // Nothing to check against before a run lists them: the turn that
        // runs the model refuses one the agent does not offer.
        wire::RuntimeModels::Unlisted => return Ok(()),
        wire::RuntimeModels::ModelList => Vec::new(),
        // `RuntimeModels` is non-exhaustive; a source this rho does not
        // build lists nothing.
        _ => Vec::new(),
    };
    if listed.iter().any(|choice| choice.model == *model) {
        return Ok(());
    }
    Err(format!(
        "{} does not list the model {}/{}; choose one rho/runtime/list shows for it",
        runtime.display_name(),
        model.provider,
        model.model
    ))
}

/// `model` of `runtime` as a session on it names it.
fn runtime_ref(runtime: AgentRuntime, model: &str) -> ModelRef {
    ModelRef {
        provider: runtime
            .model_provider()
            .expect("only an agent's runtime lists its models here")
            .to_owned(),
        model: model.to_owned(),
    }
}

/// The runtime that runs `model` (see [`AgentRuntime::of_model_provider`]).
pub(super) fn model_runtime(model: &ModelRef) -> AgentRuntime {
    AgentRuntime::of_model_provider(&model.provider)
}
