//! What rho learned of each ACP adapter it ran, from its `initialize`, for
//! the life of the process: a daemon's, whose sessions start an adapter
//! process every turn. Keyed by the adapter's executable path; the version
//! the adapter reports tells an upgrade in place, such as through a mise
//! shim whose path stays the same.
//!
//! Two things use it:
//! - A run of an adapter that answered v1 to v2 starts on v1, rather than
//!   paying a second process every turn ([`Adapters::start_on`]). When the
//!   adapter then reports another version, the next run tries v2 again.
//! - A daemon session tells its clients whether its adapter takes images
//!   before a turn finds out ([`Adapters::known`]).

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

use super::policy::AcpProtocol;

/// The process's adapters.
pub(crate) static ADAPTERS: LazyLock<Adapters> = LazyLock::new(Adapters::default);

#[derive(Default)]
pub(crate) struct Adapters(Mutex<HashMap<PathBuf, Learned>>);

/// What one adapter said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Learned {
    /// It answered v1 to v2.
    v1_only: Option<VersionSeen>,
    /// What its last `initialize` said; `None` before one answered.
    said: Option<AdapterFacts>,
}

/// The version (`agentInfo.version`) a v1-only adapter reported.
#[derive(Clone, Debug, PartialEq, Eq)]
enum VersionSeen {
    /// Its v1 `initialize` has not answered yet.
    Pending,
    At(Option<String>),
}

/// What an adapter's last `initialize` said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AdapterFacts {
    /// The protocol it answered on.
    pub(crate) protocol: AcpProtocol,
    /// It takes image content blocks in prompts.
    pub(crate) images: bool,
}

/// One adapter's entry in a cache: where a run tells what the adapter
/// said.
#[derive(Clone, Copy)]
pub(super) struct Adapter<'a> {
    pub(super) cache: &'a Adapters,
    pub(super) path: &'a Path,
}

impl Adapter<'_> {
    pub(super) fn spoke_v1(self) {
        self.cache.spoke_v1(self.path);
    }

    pub(super) fn initialized(self, protocol: AcpProtocol, version: Option<String>, images: bool) {
        self.cache.initialized(self.path, protocol, version, images);
    }
}

impl Adapters {
    /// The protocol a run of the adapter at `path` starts on when its
    /// policy asks `asked`: v1 for one known to answer v1 to v2.
    pub(super) fn start_on(&self, path: &Path, asked: AcpProtocol) -> AcpProtocol {
        let v1_only = self
            .lock()
            .get(path)
            .is_some_and(|learned| learned.v1_only.is_some());
        match asked {
            AcpProtocol::V2 if v1_only => AcpProtocol::V1,
            asked => asked,
        }
    }

    /// The adapter at `path` answered v1 to v2; its version comes with the
    /// v1 `initialize` that follows.
    pub(super) fn spoke_v1(&self, path: &Path) {
        self.lock().entry(path.to_owned()).or_default().v1_only = Some(VersionSeen::Pending);
    }

    /// The adapter at `path` answered `initialize` on `protocol`, at
    /// `version`, taking images or not. A v1-only adapter that reports
    /// another version than it answered v1 at is no longer known to be.
    pub(super) fn initialized(
        &self,
        path: &Path,
        protocol: AcpProtocol,
        version: Option<String>,
        images: bool,
    ) {
        let mut adapters = self.lock();
        let learned = adapters.entry(path.to_owned()).or_default();
        learned.v1_only = match (protocol, learned.v1_only.take()) {
            (AcpProtocol::V2, _) | (AcpProtocol::V1, None) => None,
            (AcpProtocol::V1, Some(VersionSeen::Pending)) => Some(VersionSeen::At(version)),
            (AcpProtocol::V1, Some(VersionSeen::At(at))) if at == version => {
                Some(VersionSeen::At(at))
            }
            (AcpProtocol::V1, Some(VersionSeen::At(_))) => None,
        };
        learned.said = Some(AdapterFacts { protocol, images });
    }

    /// What the adapter at `path` said, once it answered an `initialize`.
    pub(crate) fn known(&self, path: &Path) -> Option<AdapterFacts> {
        self.lock().get(path)?.said
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, Learned>> {
        self.0.lock().expect("ACP adapters")
    }
}

#[cfg(test)]
#[path = "adapters_tests.rs"]
mod tests;
