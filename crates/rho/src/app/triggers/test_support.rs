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
use crate::grant_limits::ModeCap;
use rho_other_agents::permission::PermissionMode;

/// The one session no host here knows.
pub(crate) const UNKNOWN: &str = "unknown";

/// The triggers saved in `folder`, where every session works and is idle.
pub(crate) fn triggers_in(folder: &Path) -> Triggers {
    triggers_under(folder, CallerContext::ROOT)
}

/// [`triggers_in`], where every session's turns run under `grant`.
pub(crate) fn triggers_under(folder: &Path, grant: CallerContext) -> Triggers {
    let folder = folder.to_path_buf();
    Triggers::open(&folder.clone(), Arc::new(Host { folder, grant }))
}

/// The rights of an agent of `session`, which is in Supervised.
pub(super) fn rights_of(session: &SessionId, grant: CallerContext) -> Rights {
    Rights {
        session: session.clone(),
        grant,
        max_depth: 3,
        mode: ModeCap(PermissionMode::Supervised),
    }
}

struct Host {
    folder: PathBuf,
    grant: CallerContext,
}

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
        Ok(self.folder.clone())
    }

    fn asks_in(&self, _session: &SessionId) -> Option<ModeCap> {
        None
    }

    fn max_output_bytes(&self) -> usize {
        1_000
    }

    /// Every folder has the agent `reviewer`, and no other.
    fn find_agent<'a>(
        &'a self,
        _folder: &'a Path,
        agent: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        let found = agent == "reviewer";
        Box::pin(async move {
            found
                .then_some(())
                .ok_or_else(|| "no such agent".to_owned())
        })
    }

    fn rights(&self, session: &SessionId) -> Option<Rights> {
        (session.as_str() != UNKNOWN).then(|| rights_of(session, self.grant.clone()))
    }

    fn check_environment<'a>(
        &'a self,
        adder: Option<&'a Rights>,
    ) -> Pin<Box<dyn Future<Output = ProcessEnvironment> + Send + 'a>> {
        // Another for each session, as the daemon's.
        Box::pin(async move {
            match adder {
                None => ProcessEnvironment::InheritAll,
                Some(adder) => ProcessEnvironment::InheritExcept {
                    variable_names: vec![adder.session.to_string()],
                },
            }
        })
    }
}
