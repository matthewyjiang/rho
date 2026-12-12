//! Exact CLIProxyAPI wire IDs into the shared models.dev tree.

use std::collections::HashMap;

use rusqlite::{params, Transaction};

use super::{
    decode_cached_row, document::ModelsDevCanonicalCatalog, with_models_dev_cache, CacheFreshness,
    ModelMetadata, MODEL_ID_CATALOG_CACHE_PROVIDER,
};

pub(super) enum IndexUpdate<'a> {
    Required(&'a ModelsDevCanonicalCatalog),
    IfPresent(&'a ModelsDevCanonicalCatalog),
}

/// Only index this snapshot's complete tree rows. The tree itself also holds
/// stale rows for offline model-id hosts, which cannot establish identity.
pub(super) fn replace_index<'a>(
    tx: &Transaction<'_>,
    update: IndexUpdate<'_>,
    tree_ids: impl Iterator<Item = &'a str>,
) -> rusqlite::Result<()> {
    // A model-id-only process also refreshes the tree. Check under its writer
    // lock so a concurrent first proxy hydrate cannot leave the index behind.
    let canonical = match update {
        IndexUpdate::Required(catalog) => catalog,
        IndexUpdate::IfPresent(catalog) => {
            if !tx.table_exists(None, "cliproxyapi_model_ids")? {
                return Ok(());
            }
            catalog
        }
    };
    // Count even labs whose serving row was incomplete and won't be indexed.
    let mut labs = HashMap::new();
    for (id, _) in canonical.iter() {
        if let Some((lab, model)) = id.split_once('/') {
            labs.entry(model)
                .and_modify(|unique| *unique = None)
                .or_insert(Some(lab));
        }
    }

    tx.execute_batch(
        "create table if not exists cliproxyapi_model_ids (
            wire_id text primary key, tree_id text not null
         ) without rowid;
         delete from cliproxyapi_model_ids;",
    )?;
    let mut insert = tx.prepare("insert into cliproxyapi_model_ids values (?1, ?2)")?;
    for id in tree_ids {
        let Some((lab, model)) = id.split_once('/') else {
            continue;
        };
        if lab.is_empty() || model.is_empty() {
            continue;
        }
        insert.execute(params![id, id])?;
        if !model.contains('/') && labs.get(model).copied().flatten() == Some(lab) {
            insert.execute(params![model, id])?;
        }
    }
    Ok(())
}

pub(super) fn resolve(
    model: &str,
    explicit: Option<(String, String)>,
    freshness: CacheFreshness,
) -> Option<ModelMetadata> {
    let remapped;
    let wire_id = if let Some((source, id)) = explicit {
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
        remapped = format!("{source}/{id}");
        &remapped
    } else {
        model
    };

    let (tree_id, contents, version): (String, String, i64) = with_models_dev_cache(|connection| {
        connection.query_row(
            "select model, metadata_json, cache_version from cliproxyapi_model_ids
             join model_metadata on provider = ?1 and model = tree_id where wire_id = ?2",
            params![MODEL_ID_CATALOG_CACHE_PROVIDER, wire_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
    })
    .ok()?
    .ok()?;
    let (source, id) = tree_id.split_once('/')?;
    let row = decode_cached_row(&contents, version, freshness)?;
    Some(super::overrides::apply_builtin_overrides(source, id, row))
}
