//! What a file can call and choose, each made of the Rust type it is read into.
use anyhow::{anyhow, Result};
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{
    de::{value::Error, DeserializeOwned, Error as _, Visitor},
    forward_to_deserialize_any, Deserialize, Deserializer,
};
use serde_json::{Map, Value as Json};
use starlark::{environment::GlobalsBuilder, syntax::ast::Expr, syntax::AstModule};

/// A call with named fields: `provider(id = "...")`.
pub(crate) struct Thing {
    pub(crate) name: String,
    /// The field that can come first, without its name.
    pub(crate) first: Option<&'static str>,
    check: fn(Json) -> serde_json::Result<()>,
}

impl Thing {
    pub(crate) fn of<T: DeserializeOwned + JsonSchema>() -> Self {
        Self {
            name: T::schema_name().into_owned(),
            first: None,
            check: |fields| serde_json::from_value::<T>(fields).map(drop),
        }
    }

    pub(crate) fn first(self, field: &'static str) -> Self {
        let first = Some(field);
        Self { first, ..self }
    }

    /// The call as [`Call`] reads it, once its fields are right.
    pub(crate) fn call(&self, fields: Map<String, Json>) -> Result<Json> {
        let name = &self.name;
        let fields = Json::Object(fields);
        (self.check)(fields.clone()).map_err(|why| anyhow!("{name}(): {why}"))?;
        Ok(Json::from_iter([(name.clone(), fields)]))
    }
}

/// The value of a field that takes a call of `T`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call<T>(pub T);

impl<'de, T: DeserializeOwned + JsonSchema> Deserialize<'de> for Call<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = T::schema_name();
        let mut call = Json::deserialize(deserializer)?;
        match call.get_mut(&*name) {
            Some(fields) => serde_json::from_value(fields.take()).map(Self),
            None => return Err(D::Error::custom(format!("expected {name}()"))),
        }
        .map_err(D::Error::custom)
    }
}

impl<T: JsonSchema> JsonSchema for Call<T> {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        T::schema_name()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        generator.subschema_for::<T>()
    }
}

/// A function of the file.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename = "function", deny_unknown_fields)]
pub struct Function {
    /// Its name.
    pub function: String,
}

/// An enum without data, whose serde names are how a file writes its values:
/// `Format.ANTHROPIC`.
pub struct Choice {
    pub(crate) name: &'static str,
    values: &'static [&'static str],
}

impl Choice {
    /// Serde tells an enum's names to whoever asks for one of its values.
    pub fn of<T: DeserializeOwned>() -> Self {
        let mut values: &[&str] = &[];
        let _ = T::deserialize(Asked(&mut values));
        let first = values.first().and_then(|value| value.split_once('.'));
        let (name, _) = first.expect("an enum whose values are written Name.VALUE");
        Self { name, values }
    }

    /// `of.value` as text, which is the value in scripts and for serde.
    /// `None` if `choices` has no `of`.
    pub(crate) fn find(choices: &[Self], of: &str, value: &str) -> Option<Result<&'static str>> {
        let choice = choices.iter().find(|choice| choice.name == of)?;
        let written = format!("{of}.{value}");
        let known = choice.values.iter().find(|known| **known == written);
        Some(known.copied().ok_or_else(|| {
            let short: Vec<_> = choice.values.iter().map(|v| &v[of.len() + 1..]).collect();
            anyhow!("{of} has no {value}. Use {}", one_of(&short))
        }))
    }

    pub(crate) fn add_to(&self, builder: &mut GlobalsBuilder) {
        builder.namespace(self.name, |builder| {
            for value in self.values {
                builder.set(&value[self.name.len() + 1..], *value);
            }
        });
    }

    /// Refuses a file that names a value there isn't, wherever it does.
    pub(crate) fn check(choices: &[Self], ast: &AstModule) -> Result<()> {
        fn walk(
            expr: &starlark::syntax::ast::AstExpr,
            check: &mut dyn FnMut(&starlark::syntax::ast::AstExpr),
        ) {
            check(expr);
            expr.node.visit_expr(|inner| walk(inner, check));
        }
        let mut wrong = None;
        let mut check = |expr: &starlark::syntax::ast::AstExpr| {
            if let Expr::Dot(of, value) = &expr.node {
                if let Expr::Identifier(of) = &of.node {
                    let found = Self::find(choices, &of.node.ident, &value.node);
                    if let Some(Err(why)) = found {
                        wrong.get_or_insert(crate::reader::at(ast, expr, why));
                    }
                }
            }
        };
        ast.statement().visit_expr(|expr| walk(expr, &mut check));
        wrong.map_or(Ok(()), Err)
    }
}

/// `A`, `A or B`, `A, B or C`.
pub(crate) fn one_of<T: AsRef<str>>(all: &[T]) -> String {
    let all: Vec<_> = all.iter().map(AsRef::as_ref).collect();
    match all.as_slice() {
        [rest @ .., last] if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        one => one.concat(),
    }
}

struct Asked<'a>(&'a mut &'static [&'static str]);

impl<'de> Deserializer<'de> for Asked<'_> {
    type Error = Error;

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        values: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Error> {
        *self.0 = values;
        Err(Error::custom("only asked for its names"))
    }

    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Error> {
        Err(Error::custom("not an enum"))
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
        option unit unit_struct newtype_struct seq tuple tuple_struct map struct identifier
        ignored_any
    }
}
