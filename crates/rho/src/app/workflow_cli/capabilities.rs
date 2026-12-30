use std::{collections::BTreeSet, ffi::OsStr, path::Path};

use rho_sdk::{tool::ToolContext, CapabilityRequest, CapabilitySource, PathScope};

use super::{path_scope, AppWorkflowToolService};

/// The config at `path` once no save of it is under way
/// ([`crate::settled_file`]), read through `opened`, the file the session was
/// allowed to read, or `None` when none was there.
pub(super) async fn config_to_freeze(
    path: &Path,
    opened: Option<rho_workflow::VerifiedPath>,
) -> anyhow::Result<crate::config::Config> {
    let settled = crate::settled_file::read_async(path).await?;
    let text = opened.map(|opened| opened.read_utf8()).transpose()?;
    // Replaced since it was opened, so not the file that was allowed.
    if text != settled {
        return Err(crate::settled_file::still_saving().into());
    }
    crate::config::Config::parse_settings(&text.unwrap_or_default())
}

impl AppWorkflowToolService {
    /// The config a plan freezes, once the session is allowed to read `path`
    /// ([`config_to_freeze`]).
    pub(super) async fn authorized_config(
        &self,
        context: &ToolContext,
        path: &Path,
    ) -> anyhow::Result<crate::config::Config> {
        self.authorize_read(context, path, path_scope(&self.cwd, path))
            .await?;
        let opened = match rho_workflow::VerifiedPath::open(path, rho_workflow::ContentHash::Skip) {
            Ok(opened) => Some(opened),
            Err(rho_workflow::WorkflowError::Io(error))
                if error.kind() == std::io::ErrorKind::NotFound =>
            {
                None
            }
            Err(error) => return Err(error.into()),
        };
        if let Some(opened) = &opened {
            self.authorize_opened_identity(context, &opened.identity)
                .await?;
        }
        config_to_freeze(path, opened).await
    }

