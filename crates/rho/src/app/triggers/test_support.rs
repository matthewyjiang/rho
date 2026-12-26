use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
};

use rho_protocol::{JobState, SessionId, TurnId};
use rho_sdk::ProcessEnvironment;

use super::{Rights, TriggerHost, Triggers};
use crate::caller_context::CallerContext;

/// The triggers saved in `folder`, where every session works and is idle.
pub(crate) fn triggers_in(folder: &Path) -> Triggers {
    triggers_under(folder, CallerContext::ROOT)
}

/// [`triggers_in`], where every session's turns run under `grant`.
pub(crate) fn triggers_under(folder: &Path, grant: CallerContext) -> Triggers {
    let rights = Rights {
        grant,
        max_depth: 3,
    };
    Triggers::open(folder, Arc::new(Host(folder.to_path_buf(), rights)))
}

struct Host(PathBuf, Rights);

impl TriggerHost for Host {
    fn state(&self, _session: &SessionId) -> Option<JobState> {
        Some(JobState::Completed)
    }

    fn cut_off_turn(&self, _session: &SessionId) -> Option<TurnId> {
        None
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

    fn rights(&self, _session: &SessionId) -> Option<Rights> {
        Some(self.1.clone())
    }

    fn check_environment<'a>(
        &'a self,
        session: Option<&'a SessionId>,
    ) -> Pin<Box<dyn Future<Output = ProcessEnvironment> + Send + 'a>> {
        // Another for each session, as the daemon's.
        Box::pin(async move {
            match session {
                None => ProcessEnvironment::InheritAll,
                Some(session) => ProcessEnvironment::InheritExcept {
                    variable_names: vec![session.to_string()],
                },
            }
        })
    }
}
