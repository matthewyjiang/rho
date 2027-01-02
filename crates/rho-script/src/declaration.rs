//! Reads what a file says about itself, without running it.
use anyhow::{bail, ensure, Context, Result};
use serde_json::{Map, Value as Json};
use starlark::syntax::{
    ast::{Argument, AstExpr, AstLiteral, Expr, Stmt},
    AstModule,
};

/// The fields of the `extension()` a file starts with.
pub fn fields(ast: &AstModule) -> Result<Vec<(&str, &AstExpr)>> {
    named_call(first(ast)?, "extension")
}

pub(crate) fn first(ast: &AstModule) -> Result<&AstExpr> {
    match statements(ast).first().map(|first| &first.node) {
        Some(Stmt::Expression(first)) => Ok(first),
        _ => bail!("start the file with extension()"),
    }
}

/// The file without the `extension()` it starts with. Every line stays where it
/// was, for the errors that name one.
pub(crate) fn without(ast: AstModule) -> Result<AstModule> {
    fields(&ast)?;
    let file = ast.file_span(statements(&ast)[0].span);
    let (source, read) = (file.file.source(), file.source_span());
    let rest = &source[file.span.end().get() as usize..];
    let blank: String = read.chars().filter(|c| *c == '\n').collect();
    let before = &source[..file.span.begin().get() as usize];
    crate::parse(file.filename(), format!("{before}{blank}{rest}"))
}

/// The functions a file defines at its top level, `b = a` included.
pub fn functions(ast: &AstModule) -> impl Iterator<Item = &str> {
    statements(ast).iter().filter_map(|stmt| match &stmt.node {
        Stmt::Def(def) => Some(def.name.node.ident.as_str()),
        Stmt::Assign(assign) => match &assign.lhs.node {
            starlark::syntax::ast::AssignTarget::Identifier(name) => Some(name.node.ident.as_str()),
            _ => None,
        },
        _ => None,
    })
}

fn statements(ast: &AstModule) -> &[starlark::syntax::ast::AstStmt] {
    match &ast.statement().node {
        Stmt::Statements(items) => items,
        _ => std::slice::from_ref(ast.statement()),
    }
}

/// A declaration's plain data: text, whole numbers, `True`, `False`, `None`,
/// lists and dictionaries.
pub fn data(expr: &AstExpr) -> Result<Json> {
    Ok(match &expr.node {
        Expr::Literal(AstLiteral::String(text)) => Json::from(text.node.as_str()),
        Expr::Literal(AstLiteral::Int(number)) => Json::from(
            number
                .node
                .to_string()
                .parse::<i64>()
                .context("a number here must fit in 64 bits")?,
        ),
        Expr::Identifier(name) if name.node.ident == "True" => Json::from(true),
        Expr::Identifier(name) if name.node.ident == "False" => Json::from(false),
        Expr::Identifier(name) if name.node.ident == "None" => Json::Null,
        Expr::List(items) => items.iter().map(data).collect::<Result<_>>()?,
        Expr::Dict(entries) => {
            let mut fields = Map::new();
            for (key, value) in entries {
                let key = literal(key)?;
                let repeated = fields.insert(key.to_owned(), data(value)?).is_some();
                ensure!(!repeated, "{key} is there twice");
            }
            Json::Object(fields)
        }
        _ => bail!("extension() values must be literals; Rho reads them without running the file"),
    })
}

pub fn literal(expr: &AstExpr) -> Result<&str> {
    let Expr::Literal(AstLiteral::String(value)) = &expr.node else {
        bail!("expected a string literal in extension()")
    };
    Ok(&value.node)
}

pub fn named_call<'a>(expr: &'a AstExpr, name: &str) -> Result<Vec<(&'a str, &'a AstExpr)>> {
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
