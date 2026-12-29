//! Agent Plugins 1.0.0 package loading (specification status: Working Draft).
//!
//! Rho loads plugin packages from explicit roots and never recursively
//! searches arbitrary directories for `plugin.json`:
//!
//! - project roots: `<ancestor>/.agents/plugins`, nearest ancestor first
//! - user root: `~/.agents/plugins`
//!
//! Supported component types in this build: skills and MCP servers (stdio
//! and Streamable HTTP transports; legacy HTTP+SSE is skipped per entry).
//! Plugin skills join ordinary skill discovery below every loose skill
//! location; see `crate::skills` for precedence. Plugin MCP servers are
//! translated into the generic native MCP configuration and share its
//! transport, lifecycle, permission, and tool-registration path.
//!
//! Rho agent definitions, which the portable format does not define, load
//! from Rho's client extension directory; see `plugins/agents.rs`.
//!
//! Enable and disable state is Rho policy stored outside package directories
//! (`plugins.toml` under the Rho data root and the project `.rho` directory).
//! Install (from a local path or a git repository) and link place packages
//! into the explicit roots above.
//!
//! Project-scope plugins activate only in trusted workspaces: without
//! `RHO_TRUST_PROJECT_PLUGINS=1` they load inventory-only (manifest and
//! component metadata, no skill or MCP activation), mirroring the
//! `RHO_TRUST_PROJECT_HOOKS` / `RHO_TRUST_PROJECT_AGENTS` family so a cloned
//! repository cannot silently execute plugin commands or agents. User-scope
//! plugins are the user's own files and are not gated.
//!
//! Version handling stays isolated behind `$schema` recognition because the
//! 1.0.0 specification is a Working Draft.
//!
//! Specification: <https://agent-plugins.org/specification>

#[path = "plugins/agents.rs"]
mod agents;
#[path = "plugins/contain.rs"]
mod contain;
#[path = "plugins/git_source.rs"]
pub(crate) mod git_source;
#[path = "plugins/manage.rs"]
pub(crate) mod manage;
#[path = "plugins/manifest.rs"]
mod manifest;
#[path = "plugins/mcp_adapter.rs"]
mod mcp_adapter;
#[path = "plugins/state.rs"]
pub(crate) mod state;

#[cfg(test)]
#[path = "plugins_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "plugins/contain_tests.rs"]
mod contain_tests;

use std::path::{Path, PathBuf};

use crate::config::mcp::{InvalidMcpServer, McpConfig, McpServerConfig};
use crate::skills::{Candidate, Origin, Skill, SkillSource, Unusable, SKILL_FILE};

pub(crate) use crate::workspace::{ProjectTrust, ProjectTrusts, TRUST_PROJECT_PLUGINS_ENV};
pub(crate) use agents::{PluginAgentFiles, PluginAgentTiers};
pub(crate) use state::{PluginOrigin, PluginScope, PluginStateStore};

pub(crate) const SUPPORTED_COMPONENTS: &str =
    "skills, mcp (stdio, streamable-http; sse unsupported), agents (io.github.matthewyjiang.rho/agents)";

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PluginStatus {
    Loaded,
    Disabled,
    /// Project package whose components stay inactive because the workspace
    /// is not trusted; inventory (manifest and component metadata) only.
    Untrusted,
    Rejected,
    Shadowed,
}

impl PluginStatus {
    fn for_package(enabled: bool, scope: PluginScope, trust: ProjectTrust) -> Self {
        if !enabled {
            // A user disable still occupies the name, even in an untrusted
            // workspace. Trust is a separate gate and does not unwind that
            // policy.
            Self::Disabled
        } else if scope == PluginScope::Project && !trust.is_trusted() {
            Self::Untrusted
        } else {
            Self::Loaded
        }
    }

    /// Whether this package occupies its name for later roots.
    ///
    /// Loaded and disabled packages occupy the name. Untrusted project
    /// packages do not, so a cloned repository cannot evict a same-named
    /// user plugin.
    fn occupies_name(self) -> bool {
        matches!(self, Self::Loaded | Self::Disabled)
    }

    fn activates(self) -> bool {
        matches!(self, Self::Loaded)
    }

