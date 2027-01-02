//! Inventory reads the declaration without evaluating even the module body.
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use rho_sdk::ProcessEnvironment;
use starlark::syntax::{
    ast::{Argument, AstExpr, AstLiteral, Expr, Stmt},
    AstModule,
};

#[derive(Default)]
pub struct Definition {
    pub guard: bool,
    pub api: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub runs: Vec<String>,
    pub writes: Vec<String>,
    pub(super) settings: Vec<rho_protocol::ExtensionSetting>,
}

pub(super) fn literal(expr: &AstExpr) -> Result<&str> {
    let Expr::Literal(AstLiteral::String(value)) = &expr.node else {
        bail!("expected a string literal in extension()")
    };
    Ok(&value.node)
}

pub(super) fn named_call<'a>(expr: &'a AstExpr, name: &str) -> Result<Vec<(&'a str, &'a AstExpr)>> {
    let Expr::Call(function, args) = &expr.node else {
        bail!("expected {name}()")
    };
    ensure!(
        matches!(&function.node, Expr::Identifier(id) if id.ident == name),
        "expected {name}()"
    );
    let mut seen = std::collections::HashSet::new();
    let mut fields = Vec::new();
    for arg in &args.args {
        let Argument::Named(key, value) = &arg.node else {
            bail!("{name}() takes named arguments")
        };
        let key = key.node.as_str();
        ensure!(seen.insert(key), "duplicate {name} field {key}");
        fields.push((key, value));
    }
    Ok(fields)
}

impl Definition {
    pub(super) fn read(ast: &AstModule) -> Result<Self> {
        let statements = match &ast.statement().node {
            Stmt::Statements(items) => items.as_slice(),
            _ => std::slice::from_ref(ast.statement()),
        };
        let Some(Stmt::Expression(expr)) = statements.first().map(|s| &s.node) else {
            bail!("start the file with extension()")
        };
        let mut definition = Self {
            guard: statements.iter().any(|stmt| {
                matches!(&stmt.node, Stmt::Def(def) if def.name.node.ident == "guard_command")
            }),
            ..Self::default()
        };
        for (key, value) in named_call(expr, "extension")? {
            match key {
                "api" => definition.api = literal(value)?.into(),
                "name" => definition.name = literal(value)?.into(),
                "version" => definition.version = literal(value)?.into(),
                "description" => definition.description = literal(value)?.into(),
                "settings" => definition.settings = super::settings::declarations(value)?,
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
