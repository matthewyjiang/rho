//! Pricing for passive history reads. Do not open the shared writable caches.

use rusqlite::{Connection, OpenFlags};

use super::{
    cached_entry, decode_cached_row, models_dev_sqlite_path, overrides, priced_catalog_alias,
    scale_model_cost, CacheFreshness, ModelMetadata,
};

/// A read-only view of built-in API prices for accounting. Does not load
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
    pub fn lookup(&self, provider: &str, model: &str) -> Option<ModelMetadata> {
        crate::provider::builtin_providers()
            .iter()
            .find(|p| p.name == provider)?;
        let (source, scale) = priced_catalog_alias(provider, model).unwrap_or((model, 1));
        let (contents, version) = cached_entry(&self.0, provider, source).ok()?;
        let metadata = decode_cached_row(&contents, version, CacheFreshness::AllowStale)?;
        let metadata = overrides::apply_builtin_overrides(provider, source, metadata);
        metadata.cost_default?;
        Some(scale_model_cost(metadata, scale))
    }
}
