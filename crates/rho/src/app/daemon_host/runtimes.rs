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

use rho_protocol::{self as wire, ModelChoice, ModelRef, RpcError, RuntimeListParams};

use super::sessions::session_environment;
use crate::{
    acp_runtime::{
        adapters::{AdapterFacts, ADAPTERS},
        seen_models::SeenModelsCache,
    },
    agent::AgentRuntime,
    app::session_events::runtime_model,
    claude_runtime::models::offered_models,
    cli_runtime::CliExecutable,
    session_environment::Ambient,
};

/// Answers `rho/runtime/list` for the client whose environment `params`
/// carries: every runtime, rho's first.
pub(super) fn list(params: RuntimeListParams) -> Result<wire::RuntimeListResponse, RpcError> {
    let ambient = session_environment(&params.environment)?;
    let runtimes = AgentRuntime::ALL
        .into_iter()
        .map(|runtime| {
            wire::RuntimeInfo::new(
                runtime.into(),
                unavailable(runtime, &ambient),
                models(runtime),
            )
        })
        .collect();
    Ok(wire::RuntimeListResponse::new(runtimes))
}

/// Why `ambient`'s machine cannot run a session on `runtime`: its program
/// is not on the `PATH`. Signed out is not a reason: the agent signs in
/// itself, and its first turn says so.
pub(super) fn unavailable(runtime: AgentRuntime, ambient: &Ambient) -> Option<String> {
    executable(runtime, ambient)?.err()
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
                    }
                })
                .collect();
            wire::RuntimeModels::Static {
                models,
                default: runtime_ref(runtime, runtime_model(None)),
            }
        }
        AgentRuntime::Antigravity | AgentRuntime::Devin => {
            match last_seen_cache(runtime).and_then(SeenModelsCache::last_seen) {
                Some(seen) => wire::RuntimeModels::LastSeen {
                    models: seen
                        .models
                        .into_iter()
                        .map(|model| ModelChoice {
                            model: runtime_ref(runtime, &model.model),
                            label: model.name,
                        })
                        .collect(),
                    default: runtime_ref(runtime, &seen.default),
                    seen_at: seen.seen_at,
                },
                None => wire::RuntimeModels::Unlisted,
            }
        }
    }
}

/// Where `runtime` keeps the models its agent's sessions last offered, for
/// a runtime that lists its models as last seen.
fn last_seen_cache(runtime: AgentRuntime) -> Option<&'static SeenModelsCache> {
    match runtime {
        AgentRuntime::Rho | AgentRuntime::ClaudeCli => None,
        AgentRuntime::Antigravity => Some(&crate::antigravity_runtime::models::CACHE),
        AgentRuntime::Devin => Some(&crate::devin_runtime::models::CACHE),
    }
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
/// know yet takes none, so its sessions open on its own default.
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
        wire::RuntimeModels::ModelList | wire::RuntimeModels::Unlisted => Vec::new(),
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

/// The runtime that runs `model`: an agent's runtime for the provider it
/// names its models under, which no custom provider may take, else rho's.
pub(super) fn model_runtime(model: &ModelRef) -> AgentRuntime {
    AgentRuntime::ALL
        .into_iter()
        .find(|runtime| runtime.model_provider() == Some(model.provider.as_str()))
        .unwrap_or(AgentRuntime::Rho)
}
