//! Reads a file's `extension(...)` without running any of it.
use std::fmt::Display;

use anyhow::{anyhow, Result};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value as Json};
use starlark::syntax::{
    ast::{Argument, AstExpr, AstLiteral, Expr},
    AstModule,
};

use crate::{
    declaration::{first, functions},
    language::{Extension, CHOICES, THINGS},
    things::{Call, Choice},
};

/// Everything a file says about itself. An error says its line.
pub fn read(name: &str, source: String) -> Result<Extension> {
    let ast = crate::parse(name, source)?;
    let start = first(&ast)?;
    let Call(extension) = serde_json::from_value(value(&ast, start)?).map_err(|why| {
        at(
            &ast,
            start,
            format!("start the file with extension(): {why}"),
        )
    })?;
    Ok(extension)
}

/// What the file says at `expr`, such as one field of its `extension()`.
pub fn declared<T: DeserializeOwned>(ast: &AstModule, expr: &AstExpr) -> Result<T> {
    serde_json::from_value(value(ast, expr)?).map_err(|why| at(ast, expr, why))
}

pub(crate) fn at(ast: &AstModule, expr: &AstExpr, why: impl Display) -> anyhow::Error {
    let line = ast.file_span(expr.span).resolve_span().begin.line + 1;
    anyhow!("line {line}: {why}")
}

fn value(ast: &AstModule, expr: &AstExpr) -> Result<Json> {
    let wrong = |why: &dyn Display| at(ast, expr, why);
    Ok(match &expr.node {
        Expr::Literal(AstLiteral::String(text)) => Json::from(text.node.as_str()),
        Expr::Literal(AstLiteral::Int(number)) => {
            let number = number.node.to_string().parse::<i64>();
            Json::from(number.map_err(|_| wrong(&"a number here must fit in 64 bits"))?)
        }
        Expr::Literal(AstLiteral::Float(number)) => Json::from(number.node),
        Expr::Minus(number) => match value(ast, number)? {
            Json::Number(number) => match number.as_i64() {
                Some(whole) => Json::from(-whole),
                None => Json::from(number.as_f64().map(|number| -number)),
            },
            _ => return Err(wrong(&"expected a number after the minus")),
        },
        Expr::Identifier(name) => match name.node.ident.as_str() {
            "True" => Json::from(true),
            "False" => Json::from(false),
            "None" => Json::Null,
            name if functions(ast).any(|known| known == name) => {
                Json::from_iter([("function", name)])
            }
            name => return Err(wrong(&format!("the file has no function {name}"))),
        },
        Expr::List(items) => items
            .iter()
            .map(|item| value(ast, item))
            .collect::<Result<_>>()?,
        Expr::Dict(entries) => {
            let mut fields = Map::new();
            for (key, entry) in entries {
                let Json::String(name) = value(ast, key)? else {
                    return Err(at(ast, key, "expected text before the colon"));
                };
                if fields.contains_key(&name) {
                    return Err(at(ast, key, format!("{name} is there twice")));
                }
                fields.insert(name, value(ast, entry)?);
            }
            Json::Object(fields)
        }
        Expr::Dot(of, name) => {
            let found = match &of.node {
                Expr::Identifier(of) => Choice::find(&CHOICES, &of.node.ident, &name.node),
                _ => None,
            };
            let found = found.unwrap_or_else(|| Err(anyhow!("Rho has no {}", expr.node)));
            Json::from(found.map_err(|why| wrong(&why))?)
        }
        Expr::Call(called, args) => {
            let thing = match &called.node {
                Expr::Identifier(name) => THINGS.iter().find(|it| it.name == name.node.ident),
                _ => None,
            };
            let thing = thing.ok_or_else(|| wrong(&format!("Rho has no {}()", called.node)))?;
            let mut fields = Map::new();
            for (index, arg) in args.args.iter().enumerate() {
                let (name, field) = match (&arg.node, thing.first) {
                    (Argument::Named(name, field), _) => (name.node.as_str(), field),
                    (Argument::Positional(field), Some(first)) if index == 0 => (first, field),
                    _ => return Err(wrong(&format!("{}() takes named fields", thing.name))),
                };
                if fields.insert(name.to_owned(), value(ast, field)?).is_some() {
                    return Err(at(ast, field, format!("{name} is there twice")));
                }
            }
            thing.call(fields).map_err(|why| wrong(&why))?
        }
        _ => {
            return Err(wrong(
                &"Rho reads this part without running your code, so write the value itself",
            ))
        }
    })
}
