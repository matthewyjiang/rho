//! Setting up a session as it opens for `rho/session/new` with what the
//! session that starts it chose for the sessions it starts: its model,
//! permission mode and reasoning level, through the changes a person's
//! client would send, and the choice itself, which it keeps for the
//! sessions it starts in turn.

use rho_protocol::{self as wire, ErrorCode, RpcError};
use rho_sdk::ReasoningLevel;

use super::super::{
    acp_turns::AcpTurns,
    capabilities,
    new::{apply_started_mode, choice_refused, UNREADABLE_CHOICE},
    options::available_auths,
    started_agent::ClaudeModel,
};
use super::{invalid, setting_error, Change};
use crate::{
    agent::AgentRuntime,
    app::{
        daemon_host::runtimes,
        session_options::reasoning_from_wire,
        session_runtime::{SessionRuntime, StartedMode, StartedSessionDefaults},
    },
    config::Config,
    permission::PermissionMode,
};

/// Applies to `turns`, a new session on `engine`, another runtime than
/// rho's, that `choosing`'s choice applies to, what `chosen` holds, as a
/// person's changes would: its model, when chosen for `engine` (a model of
/// another runtime is not the agent's) and `model` takes it, then its
/// permission mode, and the choice itself, which the session keeps, so the
/// sessions its agent starts open with it too. Its reasoning level is the
/// agent's own, or its starter's: a chosen one is kept only for the
/// sessions it starts. A part the agent's runtime
/// refuses, as Supervised in a session nobody attends, or one this rho
/// cannot read, fails the open rather than run looser or on another model.
/// The agent checks the model as its first turn starts. A session its
/// client `asked` to open in a mode opened in it, which replaces the chosen
/// one; the choice is still kept.
pub(in super::super) fn set_up_started_agent_session(
    turns: &mut AcpTurns,
    engine: AgentRuntime,
    choosing: &rho_sdk::SessionId,
    chosen: wire::StartedSessionDefaults,
    model: AgentModel<'_>,
    asked: Option<PermissionMode>,
) -> Result<(), RpcError> {
    let Decoded {
        mode,
        runtime: chosen_runtime,
        reasoning,
    } = decode_choice(&chosen).map_err(|part| choice_refused(choosing, part, UNREADABLE_CHOICE))?;
    match (model, &chosen.model) {
        (AgentModel::Starters(starters), _) => {
            turns.follow_starter(starters).map_err(|error| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("could not keep the model of the session's starter: {error:#}"),
                )
            })?;
        }
        (AgentModel::Chosen, Some(model)) if chosen_runtime == engine => {
            let part = format!("on the model {}/{}", model.provider, model.model);
            turns
                .set_model(model.model.clone())
                .map_err(|error| choice_refused(choosing, &part, &format!("{error:#}")))?;
        }
        (AgentModel::Asked | AgentModel::Chosen, _) => {}
    }
    apply_started_mode(choosing, mode, asked, |mode| {
        turns.set_permission_mode(mode)
    })?;
    turns
        .keep_started_sessions(StartedSessionDefaults {
            permission_mode: mode.map(StartedMode::Known),
            runtime: chosen_runtime,
            model: chosen.model.map(Into::into),
            reasoning,
        })
        .map_err(|error| {
            choice_refused(
                choosing,
                "with the copy of the choice",
                &format!("{error:#}"),
            )
        })
}

