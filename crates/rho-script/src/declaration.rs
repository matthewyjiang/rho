//! Reads what a file says about itself, without running it.
use anyhow::{bail, ensure, Context, Result};
use serde_json::{Map, Value as Json};
use starlark::syntax::{
    ast::{Argument, AstExpr, AstLiteral, Expr, Stmt},
    AstModule,
};

/// Everything the `extension()` of a file says, each field as [`data`].
pub fn read(name: &str, source: String) -> Result<Json> {
    let ast = crate::parse(name, source)?;
    named_data(fields(&ast)?)
}

/// The fields of the `extension()` a file starts with.
pub fn fields(ast: &AstModule) -> Result<Vec<(&str, &AstExpr)>> {
    let Some(Stmt::Expression(first)) = statements(ast).first().map(|first| &first.node) else {
        bail!("start the file with extension()")
    };
    named_call(first, "extension")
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
/// lists and dictionaries. `kind(field = value)` reads as
/// `{"kind": {"field": value}}`, and the name of a function as
/// `{"function": name}`.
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
        Expr::Identifier(name) => Json::from_iter([("function", name.node.ident.as_str())]),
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
        Expr::Call(function, _) => {
            let Expr::Identifier(kind) = &function.node else {
                bail!("expected a name before the parentheses")
            };
            let kind = &kind.node.ident;
            Json::from_iter([(kind.clone(), named_data(named_call(expr, kind)?)?)])
        }
        _ => bail!("extension() values must be literals; Rho reads them without running the file"),
    })
}

fn named_data(fields: Vec<(&str, &AstExpr)>) -> Result<Json> {
    fields
        .into_iter()
        .map(|(key, value)| Ok((key.to_owned(), data(value)?)))
        .collect::<Result<Map<_, _>>>()
        .map(Json::Object)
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
