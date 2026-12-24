//! The models an ACP agent offers, as its sessions last showed them, so a
//! client can pick one before a session on its runtime runs.
//!
//! Some agents name their models only in a select option of a session
//! (agy's `model`, Devin's `devin_version`), which the runtime's
//! [`super::seen_options::SeenOptionsCache`] keeps with the rest.

use agent_client_protocol::v1::schema::SessionConfigOption;

use super::seen_options::SelectOption;

/// An agent's models as one session offered them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SeenModels {
    pub(crate) models: Vec<SeenModel>,
    /// The model the session was on before Rho chose one, which a new
    /// session opens on.
    pub(crate) default: String,
    /// Unix seconds.
    pub(crate) seen_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SeenModel {
    /// The option's value, the id a session takes.
    pub(crate) model: String,
    /// The agent's name for it.
    pub(crate) name: String,
}

impl SeenModels {
    /// The models in `options`' select `option`, grouped or not; `None`
    /// without one.
    pub(crate) fn from_options(
        options: &[SessionConfigOption],
        option: &str,
        seen_at: u64,
    ) -> Option<Self> {
        let select = options
            .iter()
            .filter(|candidate| candidate.id.0.as_ref() == option)
            .find_map(SelectOption::read)?;
        Some(Self {
            models: select
                .values
                .into_iter()
                .map(|value| SeenModel {
                    model: value.value,
                    name: value.name,
                })
                .collect(),
            default: select.current,
            seen_at,
        })
    }
}

#[cfg(test)]
#[path = "seen_models_tests.rs"]
mod tests;
