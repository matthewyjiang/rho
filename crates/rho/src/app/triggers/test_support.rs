use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
};

use rho_protocol::{JobState, SessionId};
use rho_sdk::ProcessEnvironment;

use super::{TriggerHost, Triggers};

/// The triggers saved in `folder`, where every session works and is idle.
pub(crate) fn triggers_in(folder: &Path) -> Triggers {
    Triggers::open(folder, Arc::new(Host(folder.to_path_buf())))
}

struct Host(PathBuf);

impl TriggerHost for Host {
    fn state(&self, _session: &SessionId) -> Option<JobState> {
        Some(JobState::Completed)
    }

    fn is_loaded(&self, _session: &SessionId) -> bool {
        true
    }

    fn folder(&self, _session: &SessionId) -> Result<PathBuf, String> {
        Ok(self.0.clone())
    }

    fn max_output_bytes(&self) -> usize {
        1_000
    }

    fn check_environment(&self) -> Pin<Box<dyn Future<Output = ProcessEnvironment> + Send + '_>> {
        Box::pin(async { ProcessEnvironment::InheritAll })
    }
}