/// Refuses `asked`, the model a client named for a new session on `engine`,
/// where [`Change::Model`] would be refused once an agent of another runtime
/// ran it: a model of another runtime, or a runtime whose sessions switch no
/// model. Like that change, it leaves a model the runtime does not list to
/// the agent, and ignores `auth`, as the runtime signs in itself. Rho's loop
/// checks its own as it resolves them. The refusal says what to send
/// instead, since an agent's `sessions` call may have named the model.
pub(in super::super) fn check_agent_model(
    engine: AgentRuntime,
    asked: &wire::SetupModel,
) -> Result<(), RpcError> {
    let Some(own) = engine.model_provider() else {
        return Ok(());
    };
    let wire::ModelRef { provider, model } = &asked.model;
    let refused = |why: String| {
        invalid(format!(
            "could not open the session on the model {provider}/{model}: {why}"
        ))
    };
    if runtimes::model_runtime(&asked.model) != engine {
        let runtime = engine.display_name();
        return Err(refused(format!(
            "it is not a model of {runtime}, which runs this session; leave `model` out for {runtime}'s default, or name one of its own as `{own}/<model>`"
        )));
    }
    match capabilities::unavailable(engine.into(), wire::SessionCapability::SwitchModel) {
        Some(why) => Err(refused(format!("{why}; leave `model` out"))),
        None => Ok(()),
    }
}

/// What model a new session on another runtime than rho's opens on.
#[derive(Clone, Copy, Debug)]
pub(in super::super) enum AgentModel<'a> {
    /// The one its client named in [`wire::SessionSetup::model`], which
    /// `new.rs` sets with what else the client asked for, in place of its
    /// starter's or a chosen one.
    Asked,
    /// The one its starter runs on, with its effort, in place of a chosen
    /// one.
    Starters(&'a ClaudeModel),
    /// The one its starter chose for the sessions it starts, if any, else
    /// the agent's own.
    Chosen,
}

/// A choice for the sessions a session starts, as this rho reads it.
struct Decoded {
    mode: Option<PermissionMode>,
    runtime: AgentRuntime,
    reasoning: Option<ReasoningLevel>,
}

/// What `chosen`, a choice for the sessions a session starts, holds; for
/// one this rho cannot read, the part of the session it would open, for
/// the refusal to name.
fn decode_choice(chosen: &wire::StartedSessionDefaults) -> Result<Decoded, &'static str /*part*/> {
    let mode = chosen
        .permission_mode
        .map(PermissionMode::try_from)
        .transpose()
        .map_err(|_| "in the permission mode")?;
    let runtime = chosen
        .runtime
        .map(AgentRuntime::try_from)
        .transpose()
        .map_err(|_| "on the runtime")?
        .unwrap_or_default();
    let reasoning = chosen
        .reasoning
        .map(|level| reasoning_from_wire(level).ok_or("at the reasoning level"))
        .transpose()?;
    Ok(Decoded {
        mode,
        runtime,
        reasoning,
    })
}

/// Who chose a change a new session opens with, which its refusal names.
#[derive(Clone, Copy)]
enum ChosenBy {
    /// The session that starts it, for the sessions it starts.
    Starter,
    /// Its client, in [`wire::SessionSetup::model`], whose refusal keeps
    /// its code, except that one that could not be applied is
    /// `SessionOpenFailed`.
    Client,
    /// Its client, in [`wire::SessionNewQuery::permission_mode`], refused
    /// as a mode the session's runtime does not take on another runtime
    /// is: `SessionOpenFailed`.
    ClientMode,
}

/// What model a new session opened on, which [`set_up_new_session`] keeps.
#[derive(Clone, Copy, Debug)]
pub(in super::super) enum NewModel<'a> {
    /// The one its client named in [`wire::SessionSetup::model`], which
    /// replaces a chosen one.
    Asked(&'a wire::SetupModel),
    /// The one its starter runs on ([`super::open::OpensOn::Starters`]),
    /// which it keeps as its own, so a reopen restores it, in place of a
    /// chosen one.
    Starters,
    /// The one its starter chose for the sessions it starts, if any, else
    /// the config's.
    Chosen,
}

