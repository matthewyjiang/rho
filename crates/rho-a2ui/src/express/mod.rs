//! A2UI Express, the compact notation a model writes a surface in: its
//! parser, its compiler to v1.0 messages, its decompiler, and the prompt
//! that teaches it.

use std::collections::{BTreeMap, HashSet};

use crate::catalog::Catalog;
use crate::validate::CatalogValidator;

mod compile;
mod decompile;
mod error;
mod lexer;
mod parser;
mod prompt;
mod signature;

pub use error::{ErrorKind, ExpressError, Position};
pub use prompt::{AllowedMessage, Framing, PromptOptions};

use signature::{FunctionSignature, Signatures};

/// The surface id a block compiles against when it names none and the
/// caller has no better one.
pub const DEFAULT_SURFACE_ID: &str = "default_surface";

/// The protocol version Express compiles to.
const VERSION: &str = "1.0";

/// The Express format for a set of catalogs: compiles blocks into A2UI v1.0
/// messages, writes messages back as Express, and renders the prompt that
/// teaches a model the notation.
///
/// Building one reads every catalog's signatures and compiles its
/// validation schema, unless a clone of the catalog has it already, so build
/// it once per set of catalogs and keep it.
///
/// [`Express::new`] names a single catalog on the surface, or each of
/// several catalogs on its components and calls. [`Express::with_default`]
/// combines these: the surface names the default, and only components and
/// calls outside it name their own catalog.
#[derive(Debug, Clone)]
pub struct Express {
    catalogs: Vec<Catalog>,
    ids: CatalogIds,
    signatures: Vec<Signatures>,
    validators: Vec<CatalogValidator>,
    system: BTreeMap<String, FunctionSignature>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CatalogIds {
    SurfaceDefault,
    PerUse,
}

impl Express {
    /// Prepares the format for `catalogs`. When several define a name,
    /// the caller must disambiguate it with `catalogId=`.
    ///
    /// # Errors
    ///
    /// An [`ErrorKind::Catalog`] error when there is no catalog, two share
    /// an id, or a catalog's schemas do not compile.
    pub fn new(catalogs: Vec<Catalog>) -> Result<Self, ExpressError> {
        let ids = if catalogs.len() == 1 {
            CatalogIds::SurfaceDefault
        } else {
            CatalogIds::PerUse
        };
        Self::build(catalogs, ids)
    }

    /// Teaches the components and functions of `default` and `extras` as
    /// one vocabulary. Surfaces keep `default` even when a later update
    /// first uses a component from another catalog.
    ///
    /// # Errors
    ///
    /// As for [`Self::new`], and also when a component or function name
    /// occurs in more than one catalog.
    pub fn with_default(default: Catalog, extras: Vec<Catalog>) -> Result<Self, ExpressError> {
        let catalogs: Vec<_> = std::iter::once(default).chain(extras).collect();
        let mut names = HashSet::new();
        for catalog in &catalogs {
            for name in catalog
                .components()
                .keys()
                .chain(catalog.functions().keys())
            {
                if !names.insert(name) {
                    return Err(ExpressError::catalog(format!(
                        "the name {name:?} occurs more than once in the combined catalogs"
                    )));
                }
            }
        }
        Self::build(catalogs, CatalogIds::SurfaceDefault)
    }

    fn build(catalogs: Vec<Catalog>, ids: CatalogIds) -> Result<Self, ExpressError> {
        if catalogs.is_empty() {
            return Err(ExpressError::catalog(
                "Express needs at least one catalog to describe",
            ));
        }
        let mut seen = HashSet::new();
        if let Some(catalog) = catalogs.iter().find(|c| !seen.insert(c.id())) {
            return Err(ExpressError::catalog(format!(
                "two catalogs have the id {:?}",
                catalog.id()
            )));
        }
        let validators = catalogs
            .iter()
            .map(CatalogValidator::new)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| ExpressError::catalog(e.to_string()))?;
        Ok(Self {
            ids,
            signatures: catalogs.iter().map(Signatures::new).collect(),
            catalogs,
            validators,
            system: signature::system_functions(),
        })
    }

    /// The catalogs, in the order given.
    pub fn catalogs(&self) -> &[Catalog] {
        &self.catalogs
    }

    /// The functions the agent may call on its own with a standalone call,
    /// which compiles to `callRendererFunction`: those whose
    /// `allowedCallers` admits the agent and that need no user activation,
    /// in catalog order.
    pub fn agent_callable_functions(&self) -> Vec<&str> {
        let mut names: Vec<&str> = Vec::new();
        for signatures in &self.signatures {
            for name in &signatures.function_order {
                let callable = signatures
                    .functions
                    .get(name)
                    .is_some_and(FunctionSignature::agent_callable);
                if callable && !names.contains(&name.as_str()) {
                    names.push(name);
                }
            }
        }
        names
    }

    fn default_catalog(&self) -> Option<&Catalog> {
        (self.ids == CatalogIds::SurfaceDefault).then(|| &self.catalogs[0])
    }

    fn check_default(&self, id: &str) -> Result<(), ExpressError> {
        let index = self.catalog_for(id)?;
        if index != 0 {
            return Err(ExpressError::validation(format!(
                "a surface must use the default catalog, not {id:?}"
            )));
        }
        Ok(())
    }

    /// The index of the catalog with id `id`.
    fn catalog_index(&self, id: &str) -> Option<usize> {
        self.catalogs.iter().position(|c| c.id() == id)
    }
}
