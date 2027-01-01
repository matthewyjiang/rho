use std::collections::HashSet;

use anyhow::{bail, ensure, Context, Result};
use rho_protocol::{ExtensionSetting, ExtensionSettingValue as Value};
use starlark::syntax::ast::{AstExpr, AstLiteral, Expr};

use super::super::definition::{literal, named_call};

fn scalar(expr: &AstExpr) -> Result<Value> {
    match &expr.node {
        Expr::Identifier(id) if id.ident == "True" || id.ident == "False" => {
            Ok(Value::Bool(id.ident == "True"))
        }
        Expr::Literal(AstLiteral::String(value)) => Ok(Value::String(value.node.clone())),
        Expr::Literal(AstLiteral::Int(value)) => Ok(Value::Int(value.node.to_string().parse()?)),
        Expr::Minus(inner) => {
            if let Expr::Literal(AstLiteral::Int(value)) = &inner.node {
                Ok(Value::Int(format!("-{}", value.node).parse()?))
            } else {
                bail!("expected an integer")
            }
        }
        _ => bail!("expected a literal bool, int or string default"),
    }
}

pub(super) fn validate(kind: &str, choices: &[String], value: &Value) -> Result<()> {
    match (kind, value) {
        ("string", Value::String(text)) => ensure!(
            choices.is_empty() || choices.contains(text),
            "choose one of: {choices:?}"
        ),
        ("bool", Value::Bool(_)) | ("int", Value::Int(_)) => {}
        ("bool", _) => bail!("expected a boolean"),
        ("int", _) => bail!("expected an integer"),
        ("string", _) => bail!("expected a string"),
        _ => bail!("unknown setting type {kind:?}"),
    }
    Ok(())
}

pub(in crate::extensions) fn declarations(expr: &AstExpr) -> Result<Vec<ExtensionSetting>> {
    let Expr::List(items) = &expr.node else {
        bail!("settings must be a list of setting() declarations")
    };
    let mut fields = Vec::new();
    let mut seen = HashSet::new();
    for item in items {
        let (mut name, mut kind, mut default, mut description) = (None, None, None, None);
        let mut choices = Vec::new();
        for (key, value) in named_call(item, "setting")? {
            match key {
                "name" => name = Some(literal(value)?),
                "type" => kind = Some(literal(value)?),
                "default" => default = Some(scalar(value)?),
                "description" => description = Some(literal(value)?),
                "choices" => {
                    let Expr::List(options) = &value.node else {
                        bail!("choices must be a non-empty list of distinct strings")
                    };
                    let mut unique = HashSet::new();
                    for option in options {
                        let text = literal(option)?;
                        ensure!(
                            unique.insert(text),
                            "choices must be a non-empty list of distinct strings"
                        );
                        choices.push(text.to_owned());
                    }
                    ensure!(
                        !choices.is_empty(),
                        "choices must be a non-empty list of distinct strings"
                    );
                }
                _ => bail!("unknown setting field {key}"),
            }
        }
        let (Some(name), Some(kind), Some(default), Some(description)) =
            (name, kind, default, description)
        else {
            bail!("setting() needs a name, type, default and description")
        };
        ensure!(!name.trim().is_empty(), "expected a setting name");
        ensure!(seen.insert(name), "duplicate setting {name:?}");
        ensure!(
            choices.is_empty() || kind == "string",
            "choices only apply to string settings"
        );
        validate(kind, &choices, &default)
            .with_context(|| format!("invalid default for {name:?}"))?;
        fields.push(ExtensionSetting::new(
            name.to_owned(),
            description.to_owned(),
            default,
            choices,
        ));
    }
    Ok(fields)
}
