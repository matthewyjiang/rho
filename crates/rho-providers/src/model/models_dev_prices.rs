//! Pricing for passive history reads. Do not open the shared writable caches.

use rusqlite::{Connection, OpenFlags};

use super::{
    builtin_override_identity, cached_entry, cliproxyapi::PARTIAL_ROWS, decode_cached_row,
    models_dev_sqlite_path, overrides, priced_catalog_alias, scale_model_cost, CacheFreshness,
    ModelMetadata, MODEL_ID_CATALOG_CACHE_PROVIDER,
};

/// A read-only view of API prices for accounting. Does not load
/// configuration, refresh the catalog, or create or migrate either cache.
pub struct CachedPrices(Connection);

impl CachedPrices {
    /// Missing or unreadable caches leave no prices available.
    pub fn open() -> Option<Self> {
        let connection =
            Connection::open_with_flags(models_dev_sqlite_path(), OpenFlags::SQLITE_OPEN_READ_ONLY)
                .ok()?;
        // Pin the snapshot now. An optional cache must not make a ledger
        // reader wait once per distinct route behind a catalog writer.
        connection.busy_timeout(std::time::Duration::ZERO).ok()?;
        connection.execute_batch("BEGIN").ok()?;
        connection
            .query_row("SELECT EXISTS (SELECT 1 FROM model_metadata)", [], |_| {
                Ok(())
            })
            .ok()?;
        Some(Self(connection))
    }

    /// Current cached metadata for pricing only (possibly stale). Includes
    /// built-in price overrides, not local overrides or discovery aliases.
    /// A route of the user's own, such as CLIProxyAPI, has the price of the
    /// model its `maker/model` id names.
    pub fn lookup(&self, provider: &str, model: &str) -> Option<ModelMetadata> {
        let (source, scale) = priced_catalog_alias(provider, model).unwrap_or((model, 1));
        let builtin = crate::provider::builtin_providers()
            .iter()
            .any(|builtin| builtin.name == provider);
        let (provider, entry) = if builtin {
            (provider, cached_entry(&self.0, provider, source))
        } else {
            let tree = MODEL_ID_CATALOG_CACHE_PROVIDER;
            let entry = cached_entry(&self.0, tree, source)
                .or_else(|_| cached_entry(&self.0, PARTIAL_ROWS, source));
            (tree, entry)
        };
        let (provider, source) = builtin_override_identity(provider, source);
        let metadata = match entry {
            Ok((contents, version)) => {
                let row = decode_cached_row(&contents, version, CacheFreshness::AllowStale)?;
                overrides::apply_builtin_overrides(&provider, &source, row)
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                overrides::fallback_metadata(&provider, &source)?
            }
            Err(_) => return None,
        };
        metadata.cost_default?;
        Some(scale_model_cost(metadata, scale))
    }
}
