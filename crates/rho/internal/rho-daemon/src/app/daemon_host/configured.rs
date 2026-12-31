//! `rho/mcp/list` and `rho/hooks/list`: what the daemon's configuration
//! sets up, read for a settings screen without loading a session, starting
//! an MCP server, or running a hook. Each request reads the files again.
//!
//! The asking client's environment grants project trust as it does a
//! session that client opens, so the listing matches what such a session
//! would load.

use std::path::{Path, PathBuf};

use rho_protocol::{
    ClientEnvironment, ErrorCode, HooksListParams, HooksListResponse, McpListParams,
    McpListResponse, RpcError,
};

use super::{
    sessions::{session_environment, Workspace},
    settings::ConfigStore,
};
use rho_sessions::{
    app::configured_mcp::ConfiguredMcp,
    tools::mcp::McpSightings,
    workspace::{HooksSaid, ProjectTrust, ProjectTrusts},
};

/// Answers `rho/mcp/list`: the servers of `config.toml` as a new session
/// reads it, then those of the plugins a session in the params' workspace
/// loads, the daemon user's home standing in for an absent one.
pub(super) async fn mcp(
    params: McpListParams,
    settings: &ConfigStore,
) -> Result<McpListResponse, RpcError> {
    let (workspace, trust) = parse(params.workspace.as_deref(), &params.environment)?;
    let config = settings
        .config_to_open()
        .await
        .map_err(|error| RpcError::new(ErrorCode::InternalError, error.to_string()))?;
    let cwd = workspace.or_else(rho_other_agents::paths::home_dir);
    let servers = ConfiguredMcp::discover(&config.mcp, cwd.as_deref(), trust)
        .listing(&McpSightings::process());
    let config_path =
        rho_other_agents::paths::without_verbatim_prefix(settings.agent_path().to_path_buf());
    Ok(McpListResponse::new(config_path, servers))
}

/// Answers `rho/hooks/list`: the user's hooks file and, given a workspace,
/// its project's.
pub(super) async fn hooks(
    params: HooksListParams,
    settings: &ConfigStore,
) -> Result<HooksListResponse, RpcError> {
    let (workspace, mut trust) = parse(params.workspace.as_deref(), &params.environment)?;
    // The last config that loaded, so hooks still list while an edit broke
    // it; one that never loaded trusts none.
    let setting = settings
        .agent_config()
        .await
        .map_or(ProjectTrust::Untrusted, |config| {
            ProjectTrust::of_hooks_setting(config.trust_project_hooks)
        });
    trust.hooks = HooksSaid::of(&params.environment).decide(setting);
    Ok(HooksListResponse::new(
        rho_sessions::hooks::configured_for_cwd(workspace.as_deref(), trust),
    ))
}

/// Where a `rho/plugins/*` or `rho/agents/*` request acts: the directory a
/// session would open in, the daemon user's home standing in for an absent
/// workspace, and the project trust the client grants.
pub(super) struct Place {
    pub(super) cwd: PathBuf,
    /// Whether the params named the workspace `cwd` is, rather than the
    /// home standing in for one.
    pub(super) workspace: bool,
    pub(super) home: Option<PathBuf>,
    pub(super) trusts: ProjectTrusts,
}

impl Place {
    pub(super) fn parse(
        workspace: Option<&Path>,
        environment: &ClientEnvironment,
    ) -> Result<Self, RpcError> {
        let (workspace, trusts) = parse(workspace, environment)?;
        let home = rho_other_agents::paths::home_dir();
        let cwd = workspace
            .clone()
            .or_else(|| home.clone())
            .ok_or_else(no_home)?;
        Ok(Self {
            cwd,
            workspace: workspace.is_some(),
            home,
            trusts,
        })
    }

    pub(super) fn home(&self) -> Result<&Path, RpcError> {
        self.home.as_deref().ok_or_else(no_home)
    }
}

pub(super) fn no_home() -> RpcError {
    RpcError::new(
        ErrorCode::InternalError,
        "could not determine the daemon user's home directory",
    )
}

/// The workspace a session would open in, parsed as `rho/session/new`
/// parses its `cwd`, and the project trust `environment`'s variables grant a
/// session. Its hooks may be trusted without one ([`hooks`]).
pub(super) fn parse(
    workspace: Option<&Path>,
    environment: &ClientEnvironment,
) -> Result<(Option<PathBuf>, ProjectTrusts), RpcError> {
    let workspace = workspace
        .map(|path| {
            Workspace::parse("workspace", path).map(|workspace| workspace.path().to_path_buf())
        })
        .transpose()?;
    let ambient = session_environment(environment)?;
    Ok((
        workspace,
        rho_sessions::workspace::ProjectTrusts::from_ambient(&ambient),
    ))
}
