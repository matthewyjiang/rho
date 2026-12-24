//! The typed subset of the Chrome DevTools Protocol that rho uses.
//!
//! Each command is a struct of its parameters that implements [`Command`];
//! each event implements [`EventKind`]. Field names follow the protocol's
//! camelCase on the wire. The protocol itself is documented at
//! <https://chromedevtools.github.io/devtools-protocol/>.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub mod accessibility;
pub mod browser;
pub mod dom;
pub mod dom_snapshot;
pub mod emulation;
pub mod fetch;
pub mod input;
pub mod log;
pub mod network;
pub mod page;
pub mod runtime;
pub mod target;

/// A CDP command. The implementor holds the command's parameters and
/// serializes to the protocol's `params` object; `Response` decodes its
/// `result`.
pub trait Command: Serialize {
    /// The protocol method, such as `Page.navigate`.
    const METHOD: &'static str;
    type Response: DeserializeOwned;
}

/// A CDP event: the implementor decodes the event's `params`.
pub trait EventKind: DeserializeOwned {
    /// The protocol method, such as `Page.loadEventFired`.
    const METHOD: &'static str;
}

/// The result of a command that returns nothing.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Empty {}

macro_rules! id_type {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl From<&str> for $name {
            fn from(id: &str) -> Self {
                Self(id.to_owned())
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

id_type!(
    /// A target, such as a tab.
    TargetId
);
id_type!(
    /// A flattened session attached to one target.
    SessionId
);
id_type!(
    /// An isolated browser context: its own cookies, storage and cache.
    BrowserContextId
);
id_type!(
    /// A frame within a page.
    FrameId
);
id_type!(
    /// A node of a page's accessibility tree.
    AxNodeId
);

/// A DOM node, stable for as long as the node exists. A tab that loads a
/// new document can reuse the numbers, since the new document may render
/// in a new process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BackendNodeId(pub i64);
