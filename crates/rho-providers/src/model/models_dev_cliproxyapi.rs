//! CLIProxyAPI metadata lookup without rewriting the proxy's wire IDs.

use std::collections::HashMap;

use rusqlite::{params, Transaction};

use super::{
    decode_cached_row, document::ModelsDevCanonicalCatalog, with_models_dev_cache, CacheFreshness,
    ModelMetadata,
};

/// Exact serving rows whose reasoning controls the shared tree cannot express.
pub(super) const PARTIAL_ROWS: &str = "models.dev/cliproxyapi";

pub(super) enum IndexUpdate<'a> {
    Required(&'a ModelsDevCanonicalCatalog),
    IfPresent(&'a ModelsDevCanonicalCatalog),
}

impl<'a> IndexUpdate<'a> {
    /// A model-id-only process also refreshes the tree. Check under its writer
    /// lock so a concurrent first proxy hydrate cannot leave the index behind.
    pub(super) fn catalog(
        self,
        tx: &Transaction<'_>,
    ) -> rusqlite::Result<Option<&'a ModelsDevCanonicalCatalog>> {
        match self {
            Self::Required(catalog) => Ok(Some(catalog)),
            Self::IfPresent(catalog) => Ok(tx
                .table_exists(None, "cliproxyapi_model_sources")?
                .then_some(catalog)),
        }
    }
}

/// Only index the current snapshot. The tree itself also holds stale rows
/// for offline model-id hosts, which cannot establish identity.
pub(super) fn replace_index<'a>(
    tx: &Transaction<'_>,
    canonical: &ModelsDevCanonicalCatalog,
    tree_ids: impl Iterator<Item = (&'a str, &'a str)>,
) -> rusqlite::Result<()> {
    let mut labs = HashMap::new();
    for (id, _) in canonical.iter() {
        if let Some((lab, model)) = id.split_once('/') {
            labs.entry(model)
                .and_modify(|unique| *unique = None)
                .or_insert(Some(lab));
        }
    }

    tx.execute_batch(
        "create table if not exists cliproxyapi_model_sources (
            wire_id text primary key, tree_id text not null, source text not null
         ) without rowid;
         delete from cliproxyapi_model_sources;",
    )?;
    let mut insert = tx.prepare("insert into cliproxyapi_model_sources values (?1, ?2, ?3)")?;
    for (source, id) in tree_ids {
        let Some((lab, model)) = id.split_once('/') else {
            continue;
        };
        if lab.is_empty() || model.is_empty() {
            continue;
        }
        insert.execute(params![id, id, source])?;
        if !model.contains('/') && labs.get(model).copied().flatten() == Some(lab) {
            insert.execute(params![model, id, source])?;
        }
    }
    Ok(())
}

pub(super) fn resolve(
    model: &str,
    explicit: Option<(String, String)>,
    freshness: CacheFreshness,
) -> Option<ModelMetadata> {
    if let Some((source, id)) = explicit {
        // Preserve explicit built-in extracts. A custom host's name may instead
        // hold unrelated borrowed rows; only trust its exact tree pair.
        if crate::provider::builtin_providers()
            .iter()
            .any(|d| d.name == source)
        {
            if let Some(row) = super::cached_upstream_row(&source, &id, freshness) {
                return Some(super::overrides::apply_builtin_overrides(&source, &id, row));
            }
        }
        return lookup(&format!("{source}/{id}"), /*route*/ None, freshness);
    }
    lookup(model, Route::parse(model), freshness)
}

pub(super) fn has_exact_row(model: &str) -> bool {
    lookup(model, /*route*/ None, CacheFreshness::AllowStale).is_some()
}

struct Route<'a> {
    bare: &'a str,
    qualified: Option<&'a str>,
}

impl<'a> Route<'a> {
    fn parse(id: &'a str) -> Option<Self> {
        let (_, suffix) = id.split_once('/')?;
        if id
            .split('/')
            .any(|part| part.is_empty() || part.trim() != part)
        {
            return None;
        }
        match suffix.split_once('/') {
            None => Some(Self {
                bare: suffix,
                qualified: None,
            }),
            Some((_, bare)) if !bare.contains('/') => Some(Self {
                bare,
                qualified: Some(suffix),
            }),
            Some(_) => None,
        }
    }
}

fn lookup(
    wire_id: &str,
    route: Option<Route<'_>>,
    freshness: CacheFreshness,
) -> Option<ModelMetadata> {
    // Prefer the full ID in the same snapshot. Only the bare index key proves
    // a unique canonical lab; a qualified tree key alone may name a reseller.
    let (tree_id, contents, version): (String, String, i64) = with_models_dev_cache(|connection| {
        connection.query_row(
            "select model, metadata_json, cache_version from cliproxyapi_model_sources
             join model_metadata on provider = source and model = tree_id
             where wire_id = ?1 or (wire_id = ?2 and (?3 is null or tree_id = ?3))
             order by wire_id = ?1 desc limit 1",
            params![
                wire_id,
                route.as_ref().map(|r| r.bare),
                route.and_then(|r| r.qualified)
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
    })
    .ok()?
    .ok()?;
    let (source, id) = tree_id.split_once('/')?;
    let row = decode_cached_row(&contents, version, freshness)?;
    Some(super::overrides::apply_builtin_overrides(source, id, row))
}