/// Sets up `runtime`, a session opening for `rho/session/new`, before its
/// first turn, through the changes a person's client would send. `started`
/// is the session whose choice applies to it (see `new.rs`), with that
/// choice: its model, as a setup [`Change::Model`], unless its agent names
/// its own, then its permission mode, its reasoning level, at the nearest
/// the model takes unless its agent names its own or it runs on its
/// starter's model, and the choice itself, which the session keeps, so the
/// sessions it starts in turn open with it too. A
/// model its agent replaces, or a choice of another runtime, which its
/// `new` replaced with rho's loop, is kept for those sessions without
/// resolving it here. `new_model` says which model it runs on: one its
/// client asked for or its starter's own, as an agent with `session_model:
/// starter` opens on, replaces the chosen one, which it keeps only for the
/// sessions it starts. A mode its client `asked` for likewise replaces the
/// chosen one, as a [`Change::PermissionMode`]. When a part
/// changed its own settings, it keeps them, so a reopen restores them. A
/// part it cannot take fails the open, naming it, rather than leave the
/// session on the config's: the mode a person chose may be stricter. With
/// nothing chosen or asked, it changes and keeps nothing, as any new
/// session.
pub(in super::super) async fn set_up_new_session(
    runtime: &mut SessionRuntime,
    config: &Config,
    started: Option<(&rho_sdk::SessionId, wire::StartedSessionDefaults)>,
    new_model: NewModel<'_>,
    asked: Option<PermissionMode>,
) -> Result<(), RpcError> {
    let (choosing, chosen) = match started {
        Some((choosing, chosen)) => (Some(choosing), chosen),
        None => (None, wire::StartedSessionDefaults::default()),
    };
    let nothing_to_set = match new_model {
        NewModel::Chosen => chosen == wire::StartedSessionDefaults::default() && asked.is_none(),
        NewModel::Asked(_) | NewModel::Starters => false,
    };
    if nothing_to_set {
        return Ok(());
    }
    // A part the starting session chose fails the open naming that choice;
    // the model the client asked for keeps its refusal's code, except that
    // one that could not be applied, as when its prompt file is broken,
    // fails the open as it does under an agent that names no model, which
    // opens on it directly.
    let refused = |part: &str, by: ChosenBy, error: RpcError| match (by, choosing) {
        (ChosenBy::Starter, Some(choosing)) => RpcError::new(
            ErrorCode::SessionOpenFailed,
            format!(
                "could not open the session {part} chosen for the sessions {choosing} starts: {}",
                error.message
            ),
        ),
        (ChosenBy::ClientMode, _) => RpcError::new(
            ErrorCode::SessionOpenFailed,
            format!("could not open the session {part}: {}", error.message),
        ),
        (ChosenBy::Client, _) | (ChosenBy::Starter, None) => {
            let message = format!("could not open the session {part}: {}", error.message);
            match error.error_code() {
                Some(ErrorCode::InternalError) => {
                    RpcError::new(ErrorCode::SessionOpenFailed, message)
                }
                _ => RpcError { message, ..error },
            }
        }
    };
    let Decoded {
        mode,
        runtime: chosen_runtime,
        reasoning,
    } = decode_choice(&chosen).map_err(|part| {
        refused(
            part,
            ChosenBy::Starter,
            RpcError::new(ErrorCode::SessionOpenFailed, UNREADABLE_CHOICE),
        )
    })?;
    let model = chosen.model;
    let mut changes = Vec::new();
    // Kept as the choosing session checked it, for the sessions this one
    // starts, but not applied here: a choice of another runtime, as this
    // session runs on rho's loop because its `new` named its own runtime,
    // agent or model (see `new.rs`), or a model its agent replaces with its
    // own or the one its starter runs on, which therefore must not fail it
    // when it no longer resolves.
    let on_model =
        |model: &wire::ModelRef| format!("on the model {}/{}", model.provider, model.model);
    let kept = match (chosen_runtime, &model, new_model) {
        (
            on @ (AgentRuntime::ClaudeCli
            | AgentRuntime::Antigravity
            | AgentRuntime::Devin
            | AgentRuntime::Kiro),
            ..,
        ) => Some(format!("on {}", on.display_name())),
        (AgentRuntime::Rho, Some(model), NewModel::Starters) => Some(on_model(model)),
        (AgentRuntime::Rho, Some(model), NewModel::Asked(_) | NewModel::Chosen)
            if runtime.agent_pins_model() =>
        {
            Some(on_model(model))
        }
        (AgentRuntime::Rho, ..) => None,
    };
    if let Some(part) = kept {
        runtime
            .set_started_session_runtime(chosen_runtime, model.map(Into::into))
            .map_err(|error| refused(&part, ChosenBy::Starter, setting_error(error)))?;
    } else if let Some(model) = model {
        let part = format!("on the model {}/{}", model.provider, model.model);
        // The client's own pick replaces the starting session's.
        match new_model {
            NewModel::Chosen => {
                let switch = Change::Model {
                    model: model.clone(),
                    auth: None,
                    setup: true,
                };
                changes.push((part.clone(), ChosenBy::Starter, switch));
            }
            NewModel::Asked(_) | NewModel::Starters => {}
        }
        changes.push((
            part,
            ChosenBy::Starter,
            Change::StartedSessionRuntime {
                runtime: AgentRuntime::Rho,
                model: Some(model),
            },
        ));
    }
    let in_mode = |mode: PermissionMode| format!("in the permission mode {}", mode.as_str());
    // The mode its client asked for runs in place of the chosen one, which
    // it keeps for the sessions it starts all the same.
    let runs_in = match (asked, mode) {
        (Some(asked), _) => Some((ChosenBy::ClientMode, asked)),
        (None, chosen) => chosen.map(|mode| (ChosenBy::Starter, mode)),
    };
    if let Some((by, mode)) = runs_in {
        changes.push((in_mode(mode), by, Change::PermissionMode(mode)));
    }
    if let Some(mode) = mode {
        changes.push((
            in_mode(mode),
            ChosenBy::Starter,
            Change::StartedSessionPermissionMode(Some(mode)),
        ));
    }
    let level_refused = |level, error| {
        refused(
            &format!("at the reasoning level {level}"),
            ChosenBy::Starter,
            setting_error(error),
        )
    };
    // The chosen level is kept for the sessions this one starts.
    if let Some(level) = reasoning {
        runtime
            .set_started_session_reasoning(Some(level))
            .map_err(|error| level_refused(level, error))?;
    }
    // It runs at it too, at the nearest level the model it opens on takes,
    // once that model is set below, unless its agent names its own level,
    // or it runs on its starter's model, and so reasons as its starter does.
    let runs_at = reasoning
        .filter(|_| !runtime.agent_pins_reasoning() && !matches!(new_model, NewModel::Starters));
    if let NewModel::Asked(asked) = new_model {
        // As the client would switch it, so an agent that names its own
        // model runs this one too.
        let switch = Change::Model {
            model: asked.model.clone(),
            auth: asked.auth.clone(),
            setup: true,
        };
        let part = format!(
            "on the model {}/{}",
            asked.model.provider, asked.model.model
        );
        changes.insert(0, (part, ChosenBy::Client, switch));
    }
    // A session on its starter's model keeps it as its own all the same.
    let mut changed = matches!(new_model, NewModel::Starters) || !changes.is_empty();
    if !changes.is_empty() {
        let auths = available_auths(runtime.credentials()).await;
        for (part, by, change) in changes {
            change
                .apply(runtime, config, &auths)
                .await
                .map_err(|error| refused(&part, by, error))?;
        }
    }
    if let Some(level) = runs_at {
        changed |= runtime
            .set_reasoning_level_nearest(level, config)
            .map_err(|error| level_refused(level, error))?;
    }
    if !changed {
        // Only what it keeps without applying was chosen, or a level its
        // model has no reasoning to take: none of the session's own
        // settings changed, so it goes on following the config.
        return Ok(());
    }
    runtime.keep_settings().map_err(|error| {
        RpcError::new(
            ErrorCode::InternalError,
            format!("could not save the session's settings: {error:#}"),
        )
    })
}
