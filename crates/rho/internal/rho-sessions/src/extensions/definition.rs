//! Inventory reads the declaration without evaluating even the module body.
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use rho_other_agents::control_chars::{escape_controls, LineBreaks};
use rho_pull_requests::script::host::declared_hosts;
use rho_script::{
    declaration::{fields, functions, literal},
    language::Tool,
    Call,
};
use rho_sdk::ProcessEnvironment;
use starlark::syntax::{ast::Expr, AstModule};

/// Names stand in lists, titles and questions. Rho's own have up to 18.
const MAX_NAME_CHARS: usize = 64;
const COMMAND_CALLBACKS: [&str; 3] = ["before_command", "after_command", "guard_command"];

#[derive(Default)]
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
    /// The tools it gives the agent.
    pub tools: Vec<Tool>,
    pub(super) settings: Vec<rho_protocol::ExtensionSetting>,
}

impl Definition {
    pub(super) fn read(ast: &AstModule) -> Result<Self> {
        let mut definition = Self {
            guard: functions(ast).any(|name| name == "guard_command"),
            ..Self::default()
        };
        let mut names_variables = false;
        for (key, value) in fields(ast)? {
            match key {
                "api" => definition.api = literal(value)?.into(),
                "name" => definition.name = literal(value)?.into(),
                "version" => definition.version = literal(value)?.into(),
                "description" => definition.description = literal(value)?.into(),
                "settings" => definition.settings = super::settings::declarations(value)?,
                "git_hosts" => (definition.git_hosts, definition.env) = declared_hosts(ast)?,
                "env" => names_variables = true,
                "tools" => {
                    let tools: Vec<Call<Tool>> = rho_script::declared(ast, value)?;
                    definition.tools = tools.into_iter().map(|Call(tool)| tool).collect();
                    Tool::check_all(&definition.tools)?;
                }
                "runs" | "writes" => {
                    let Expr::List(items) = &value.node else {
                        bail!("{key} must be a list of strings")
                    };
                    for item in items {
                        let text = literal(item)?;
                        if key == "runs" {
                            ensure!(
                                !text.is_empty()
                                    && text != "."
                                    && text != ".."
                                    && !text.contains(['/', '\\', ':', '\0']),
                                "expected a program name, not a path"
                            );
                            definition.runs.push(text.to_owned());
                        } else {
                            let (base, relative) = text
                                .split_once('/')
                                .context("expected ~/folder or $VARIABLE/folder")?;
                            ensure!(
                                base == "~"
                                    || base.strip_prefix('$').is_some_and(|v| !v.is_empty()
                                        && v.chars()
                                            .all(|c| c.is_ascii_alphanumeric() || c == '_')),
                                "invalid log root"
                            );
                            ensure!(
                                !relative.is_empty()
                                    && Path::new(relative)
                                        .components()
                                        .all(|c| matches!(c, Component::Normal(_))),
                                "expected a relative log folder"
                            );
                            definition.writes.push(text.to_owned());
                        }
                    }
                }
                _ => bail!("unknown extension field {key}"),
            }
        }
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
                definition.tools.is_empty(),
                "an extension that connects Git hosts can't also have tools; use two files"
            );
            ensure!(
                definition.settings.is_empty() && definition.writes.is_empty(),
                "an extension that connects Git hosts can't use settings or writes yet"
            );
        }
        Ok(definition)
    }

    /// What a review shows of each tool.
    pub fn tools(&self) -> Vec<rho_protocol::ExtensionTool> {
        super::management::wire_tools(self)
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
