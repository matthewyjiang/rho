//! What a tool set's `agent` tool starts its runs with.

use std::{path::PathBuf, sync::Arc};

use rho_other_agents::agent_runtime::AgentRuntime;

#[derive(Clone, Debug)]
pub struct DelegationConfig {
    pub(super) cwd: PathBuf,
    pub(super) config_path: PathBuf,
    /// Catalog already discovered for `cwd`; the agent tool rediscovers when
    /// absent.
    pub(super) catalog: Option<Arc<crate::agent::AgentCatalog>>,
    /// Where the delegated agents take capacity, and who else hears of them.
    pub(super) pool: crate::app::subagent_pool::SubagentPool,
    /// What runs the session that delegates.
    pub(super) session_runtime: AgentRuntime,
}

impl DelegationConfig {
    pub fn new(
        cwd: PathBuf,
        config_path: PathBuf,
        catalog: Option<Arc<crate::agent::AgentCatalog>>,
        pool: crate::app::subagent_pool::SubagentPool,
    ) -> Self {
        Self {
            cwd,
            config_path,
            catalog,
            pool,
            session_runtime: AgentRuntime::Rho,
        }
    }

    /// The session that delegates runs on `runtime`.
    pub fn from_session_on(mut self, runtime: AgentRuntime) -> Self {
        self.session_runtime = runtime;
        self
    }
}
