//! The daemon's side of `rho/runtime/list`: the runtimes a session may run
//! on, whether the client's machine can run each, and the models a session
//! on each may run, as far as the daemon knows them without one.
//!
//! Rho's models are `rho/model/list`'s. Claude Code's are the list rho
//! ships, the CLI's default first, as `rho/model/list`'s `claude_cli`
//! offers them for a model setting. Antigravity lists its models only in a
//! session's config options, so they are the ones its last new session
//! offered, by a run or a `rho/model/refresh` probe, and unlisted before
//! one ([`crate::antigravity_runtime::models`]). Devin's are likewise the
//! ones its last new session offered, by a run alone
//! ([`crate::devin_runtime::models`]).
//!
//! The options it lists for each ([`crate::runtime_options`]) are the ones
//! a person chooses among those its agent offered its last new session, by
//! any run, unlisted before one; a session may name any its agent offers.
//! The permission modes it lists for each are a person's new session's
//! ([`super::sessions::new_session_modes`]). Devin's sign-in is the one
//! the last background `devin auth status` saw
//! ([`crate::devin_runtime::auth::signed_out`]).

use rho_protocol::{self as wire, ModelChoice, ModelRef, RpcError, RuntimeListParams};

use super::{
    sessions::{new_session_modes, session_environment},
    settings::ConfigStore,
};
use crate::{
    acp_runtime::{
        adapters::{AdapterFacts, ADAPTERS},
        seen_options::{SeenOptions, SeenOptionsCache},
    },
    agent::AgentRuntime,
    app::session_events::runtime_model,
    claude_runtime::models::offered_models,
    cli_runtime::CliExecutable,
    runtime_options::RuntimeOptions,
    session_environment::Ambient,
};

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
            let signed_out = signed_out(runtime, program.as_ref(), &ambient);
            let info = wire::RuntimeInfo::new(
                runtime.into(),
                program.and_then(Result::err),
                models(runtime),
            )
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
/// is not on the `PATH`. Signed out is not a reason: the agent signs in
/// itself, or its first turn says how ([`signed_out`]), and the session
/// still opens.
pub(super) fn unavailable(runtime: AgentRuntime, ambient: &Ambient) -> Option<String> {
    executable(runtime, ambient)?.err()
}

/// Why a session on `runtime`, running `program` from `ambient`, would
/// refuse its turns until a person signs in, as last seen without waiting:
/// only Devin's, whose CLI signs in only through rho's TUI or a shell.
/// Claude Code and Antigravity sign in from their own first turn.
fn signed_out(
    runtime: AgentRuntime,
    program: Option<&Result<CliExecutable, String>>,
    ambient: &Ambient,
) -> Option<String> {
    match runtime {
        AgentRuntime::Devin => {
            crate::devin_runtime::auth::signed_out(program?.as_ref().ok()?, ambient)
        }
        AgentRuntime::Rho | AgentRuntime::ClaudeCli | AgentRuntime::Antigravity => None,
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

/// The program a session on `runtime` runs, found on `ambient`'s `PATH` as
/// its turns find it, or why it is missing; `None` for rho's own loop.
fn executable(runtime: AgentRuntime, ambient: &Ambient) -> Option<Result<CliExecutable, String>> {
    let found = match runtime {
        AgentRuntime::Rho => return None,
        AgentRuntime::ClaudeCli => crate::claude_runtime::executable::resolve(ambient)
            .map_err(|missing| missing.to_string()),
        AgentRuntime::Antigravity => crate::antigravity_runtime::executable::resolve(ambient)
            .map_err(|missing| missing.to_string()),
        AgentRuntime::Devin => crate::devin_runtime::executable::resolve(ambient)
            .map_err(|missing| missing.to_string()),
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
            &crate::antigravity_runtime::models::CACHE,
            crate::antigravity_runtime::models::MODEL_CONFIG_ID,
        ),
        AgentRuntime::Devin => last_seen_models(
            runtime,
            &crate::devin_runtime::models::CACHE,
            crate::devin_runtime::models::MODEL_CONFIG_ID,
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
    let options = crate::runtime_options::person_options(runtime, &seen.options)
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
    crate::runtime_options::seen(runtime)?.last_seen()
}

/// Checks `options` for a session on `runtime`, against the options its
/// agent offered the last new session once one did
/// ([`crate::runtime_options::check`]).
pub(super) fn check_runtime_options(
    runtime: AgentRuntime,
    options: &RuntimeOptions,
) -> Result<(), String> {
    if options.is_empty() {
        return Ok(());
    }
    let seen = last_seen_options(runtime);
    crate::runtime_options::check(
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
            // Code's ship with rho. Devin's come from its runs alone: each
            // session it opens is a cloud session of its own.
            AgentRuntime::Rho | AgentRuntime::ClaudeCli | AgentRuntime::Devin => {}
            AgentRuntime::Antigravity => {
                if unavailable(runtime, ambient).is_some() {
                    return;
                }
                if let Err(error) = crate::antigravity_runtime::models::probe(ambient).await {
                    tracing::warn!("could not list antigravity's models: {error}");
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
