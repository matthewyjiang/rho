//! The options an agent of another runtime than rho's opens its session
//! with: values of the ACP select config options the agent offers a new
//! session, by option id, such as Devin's `platform: macos`.
//!
//! An agent definition names them (`options:`), and so do a client's
//! `rho/session/new` and `SessionChange::RuntimeOptions`, and the
//! `sessions` tool's `new`. Every run of the agent sets them after its
//! policy's own choices (`acp_runtime::handshake`), so a resumed session
//! gets them again; an option nobody set is never sent, and the agent's
//! own default applies.
//!
//! The options a run's model and permission mode set are not among them:
//! the select the runtime names its models in ([`model_option`]), and any
//! of ACP category `model` or `mode`. Choose those with the model and the
//! permission mode, which fence the run.

use std::collections::BTreeMap;

use agent_client_protocol::v1::schema::{SessionConfigOption, SessionConfigOptionCategory};
use serde::{Deserialize, Serialize};

use crate::{
    acp_runtime::seen_options::{SeenOptionsCache, SelectOption},
    agent_runtime::AgentRuntime,
};

/// Option values by option id, for options the agent offers; its first
/// turn checks the values against what it offers then.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RuntimeOptions(BTreeMap<String, String>);

impl RuntimeOptions {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Each option's id and value, by id.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(id, value)| (id.as_str(), value.as_str()))
    }

    /// The option ids, as an error names them: `` `platform`, `repos` ``.
    pub fn named(&self) -> String {
        self.0
            .keys()
            .map(|id| format!("`{id}`"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl From<BTreeMap<String, String>> for RuntimeOptions {
    fn from(options: BTreeMap<String, String>) -> Self {
        Self(options)
    }
}

impl From<RuntimeOptions> for BTreeMap<String, String> {
    fn from(options: RuntimeOptions) -> Self {
        options.0
    }
}

/// The select option `runtime`'s model is, which a run sets from its
/// model; `None` for rho's own loop.
pub(crate) fn model_option(runtime: AgentRuntime) -> Option<&'static str> {
    match runtime {
        AgentRuntime::Rho => None,
        AgentRuntime::ClaudeCli => Some(crate::claude_runtime::models::MODEL_CONFIG_ID),
        AgentRuntime::Antigravity => Some(crate::antigravity_runtime::models::MODEL_CONFIG_ID),
        AgentRuntime::Devin => Some(crate::devin_runtime::models::MODEL_CONFIG_ID),
        AgentRuntime::Kiro => Some(crate::kiro_runtime::models::MODEL_CONFIG_ID),
    }
}

/// Where `runtime` keeps the options its agent last offered a new session;
/// `None` for rho's own loop.
pub fn seen(runtime: AgentRuntime) -> Option<&'static SeenOptionsCache> {
    match runtime {
        AgentRuntime::Rho => None,
        AgentRuntime::ClaudeCli => Some(&crate::claude_runtime::models::OPTIONS_CACHE),
        AgentRuntime::Antigravity => Some(&crate::antigravity_runtime::models::CACHE),
        AgentRuntime::Devin => Some(&crate::devin_runtime::models::CACHE),
        AgentRuntime::Kiro => Some(&crate::kiro_runtime::models::CACHE),
    }
}

/// The options `runtime`'s agent offers that a session may set, among
/// `offered`, the select options a new session showed: all but those its
/// model and permission mode set.
pub(crate) fn settable(
    runtime: AgentRuntime,
    offered: &[SessionConfigOption],
) -> impl Iterator<Item = SelectOption> + '_ {
    offered
        .iter()
        .filter_map(SelectOption::read)
        .filter(move |option| reserved(runtime, &option.id, option.category.as_ref()).is_ok())
}

/// The settable options of `runtime`'s agent among `offered` that a person
/// chooses, which `rho/runtime/list` lists: all of them for Claude Code and
/// Antigravity, Devin's [`crate::devin_runtime::models::PERSON_OPTIONS`], and
/// Kiro's [`crate::kiro_runtime::models::PERSON_OPTIONS`].
/// A session may still name any settable one ([`check`]).
pub fn person_options(
    runtime: AgentRuntime,
    offered: &[SessionConfigOption],
) -> impl Iterator<Item = SelectOption> + '_ {
    settable(runtime, offered).filter(move |option| person_option(runtime, &option.id))
}

/// Also applies before a runtime has advertised any choices on this host.
pub(crate) fn person_option(runtime: AgentRuntime, id: &str) -> bool {
    if reserved(runtime, id, None).is_err() {
        return false;
    }
    match runtime {
        AgentRuntime::Rho => false,
        AgentRuntime::ClaudeCli | AgentRuntime::Antigravity => true,
        AgentRuntime::Devin => crate::devin_runtime::models::PERSON_OPTIONS.contains(&id),
        AgentRuntime::Kiro => crate::kiro_runtime::models::PERSON_OPTIONS.contains(&id),
    }
}

