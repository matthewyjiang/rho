//! Inventory reads the declaration without evaluating even the module body.
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use rho_other_agents::control_chars::{escape_controls, LineBreaks};
use rho_pull_requests::script::host::declared_hosts;
use rho_script::{declaration::functions, AstModule};
use rho_sdk::ProcessEnvironment;

/// Names stand in lists, titles and questions. Rho's own have up to 18.
const MAX_NAME_CHARS: usize = 64;
const COMMAND_CALLBACKS: [&str; 3] = ["before_command", "after_command", "guard_command"];

pub struct Definition {
    pub guard: bool,
    pub api: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub runs: Vec<String>,
    pub writes: Vec<String>,
    /// The Git hosts it connects. Such a file handles no commands.
    pub git_hosts: Vec<String>,
    /// The variables their programs get from the login environment.
    pub env: Vec<String>,
    pub(super) settings: Vec<rho_protocol::ExtensionSetting>,
}

impl Definition {
    pub(super) fn read(ast: &AstModule) -> Result<Self> {
        let said = rho_script::declared(ast)?;
        ensure!(
            said.providers.is_empty(),
            "providers cannot be loaded from user extension files yet"
        );
        said.runs.iter().try_for_each(|name| program(name))?;
        said.writes
            .iter()
            .try_for_each(|folder| log_folder(folder))?;
        let settings = super::settings::declared(&said)?;
        let names_variables = !said.env.is_empty();
        let (git_hosts, env) = if said.git_hosts.is_empty() {
            Default::default()
        } else {
            declared_hosts(ast)?
        };
        let definition = Self {
            guard: functions(ast).any(|name| name == "guard_command"),
            api: said.api,
            name: said.name,
            version: said.version,
            description: said.description,
            runs: said.runs,
            writes: said.writes,
            settings,
            git_hosts,
            env,
        };
        ensure!(
            definition.api == "experimental-1",
            "expected api = \"experimental-1\""
        );
        ensure!(
            !definition.version.trim().is_empty() && !definition.name.trim().is_empty(),
            "extension() needs a name and version"
        );
        let chars = definition.name.chars().count();
        ensure!(
            chars <= MAX_NAME_CHARS,
            "name has {chars} characters; the limit is {MAX_NAME_CHARS}"
        );
        ensure!(
            escape_controls(&definition.name, LineBreaks::Escape) == definition.name,
            "name can't contain control or invisible characters"
        );
        ensure!(
            !names_variables || !definition.git_hosts.is_empty(),
            "env only works with git_hosts; command extension programs already get the command's environment"
        );
        if !definition.git_hosts.is_empty() {
            ensure!(
                !functions(ast).any(|name| COMMAND_CALLBACKS.contains(&name)),
                "an extension that connects Git hosts can't also handle commands; use two files"
            );
            ensure!(
                definition.settings.is_empty() && definition.writes.is_empty(),
                "an extension that connects Git hosts can't use settings or writes yet"
            );
        }
        Ok(definition)
    }

    /// The first available base wins; a missing variable can fall back to ~/… .
    pub(super) fn log_root(&self, environment: &ProcessEnvironment) -> Result<PathBuf> {
        for root in &self.writes {
            let (base, relative) = root.split_once('/').context("missing log directory")?;
            let path = match base.strip_prefix('$') {
                Some(name) => rho_tools::process_variable(environment, name)
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from),
                None => rho_other_agents::paths::home_dir(),
            };
            if let Some(path) = path {
                ensure!(path.is_absolute(), "log base must be absolute");
                return Ok(path.join(relative));
            }
        }
        bail!("no declared log directory is available")
    }
}

fn program(name: &str) -> Result<()> {
    ensure!(
        !matches!(name, "" | "." | "..") && !name.contains(['/', '\\', ':', '\0']),
        "runs: {name:?} must be a program name, not a path"
    );
    Ok(())
}

fn log_folder(folder: &str) -> Result<()> {
    let (base, relative) = folder
        .split_once('/')
        .with_context(|| format!("writes: {folder:?} must be ~/folder or $VARIABLE/folder"))?;
    let is_variable = |name: &str| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    ensure!(
        base == "~" || base.strip_prefix('$').is_some_and(is_variable),
        "writes: {folder:?} must start with ~ or an environment variable"
    );
    let mut parts = Path::new(relative).components();
    ensure!(
        !relative.is_empty() && parts.all(|part| matches!(part, Component::Normal(_))),
        "writes: {folder:?} must stay inside its base folder"
    );
    Ok(())
}
