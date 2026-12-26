//! What tests give a tool set built without a config.

use std::sync::Arc;

use super::AppToolSet;

impl AppToolSet {
    pub(crate) fn set_advertised_agents_for_tests(
        &mut self,
        advertised: crate::agent::AdvertisedAgents,
    ) {
        self.advertised_agents = Some(advertised);
    }

    /// Gives a tool set built without a config a session's pull request
    /// inbox, as a daemon session whose turns the daemon starts has.
    pub(crate) fn set_pull_requests_for_tests(
        &mut self,
        inbox: crate::app::pull_requests::PullRequestInbox,
    ) {
        self.pull_requests = Some(inbox);
    }

    /// Gives a tool set built without a config the manager of its session's
    /// background processes.
    pub(crate) fn set_processes_for_tests(
        &mut self,
        processes: crate::tools::process::ProcessManager,
    ) {
        self.processes = Some(processes);
    }

    /// Makes a tool set built without a config take workspace checkpoints.
    pub(crate) fn take_checkpoints_for_tests(&mut self) {
        self.checkpoint_tracker = Arc::new(
            crate::session::workspace_checkpoint::WorkspaceCheckpointTracker::new(
                /*enabled*/ true,
            ),
        );
    }
}