    pub(crate) fn policy_notice(self) -> Option<String> {
        match self {
            Self::Disabled => Some(
                "disabled in plugins.toml; components are not active in new sessions".to_string(),
            ),
            Self::Untrusted => Some(format!(
                "project plugin inactive: workspace is not trusted; set {TRUST_PROJECT_PLUGINS_ENV}=1 to activate"
            )),
            Self::Loaded | Self::Rejected | Self::Shadowed => None,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub(crate) struct PluginReportEntry {
    pub(crate) name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) description: Option<String>,
    pub(crate) root: String,
    /// The package directory `root` displays.
    #[serde(skip)]
    pub(crate) path: PathBuf,
    pub(crate) scope: PluginScope,
    pub(crate) origin: PluginOrigin,
    /// Where a linked package points.
    #[serde(skip)]
    pub(crate) link_target: Option<PathBuf>,
    pub(crate) enabled: bool,
    /// The `plugins.toml` holding `scope`'s enable state.
    #[serde(skip)]
    pub(crate) state_path: PathBuf,
    /// Recorded repository source for git-installed packages.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) git: Option<state::GitRecord>,
    pub(crate) status: PluginStatus,
    /// Why a [`PluginStatus::Rejected`] package was rejected, which is also
    /// its only entry in `problems`.
    #[serde(skip)]
    pub(crate) rejection: Option<String>,
    /// Manifest warnings plus component-level problems; empty when clean.
    pub(crate) problems: Vec<String>,
    pub(crate) skill_count: usize,
    pub(crate) mcp_server_count: usize,
    pub(crate) agent_file_count: usize,
    pub(crate) skill_names: Vec<String>,
    pub(crate) mcp_server_names: Vec<String>,
    /// Agent definition file names; the catalog parses them into agents.
    pub(crate) agent_files: Vec<String>,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub(crate) struct PluginLoadReport {
    pub(crate) plugins: Vec<PluginReportEntry>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PluginLoadSummary {
    pub(crate) discovered: bool,
    pub(crate) loaded: usize,
    pub(crate) disabled: usize,
    pub(crate) untrusted: usize,
    pub(crate) rejected: usize,
    pub(crate) problems: usize,
    pub(crate) skills: usize,
    pub(crate) mcp_servers: usize,
    pub(crate) agent_files: usize,
}

pub(crate) struct PluginDiscovery {
    /// Active plugins' skills, those rho cannot use included.
    pub(crate) skills: Vec<Candidate>,
    pub(crate) mcp: McpConfig,
    /// Active plugins' agent files by catalog tier.
    pub(crate) agents: PluginAgentTiers,
    pub(crate) report: PluginLoadReport,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ComponentSelection {
    All,
    SkillsOnly,
    McpOnly,
    AgentsOnly,
}

impl ComponentSelection {
    const fn loads_skills(self) -> bool {
        matches!(self, Self::All | Self::SkillsOnly)
    }

    const fn loads_mcp(self) -> bool {
        matches!(self, Self::All | Self::McpOnly)
    }

    const fn loads_agents(self) -> bool {
        matches!(self, Self::All | Self::AgentsOnly)
    }
}

// The entry points below take the caller's whole `ProjectTrusts`, the
// session's or this process's, and apply its plugin trust
// (`RHO_TRUST_PROJECT_PLUGINS`), so a caller cannot hand over another
// feature's by mistake.

/// Plugin-owned skills in precedence order for ordinary skill discovery.
pub(crate) fn skills_by_precedence(
    cwd: &Path,
    home: Option<&Path>,
    trust: ProjectTrusts,
) -> Vec<Candidate> {
    discover_components(
        cwd,
        home,
        None,
        ComponentSelection::SkillsOnly,
        trust.plugins,
    )
    .skills
}

/// Active plugins' Rho agent files by catalog tier. Applies plugin enable
/// state and project plugin trust.
pub(crate) fn agent_tiers(
    cwd: &Path,
    home: Option<&Path>,
    trust: ProjectTrusts,
) -> PluginAgentTiers {
    discover_components(
        cwd,
        home,
        None,
        ComponentSelection::AgentsOnly,
        trust.plugins,
    )
    .agents
}

/// Discover and load plugin packages from the explicit roots.
pub(crate) fn discover(cwd: &Path, home: Option<&Path>, trust: ProjectTrusts) -> PluginDiscovery {
    let rho_home = rho_other_agents::paths::rho_dir().ok();
    discover_with_trust(cwd, home, rho_home.as_deref(), trust.plugins)
}

/// Discover only plugin MCP configuration for the `rho mcp` inventory path.
pub(crate) fn discover_mcp(
    cwd: &Path,
    home: Option<&Path>,
    trust: ProjectTrusts,
) -> PluginDiscovery {
    let rho_home = rho_other_agents::paths::rho_dir().ok();
    discover_components(
        cwd,
        home,
        rho_home.as_deref(),
        ComponentSelection::McpOnly,
        trust.plugins,
    )
}

/// Discover with an explicit Rho data root and project trust (tests and
/// management commands).
pub(crate) fn discover_with_trust(
    cwd: &Path,
    home: Option<&Path>,
    rho_home: Option<&Path>,
    trust: ProjectTrust,
) -> PluginDiscovery {
    discover_components(cwd, home, rho_home, ComponentSelection::All, trust)
}

fn discover_components(
    cwd: &Path,
    home: Option<&Path>,
    rho_home: Option<&Path>,
    components: ComponentSelection,
    trust: ProjectTrust,
) -> PluginDiscovery {
    let mut discovery = PluginDiscovery {
        skills: Vec::new(),
        mcp: McpConfig::default(),
        agents: PluginAgentTiers::default(),
        report: PluginLoadReport::default(),
    };
    let state = PluginStateStore::load(cwd, home, rho_home)
        .unwrap_or_else(|_| PluginStateStore::empty(cwd, rho_home));

    for root in plugin_roots(cwd, home) {
        let Some(candidates) = plugin_candidates(&root.path) else {
            continue;
        };
        for candidate in candidates {
            load_candidate(
                &mut discovery,
                &root.path,
                &candidate,
                root.scope,
                components,
                &state,
                trust,
            );
        }
    }

    discovery
}

struct RootSpec {
    path: PathBuf,
    scope: PluginScope,
}

fn plugin_roots(cwd: &Path, home: Option<&Path>) -> Vec<RootSpec> {
    discovery_roots(cwd, home)
        .into_iter()
        .map(|(scope, path)| RootSpec { path, scope })
        .collect()
}

/// Shared project/user root enumeration used by discovery and management.
///
/// Project roots come first, nearest first, so nearer roots win during
/// first-match walks that prefer the front of the list. The user root, once,
/// comes last (see [`state::project_plugin_dirs`]).
pub(crate) fn discovery_roots(cwd: &Path, home: Option<&Path>) -> Vec<(PluginScope, PathBuf)> {
    let mut roots: Vec<(PluginScope, PathBuf)> = state::project_plugin_dirs(cwd, home)
        .into_iter()
        .map(|dir| (PluginScope::Project, state::plugins_root_at(&dir)))
        .collect();
    if let Some(home) = home {
        roots.push((PluginScope::User, state::user_plugins_root(home)));
    }
    roots
}

/// Immediate child directories of `plugins_root` that contain a `plugin.json`
/// entry, sorted for deterministic order. Missing roots are not an error.
fn plugin_candidates(plugins_root: &Path) -> Option<Vec<PathBuf>> {
    let entries = std::fs::read_dir(plugins_root).ok()?;
    let mut candidates: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            let manifest = path.join("plugin.json");
            if manifest.exists() {
                return true;
            }
            // Linked packages are symlinks to directories that hold plugin.json.
            std::fs::symlink_metadata(path)
                .map(|metadata| metadata.file_type().is_symlink())
                .unwrap_or(false)
                && std::fs::canonicalize(path)
                    .map(|resolved| resolved.join("plugin.json").is_file())
                    .unwrap_or(false)
        })
        .collect();
    candidates.sort();
    Some(candidates)
}

fn load_candidate(
    discovery: &mut PluginDiscovery,
    plugins_root: &Path,
    candidate: &Path,
    scope: PluginScope,
    components: ComponentSelection,
    state: &PluginStateStore,
    trust: ProjectTrust,
) {
    let directory_name = candidate
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| candidate.display().to_string());

    let reject = |discovery: &mut PluginDiscovery, reason: String| {
        discovery.report.plugins.push(PluginReportEntry {
            name: directory_name.clone(),
            version: None,
            description: None,
            root: rho_other_agents::paths::display(candidate),
            path: candidate.to_path_buf(),
            scope,
            origin: state.origin(scope, &directory_name, candidate),
            link_target: state.link_target(scope, &directory_name, candidate),
            enabled: true,
            state_path: state.path(scope).to_path_buf(),
            git: state.git_record(scope, &directory_name).cloned(),
            status: PluginStatus::Rejected,
            rejection: Some(reason.clone()),
            problems: vec![reason],
            skill_count: 0,
            mcp_server_count: 0,
            agent_file_count: 0,
            skill_names: Vec::new(),
            mcp_server_names: Vec::new(),
            agent_files: Vec::new(),
        });
    };

    // The manifest loads before any component. If plugin.json escapes the
    // resolved root, the whole plugin is rejected (spec §4.1).
    let root = match contain::canonical_root(candidate) {
        Ok(root) => root,
        Err(error) => return reject(discovery, error),
    };
    let manifest_path = root.join("plugin.json");
    if !manifest_path.is_file() {
        return reject(discovery, "plugin.json is not a regular file".to_string());
    }
    if let Err(error) = contain::contained_path(&root, &manifest_path) {
        return reject(discovery, error);
    }
    let text = match std::fs::read_to_string(&manifest_path) {
        Ok(text) => text,
        Err(error) => return reject(discovery, format!("cannot read plugin.json: {error}")),
    };
    let manifest = match manifest::parse_manifest(&text) {
        Ok(manifest) => manifest,
        Err(error) => return reject(discovery, format!("invalid manifest: {error}")),
    };

    let enabled = state.is_enabled(scope, &manifest.name);
    let origin = state.origin(scope, &manifest.name, candidate);
    let link_target = state.link_target(scope, &manifest.name, candidate);
    let state_path = state.path(scope).to_path_buf();
    let git = state.git_record(scope, &manifest.name).cloned();
    let status = PluginStatus::for_package(enabled, scope, trust);

    if discovery
        .report
        .plugins
        .iter()
        .any(|entry| entry.status.occupies_name() && entry.name == manifest.name)
    {
        discovery.report.plugins.push(PluginReportEntry {
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            description: manifest.description.clone(),
            root: rho_other_agents::paths::display(candidate),
            path: candidate.to_path_buf(),
            scope,
            origin,
            link_target,
            enabled,
            state_path,
            git: git.clone(),
            status: PluginStatus::Shadowed,
            rejection: None,
            problems: vec![format!(
                "shadowed by a higher-precedence plugin root ({} root skipped)",
                scope.as_str()
            )],
            skill_count: 0,
            mcp_server_count: 0,
            agent_file_count: 0,
            skill_names: Vec::new(),
            mcp_server_names: Vec::new(),
            agent_files: Vec::new(),
        });
        return;
    }

    let mut problems: Vec<String> = manifest.warnings.clone();

    // Always inventory components so list/inspect stay useful while disabled
    // or untrusted. Only Loaded packages contribute skills, MCP servers, and agents.
    let skills = if components.loads_skills() {
        discover_plugin_skills(&manifest.name, scope, &root, &mut problems)
    } else {
        Vec::new()
    };

    let (mcp_servers, invalid_mcp_servers) = if components.loads_mcp() {
        load_mcp_component(&manifest, &root, plugins_root, &mut problems)
    } else {
        (Vec::new(), Vec::new())
    };

    let agents = if components.loads_agents() {
        agents::discover_plugin_agents(&manifest.name, &root, &mut problems)
    } else {
        None
    };
    let agent_files = agents
        .as_ref()
        .map(PluginAgentFiles::file_names)
        .unwrap_or_default();

    let skill_names: Vec<String> = skills
        .iter()
        .filter(|skill| skill.read.is_ok())
        .map(|skill| skill.name.clone())
        .collect();

    if components == ComponentSelection::All
        && skill_names.is_empty()
        && mcp_servers.is_empty()
        && invalid_mcp_servers.is_empty()
        && agent_files.is_empty()
    {
        problems.push("plugin has no usable components".to_string());
    }

    let mcp_server_names = mcp_servers
        .iter()
        .map(|(name, _)| name.clone())
        .collect::<Vec<_>>();
    let skill_count = skill_names.len();
    let mcp_server_count = mcp_servers.len();
    let agent_file_count = agent_files.len();

    if status.activates() {
        discovery.skills.extend(skills);
        discovery.mcp.servers.extend(
            mcp_servers
                .into_iter()
                .map(|(name, server)| (format!("{}/{name}", manifest.name), server)),
        );
        discovery.mcp.invalid_servers.extend(invalid_mcp_servers);
        if let Some(agents) = agents {
            discovery.agents.push(scope, agents);
        }
    }

    discovery.report.plugins.push(PluginReportEntry {
        name: manifest.name,
        version: manifest.version,
        description: manifest.description,
        root: rho_other_agents::paths::display(candidate),
        path: candidate.to_path_buf(),
        scope,
        origin,
        link_target,
        enabled,
        state_path,
        git,
        status,
        rejection: None,
        problems,
        skill_count,
        mcp_server_count,
        agent_file_count,
        skill_names,
        mcp_server_names,
        agent_files,
    });
}

fn discover_plugin_skills(
    plugin_name: &str,
    scope: PluginScope,
    root: &Path,
    problems: &mut Vec<String>,
) -> Vec<Candidate> {
    let mut skills = Vec::new();
    let skills_location = root.join("skills");
    if !skills_location.exists() {
        return skills;
    }
    // A present location with the wrong filesystem kind invalidates only the
    // skills component type (spec §6.2).
    let skills_dir = if skills_location.is_dir() {
        match contain::contained_path(root, &skills_location) {
            Ok(dir) => dir,
            Err(error) => {
                problems.push(format!("skills component invalid: {error}"));
                return skills;
            }
        }
    } else {
        problems.push("skills location exists but is not a directory".to_string());
        return skills;
    };

    let entries = match std::fs::read_dir(&skills_dir) {
        Ok(entries) => entries,
        Err(error) => {
            problems.push(format!("skills directory unreadable: {error}"));
            return skills;
        }
    };
    let mut children: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    children.sort();

    for child in children {
        let skill_name = child
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| child.display().to_string());
        if !child.join(SKILL_FILE).is_file() {
            continue;
        }
        let read = read_plugin_skill(plugin_name, root, &child);
        if let Err(unusable) = &read {
            problems.push(format!(
                "skipping skill `{skill_name}`: {}",
                unusable.message()
            ));
        }
        skills.push(Candidate {
            name: match &read {
                Ok(skill) => skill.name.clone(),
                Err(_) => skill_name.clone(),
            },
            origin: Origin::Plugin {
                plugin: plugin_name.to_string(),
                scope,
                directory: skill_name,
            },
            dir: Some(child),
            read,
        });
    }

    skills
}

/// The skill in the folder `dir` of the plugin at `root`.
fn read_plugin_skill(plugin_name: &str, root: &Path, dir: &Path) -> Result<Skill, Unusable> {
    let skill_md =
        contain::contained_path(root, &dir.join(SKILL_FILE)).map_err(Unusable::Escapes)?;
    let contents = std::fs::read_to_string(&skill_md)
        .map_err(|error| Unusable::Invalid(format!("cannot read SKILL.md: {error}")))?;
    let source = SkillSource::plugin(skill_md.clone(), plugin_name.to_string());
    crate::skills::parse_skill(&contents, source, Some(&skill_md))
        .map_err(|error| Unusable::Invalid(error.to_string()))
}

fn load_mcp_component(
    manifest: &manifest::PluginManifest,
    root: &Path,
    plugins_root: &Path,
    problems: &mut Vec<String>,
) -> (Vec<(String, McpServerConfig)>, Vec<InvalidMcpServer>) {
    let mcp_path = root.join("mcp.json");
    if !mcp_path.exists() {
        return (Vec::new(), Vec::new());
    }
    if !mcp_path.is_file() {
        problems.push("mcp.json exists but is not a regular file".to_string());
        return (Vec::new(), Vec::new());
    }
    let mcp_path = match contain::contained_path(root, &mcp_path) {
        Ok(path) => path,
        Err(error) => {
            problems.push(format!("MCP component invalid: {error}"));
            return (Vec::new(), Vec::new());
        }
    };
    let text = match std::fs::read_to_string(&mcp_path) {
        Ok(text) => text,
        Err(error) => {
            problems.push(format!("cannot read mcp.json: {error}"));
            return (Vec::new(), Vec::new());
        }
    };

    let storage_root = match contain::canonical_root(plugins_root) {
        Ok(root) => root,
        Err(error) => {
            problems.push(format!("MCP component invalid: {error}"));
            return (Vec::new(), Vec::new());
        }
    };
    let data_tail = format!("data/{}", manifest.name);
    let data_dir = match contain::resolve_in_root(&storage_root, &data_tail) {
        Ok(path) => path,
        Err(error) => {
            problems.push(format!("MCP component invalid: {error}"));
            return (Vec::new(), Vec::new());
        }
    };
    let outcome =
        mcp_adapter::load_plugin_mcp(&text, &manifest.name, root, &storage_root, &data_dir);
    if let Some(reason) = outcome.disabled_reason {
        problems.push(format!("MCP disabled for plugin: {reason}"));
    }
    for invalid in &outcome.invalid {
        problems.push(format!(
            "invalid MCP server `{}`: {}",
            invalid.identity, invalid.error
        ));
    }
    for skipped in &outcome.skipped_unsupported {
        problems.push(format!(
            "skipping MCP server `{skipped}`: transport not supported by this Rho build"
        ));
    }
    (outcome.servers, outcome.invalid)
}

/// Emit diagnostics for one plugin load pass.
pub(crate) fn log(report: &PluginLoadReport) {
    for entry in &report.plugins {
        match entry.status {
            PluginStatus::Rejected => {
                for problem in &entry.problems {
                    tracing::warn!(
                        plugin = %entry.name,
                        root = %entry.root,
                        problem = %problem,
                        "rejecting Agent Plugin; supported components: {SUPPORTED_COMPONENTS}"
                    );
                }
            }
            PluginStatus::Shadowed => {
                tracing::warn!(
                    plugin = %entry.name,
                    root = %entry.root,
                    "Agent Plugin shadowed by a higher-precedence plugin root"
                );
            }
            PluginStatus::Disabled => {
                tracing::info!(
                    plugin = %entry.name,
                    root = %entry.root,
                    "Agent Plugin disabled; components inactive for new sessions"
                );
            }
            PluginStatus::Untrusted => {
                tracing::warn!(
                    plugin = %entry.name,
                    root = %entry.root,
                    "project Agent Plugin inactive: workspace not trusted; set {TRUST_PROJECT_PLUGINS_ENV}=1 to activate its components"
                );
            }
            PluginStatus::Loaded => {
                for problem in &entry.problems {
                    tracing::warn!(
                        plugin = %entry.name,
                        problem = %problem,
                        "Agent Plugin component problem"
                    );
                }
                if entry.problems.is_empty() {
                    tracing::debug!(
                        plugin = %entry.name,
                        skills = entry.skill_count,
                        mcp_servers = entry.mcp_server_count,
                        agent_files = entry.agent_file_count,
                        "loaded Agent Plugin"
                    );
                }
            }
        }
    }
}

impl PluginLoadReport {
    pub(crate) fn summary(&self) -> PluginLoadSummary {
        let mut summary = PluginLoadSummary {
            discovered: !self.plugins.is_empty(),
            ..PluginLoadSummary::default()
        };
        for entry in &self.plugins {
            match entry.status {
                PluginStatus::Loaded => {
                    summary.loaded += 1;
                    summary.problems += entry.problems.len();
                    summary.skills += entry.skill_count;
                    summary.mcp_servers += entry.mcp_server_count;
                    summary.agent_files += entry.agent_file_count;
                }
                PluginStatus::Disabled => {
                    summary.disabled += 1;
                    summary.problems += entry.problems.len();
                }
                PluginStatus::Untrusted => {
                    summary.untrusted += 1;
                    summary.problems += entry.problems.len();
                }
                PluginStatus::Rejected => summary.rejected += 1,
                PluginStatus::Shadowed => {}
            }
        }
        summary
    }

    pub(crate) fn find(&self, name: &str) -> Option<&PluginReportEntry> {
        self.plugins.iter().find(|entry| entry.name == name)
    }

    /// Prefer the package that is active in the session when several entries
    /// share a name. Untrusted, disabled, and rejected copies stay reachable
    /// when nothing is loaded.
    pub(crate) fn inspect(&self, name: &str) -> Option<&PluginReportEntry> {
        self.plugins
            .iter()
            .find(|entry| entry.name == name && entry.status.activates())
            .or_else(|| {
                self.plugins
                    .iter()
                    .find(|entry| entry.name == name && entry.status != PluginStatus::Shadowed)
            })
            .or_else(|| self.find(name))
    }
}