/// Why options are refused for a session on a runtime. Its message names
/// the option.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RuntimeOptionError {
    #[error("rho's own loop takes no runtime options ({options}); they are for Claude Code, Antigravity and Devin")]
    OnRho { options: String },
    #[error("`{id}` is {agent}'s model, which the session's model sets; choose the model instead")]
    Model { agent: &'static str, id: String },
    #[error("`{id}` is {agent}'s permission mode, which the session's permission mode sets; change that instead")]
    PermissionMode { agent: &'static str, id: String },
    #[error(
        "`{id}` is a choice about your data in {agent}, which rho never sets; change it in {agent}"
    )]
    PersonsOwn { agent: &'static str, id: String },
    #[error("{agent} offers no option `{id}`; it offers {offered}")]
    Unknown {
        agent: &'static str,
        id: String,
        /// The settable option ids, as `` `a`, `b` ``, or `none`.
        offered: String,
    },
    #[error("{agent}'s option `{id}` is not a select, which rho can't set")]
    NotSelect { agent: &'static str, id: String },
}

/// Checks `options` for a session on `runtime`, against `offered`, the
/// select options its agent showed the last new session, when the daemon
/// has seen them; without them only what the runtime itself rules out is
/// refused. Their values are the first turn's to check, against what the
/// agent offers then, which may have grown since, as a repository added to
/// a Devin org does; that turn names the values the agent takes. So is an
/// option not seen that the agent offers only on some models.
pub fn check(
    runtime: AgentRuntime,
    options: &RuntimeOptions,
    offered: Option<&[SessionConfigOption]>,
) -> Result<(), RuntimeOptionError> {
    if options.is_empty() {
        return Ok(());
    }
    if runtime == AgentRuntime::Rho {
        return Err(RuntimeOptionError::OnRho {
            options: options.named(),
        });
    }
    let agent = runtime.display_name();
    for (id, _) in options.iter() {
        reserved(runtime, id, None)?;
        let Some(offered) = offered else {
            continue;
        };
        let Some(option) = offered.iter().find(|option| option.id.to_string() == id) else {
            if depends_on_model(runtime, id) {
                continue;
            }
            let ids = settable(runtime, offered)
                .map(|option| format!("`{}`", option.id))
                .collect::<Vec<_>>();
            return Err(RuntimeOptionError::Unknown {
                agent,
                id: id.to_owned(),
                offered: match ids.is_empty() {
                    true => "none".to_owned(),
                    false => ids.join(", "),
                },
            });
        };
        reserved(runtime, id, option.category.as_ref())?;
        if SelectOption::read(option).is_none() {
            return Err(RuntimeOptionError::NotSelect {
                agent,
                id: id.to_owned(),
            });
        }
    }
    Ok(())
}

/// Whether `runtime`'s agent offers option `id` only on some models.
pub(crate) fn depends_on_model(runtime: AgentRuntime, id: &str) -> bool {
    match runtime {
        AgentRuntime::Rho
        | AgentRuntime::ClaudeCli
        | AgentRuntime::Antigravity
        | AgentRuntime::Devin => false,
        AgentRuntime::Kiro => crate::kiro_runtime::models::OPTIONS_BY_MODEL.contains(&id),
    }
}

/// Whether `runtime`'s runs set option `id` from the permission mode, for
/// an option its agent offers without the category that would say so.
fn mode_option(runtime: AgentRuntime, id: &str) -> bool {
    match runtime {
        AgentRuntime::Rho
        | AgentRuntime::ClaudeCli
        | AgentRuntime::Antigravity
        | AgentRuntime::Devin => false,
        AgentRuntime::Kiro => crate::kiro_runtime::models::MODE_OPTIONS.contains(&id),
    }
}

/// Whether option `id` of `runtime`'s agent is a choice about the person's
/// data, which rho never sets.
fn persons_own(runtime: AgentRuntime, id: &str) -> bool {
    match runtime {
        AgentRuntime::Rho
        | AgentRuntime::ClaudeCli
        | AgentRuntime::Antigravity
        | AgentRuntime::Devin => false,
        AgentRuntime::Kiro => id == crate::kiro_runtime::models::CONTENT_COLLECTION,
    }
}

/// Refuses option `id` of `runtime`'s agent, of `category`, when it is no
/// runtime option: the session's model or permission mode sets it.
fn reserved(
    runtime: AgentRuntime,
    id: &str,
    category: Option<&SessionConfigOptionCategory>,
) -> Result<(), RuntimeOptionError> {
    let agent = runtime.display_name();
    let id = id.to_owned();
    if model_option(runtime) == Some(id.as_str())
        || category == Some(&SessionConfigOptionCategory::Model)
    {
        return Err(RuntimeOptionError::Model { agent, id });
    }
    if category == Some(&SessionConfigOptionCategory::Mode) || mode_option(runtime, &id) {
        return Err(RuntimeOptionError::PermissionMode { agent, id });
    }
    if persons_own(runtime, &id) {
        return Err(RuntimeOptionError::PersonsOwn { agent, id });
    }
    Ok(())
}

#[cfg(test)]
#[path = "runtime_options_tests.rs"]
mod tests;
