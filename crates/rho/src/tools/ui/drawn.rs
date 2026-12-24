//! Which of Rho's own components the clients of a session draw. A client
//! refuses a whole surface over one component it doesn't know, so the `ui`
//! tool neither teaches nor shows what one of them lacks.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, LazyLock, Mutex},
};

use rho_a2ui::{Catalog, Express};
use serde_json::Value;

use super::host::{express_prompt, prompt};

/// Drawn by every client that draws surfaces, even one that names no
/// component.
const ALWAYS: &str = "Collapsible";

/// The components of the Rho catalog a client draws.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Drawn(BTreeSet<&'static str>);

impl Drawn {
    /// All that this build knows, which its terminal draws.
    pub(crate) fn every_component() -> Self {
        let names = Catalog::rho().components().keys();
        Self(names.map(String::as_str).collect())
    }

    /// What a client that names `components` draws. A name this build
    /// doesn't know is of a later one.
    pub(crate) fn by_client(components: BTreeSet<String>) -> Self {
        let Self(mut every) = Self::every_component();
        every.retain(|name| *name == ALWAYS || components.contains(*name));
        Self(every)
    }

    /// What both draw.
    pub(super) fn and(self, other: Self) -> Self {
        Self(self.0.intersection(&other.0).copied().collect())
    }

    /// The A2UI Express notation with only these components of Rho's.
    pub(super) fn notation(&self) -> Arc<str> {
        static NOTATIONS: LazyLock<Mutex<BTreeMap<Drawn, Arc<str>>>> =
            LazyLock::new(Mutex::default);
        let mut notations = NOTATIONS.lock().expect("notations");
        let notation = notations.entry(self.clone()).or_insert_with(|| {
            if *self == Self::every_component() {
                return express_prompt().into();
            }
            let names: Vec<&str> = self.0.iter().copied().collect();
            let own = Catalog::rho()
                .keep_components(&names)
                .expect("no component of the Rho catalog refers to another");
            let express = Express::with_default(Catalog::basic().clone(), vec![own])
                .expect("the basic catalog and a part of the Rho one compile together");
            prompt(&express).into()
        });
        Arc::clone(notation)
    }

    /// Why a surface of `messages` can't be shown, if it uses one of Rho's
    /// components that is not drawn.
    pub(super) fn refuses(&self, messages: &[Value]) -> Option<String> {
        let Self(every) = Self::every_component();
        let used: BTreeSet<&str> = messages
            .iter()
            .filter_map(Value::as_object)
            .flat_map(|message| message.values())
            .filter_map(|body| body.get("components")?.as_array())
            .flatten()
            .filter_map(|component| component.get("component")?.as_str())
            .collect();
        let missing: Vec<String> = every
            .iter()
            .filter(|name| used.contains(*name) && !self.0.contains(*name))
            .map(|name| format!("`{name}`"))
            .collect();
        (!missing.is_empty()).then(|| {
            format!(
                "the user's client can't draw {}; use other components",
                missing.join(", ")
            )
        })
    }
}

impl From<Drawn> for BTreeSet<String> {
    fn from(Drawn(names): Drawn) -> Self {
        names.into_iter().map(str::to_owned).collect()
    }
}

#[cfg(test)]
#[path = "drawn_tests.rs"]
mod tests;