    pub(super) async fn authorize_path(
        &self,
        context: &ToolContext,
        path: &Path,
    ) -> anyhow::Result<rho_workflow::VerifiedPath> {
        let lexical = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.cwd.join(path)
        };
        if !lexical.starts_with(&self.cwd) {
            anyhow::bail!("workflow source is outside the workspace");
        }
        context
            .authorize(CapabilityRequest::read_path(
                &lexical,
                PathScope::PrimaryWorkspace,
                CapabilitySource::built_in_tool("workflow"),
            ))
            .await
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let workspace = context
            .workspace()
            .ok_or_else(|| anyhow::anyhow!("workflow tool requires a workspace"))?;
        let resolved = workspace
            .resolve_for_read(path)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        // The workspace resolves to the canonical name of the file, which
        // Windows writes with a prefix the session's directory lacks.
        if !rho_other_agents::paths::is_within(resolved.path(), &self.cwd) {
            anyhow::bail!("workflow source is outside the workspace");
        }
        context
            .authorize(CapabilityRequest::read_path(
                resolved.path(),
                resolved.scope().clone(),
                CapabilitySource::built_in_tool("workflow"),
            ))
            .await
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        if !rho_other_agents::paths::same(resolved.path(), &lexical) {
            return Err(rho_workflow::WorkflowError::SourceSymlink { path: lexical }.into());
        }
        let opened =
            rho_workflow::VerifiedPath::open(resolved.path(), rho_workflow::ContentHash::Skip)?;
        self.authorize_opened_identity(context, &opened.identity)
            .await?;
        if !rho_other_agents::paths::same(
            Path::new(&opened.identity.canonical_path),
            resolved.path(),
        ) {
            return Err(rho_workflow::WorkflowError::SourceSymlink {
                path: resolved.path().to_path_buf(),
            }
            .into());
        }
        Ok(opened)
    }

    /// The agents a plan of `workflow_entry` may name, read through the
    /// permission policy, project ones only under `trust`.
    pub(super) async fn authorized_agent_catalog(
        &self,
        context: &ToolContext,
        workflow_entry: &Path,
        trust: crate::workspace::ProjectTrusts,
    ) -> anyhow::Result<crate::agent::AgentCatalog> {
        let home = rho_other_agents::paths::home_dir();
        let mut sources = crate::agent::AgentCatalogSources::default();
        // Plugin agent files skip the permission gate; see
        // `PluginAgentFiles::read_sources`.
        let plugins = crate::plugins::agent_tiers(&self.cwd, home.as_deref(), trust);
        let read = |tier: &[crate::plugins::PluginAgentFiles]| {
            tier.iter()
                .flat_map(crate::plugins::PluginAgentFiles::read_sources)
                .collect()
        };
        sources.user_plugins = read(&plugins.user);
        sources.project_plugins = read(&plugins.project);
        if let Some(home) = home.as_deref() {
            let [agents_home, rho_home] = crate::paths::user_agent_dirs(home);
            sources.agents_home = self.authorized_agent_sources(context, &agents_home).await?;
            sources.rho_home = self.authorized_agent_sources(context, &rho_home).await?;
        }
        if trust.agents.is_trusted() {
            for root in crate::workspace::project_ancestor_dirs(&self.cwd)
                .into_iter()
                .map(|path| path.join(".agents/agents"))
            {
                sources
                    .project
                    .push(self.authorized_agent_sources(context, &root).await?);
            }
        }
        let workflow_agents = {
            let root = crate::agent::workflow_local_agents_root(workflow_entry);
            if root.is_absolute() {
                root
            } else {
                self.cwd.join(root)
            }
        };
        sources.workflow = self
            .authorized_agent_sources(context, &workflow_agents)
            .await?;
        crate::agent::AgentCatalog::from_sources(sources).map_err(Into::into)
    }

    /// Reads every `*.md` file in an agents directory the user owns through
    /// verified handles, asking the permission policy before each read.
    async fn authorized_agent_sources(
        &self,
        context: &ToolContext,
        root: &Path,
    ) -> anyhow::Result<Vec<crate::agent::AgentSource>> {
        let scope = path_scope(&self.cwd, root);
        self.authorize_read(context, root, scope.clone()).await?;
        let opened_root = match rho_workflow::open_verified_directory(root) {
            Ok(opened) => opened,
            Err(rho_workflow::WorkflowError::Io(error))
                if error.kind() == std::io::ErrorKind::NotFound =>
            {
                return Ok(Vec::new());
            }
            Err(error) => return Err(error.into()),
        };
        self.authorize_opened_identity(context, &opened_root.identity)
            .await?;
        let mut names = rho_workflow::opened_directory_names(&opened_root)?;
        names.retain(|name| {
            Path::new(name)
                .extension()
                .is_some_and(|extension| extension == "md")
        });
        names.sort();
        let mut sources = Vec::new();
        for name in names {
            let path = Path::new(&opened_root.identity.canonical_path).join(&name);
            self.authorize_read(context, &path, scope.clone()).await?;
            let opened = rho_workflow::open_verified_file_in_directory(
                &opened_root,
                Path::new(&name),
                rho_workflow::ContentHash::Skip,
            )?;
            self.authorize_opened_identity(context, &opened.identity)
                .await?;
            sources.push(crate::agent::AgentSource::read(path, opened.read_utf8()?));
        }
        Ok(sources)
    }

    /// Authorizes reading and freezes every executable `program`'s nodes
    /// run, finding bare names and `#!/usr/bin/env` interpreters on
    /// `search_path`, the `PATH` of the environment the run starts in
    /// (#1659).
    pub(super) async fn authorize_node_resolution_reads(
        &self,
        program: crate::app::workflow_cli::plan_host::LaunchableProgram<'_>,
        catalog: &crate::agent::AgentCatalog,
        search_path: Option<&OsStr>,
        context: &ToolContext,
    ) -> anyhow::Result<std::collections::BTreeMap<String, rho_workflow::ExecutableIdentity>> {
        let mut executables = BTreeSet::new();
        let mut directories = BTreeSet::new();
        for node in program.program().root.nodes.values() {
            match &node.execution {
                rho_workflow::NodeExecution::Command(command) => {
                    let (executable, cwd) = match command {
                        rho_workflow::CommandNode::Direct {
                            executable, cwd, ..
                        }
                        | rho_workflow::CommandNode::Shell {
                            executable, cwd, ..
                        } => (executable, cwd),
                    };
                    executables.insert(executable.clone());
                    directories.insert(self.cwd.join(cwd));
                }
                rho_workflow::NodeExecution::Agent(agent) => {
                    let entry = catalog.find(&agent.agent)?;
                    match &entry.definition.runtime {
                        crate::agent::AgentRuntimeSpec::ClaudeCli(_) => {
                            executables.insert(
                                rho_other_agents::claude_runtime::executable::ADAPTER_PROGRAM
                                    .to_owned(),
                            );
                        }
                        crate::agent::AgentRuntimeSpec::Antigravity(_) => {
                            executables.insert(
                                rho_other_agents::antigravity_runtime::executable::AGY_PROGRAM
                                    .to_owned(),
                            );
                        }
                        crate::agent::AgentRuntimeSpec::Devin(_) => {
                            executables.insert(
                                rho_other_agents::devin_runtime::executable::DEVIN_PROGRAM
                                    .to_owned(),
                            );
                        }
                        crate::agent::AgentRuntimeSpec::Kiro(_) => {
                            executables.insert(
                                rho_other_agents::kiro_runtime::executable::KIRO_PROGRAM.to_owned(),
                            );
                        }
                        crate::agent::AgentRuntimeSpec::Rho { .. } => {}
                    }
                }
            }
        }
        for directory in directories {
            self.authorize_workspace_identity_path(context, &directory)
                .await?;
        }
        let mut identities = std::collections::BTreeMap::new();
        for executable in executables {
            let opened = self
                .authorize_opened_executable_resolution(context, &executable, search_path)
                .await?;
            let interpreter = match opened.interpreter_request.as_ref() {
                Some(rho_workflow::ExecutableInterpreterRequest::Absolute(path)) => {
                    Some(self.authorize_opened_executable_path(context, path).await?)
                }
                Some(rho_workflow::ExecutableInterpreterRequest::Search(program)) => Some(
                    self.authorize_opened_executable_resolution(context, program, search_path)
                        .await?,
                ),
                None => None,
            };
            let interpreter = interpreter
                .map(rho_workflow::OpenedExecutable::into_binary)
                .transpose()?;
            identities.insert(
                executable,
                rho_workflow::freeze_opened_executable(opened, interpreter)?,
            );
        }
        Ok(identities)
    }

    /// Opens `executable`, a bare name found on `search_path` or a path
    /// under the workspace, authorizing each read.
    async fn authorize_opened_executable_resolution(
        &self,
        context: &ToolContext,
        executable: &str,
        search_path: Option<&OsStr>,
    ) -> anyhow::Result<rho_workflow::OpenedExecutable> {
        let path = Path::new(executable);
        if path.components().count() == 1 {
            let candidates: Vec<_> =
                crate::app::workflow_cli::plan_host::executable_candidates(executable, search_path)
                    .collect();
            for candidate in &candidates {
                self.authorize_read(context, candidate, path_scope(&self.cwd, candidate))
                    .await?;
            }
            for candidate in candidates {
                match rho_workflow::open_executable_candidate(&candidate) {
                    Ok(Some(opened)) => {
                        self.authorize_read(context, &candidate, path_scope(&self.cwd, &candidate))
                            .await?;
                        self.authorize_opened_identity(context, opened.identity())
                            .await?;
                        return Ok(opened);
                    }
                    Ok(None) => {}
                    Err(rho_workflow::WorkflowError::Io(error))
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                        ) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            anyhow::bail!("executable '{executable}' was not found on PATH");
        } else {
            let lexical = if path.is_absolute() {
                path.to_path_buf()
            } else {
                self.cwd.join(path)
            };
            self.authorize_read(context, &lexical, path_scope(&self.cwd, &lexical))
                .await?;
            let opened = rho_workflow::open_executable(&lexical)?;
            self.authorize_opened_identity(context, opened.identity())
                .await?;
            Ok(opened)
        }
    }

    async fn authorize_opened_executable_path(
        &self,
        context: &ToolContext,
        path: &Path,
    ) -> anyhow::Result<rho_workflow::OpenedExecutable> {
        self.authorize_read(context, path, path_scope(&self.cwd, path))
            .await?;
        let opened = rho_workflow::open_executable(path)?;
        self.authorize_opened_identity(context, opened.identity())
            .await?;
        Ok(opened)
    }

    async fn authorize_workspace_identity_path(
        &self,
        context: &ToolContext,
        path: &Path,
    ) -> anyhow::Result<()> {
        self.authorize_identity_path(context, path, PathScope::PrimaryWorkspace)
            .await
    }

    async fn authorize_identity_path(
        &self,
        context: &ToolContext,
        path: &Path,
        scope: PathScope,
    ) -> anyhow::Result<()> {
        self.authorize_read(context, path, scope).await?;
        let canonical = path.canonicalize()?;
        if canonical != path {
            self.authorize_read(context, &canonical, path_scope(&self.cwd, &canonical))
                .await?;
        }
        Ok(())
    }

    async fn authorize_opened_identity(
        &self,
        context: &ToolContext,
        identity: &rho_workflow::FrozenPathIdentity,
    ) -> anyhow::Result<()> {
        let canonical = Path::new(&identity.canonical_path);
        self.authorize_read(context, canonical, path_scope(&self.cwd, canonical))
            .await?;
        Ok(())
    }

    async fn authorize_read(
        &self,
        context: &ToolContext,
        path: &Path,
        scope: PathScope,
    ) -> anyhow::Result<()> {
        context
            .authorize(CapabilityRequest::read_path(
                path,
                scope,
                CapabilitySource::built_in_tool("workflow"),
            ))
            .await
            .map(|_| ())
            .map_err(|error| anyhow::anyhow!(error.to_string()))
    }
}
