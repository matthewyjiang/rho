//! Catalog names for models, for text that people and models read.
//!
//! A model id such as `gpt-5.6-sol` is the fact Rho acts on: it selects the
//! provider route, and it is what a user types back into `/model`. The name is
//! the fact a person recognizes. Both come from caches Rho already fills, so
//! nothing here reaches the network, and nothing here invents a name from an id:
//! an unknown model shows its id alone rather than a guess.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{OnceLock, RwLock},
};

use crate::model::{catalog, models_dev, provider_models};

/// Names resolved this process, including the models that have none.
///
/// These lookups sit on hot paths: every delegated run listing formats one.
/// Memoizing names avoids querying and decoding catalog rows for each listing,
/// even though the underlying SQLite connections are also reused.
///
/// A cached answer is dropped when a catalog write lands for that provider, so
/// a name that arrives during a session reaches the next text that names the
/// model. Text already produced is never revisited: an entry only changes when
/// the catalog underneath it does.
#[derive(Default)]
struct NameCache {
    names: HashMap<NameKey, Option<String>>,
    /// [`unambiguous_model_display_name`] answers, dropped with `names`.
    unambiguous: HashMap<NameKey, Option<String>>,
    /// Bumped by every catalog write. A lookup reads it before touching sqlite
    /// and caches its answer only if it still holds, so a write that lands
    /// while a lookup is in flight cannot be overwritten by the older answer.
    generation: u64,
}

#[derive(Hash, PartialEq, Eq)]
struct NameKey {
    provider: String,
    model: String,
    // Parallel fixtures use thread-local databases, not the process defaults.
    catalog_fixture: Option<PathBuf>,
    provider_fixture: Option<PathBuf>,
}

fn cache() -> &'static RwLock<NameCache> {
    static CACHE: OnceLock<RwLock<NameCache>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(NameCache::default()))
}

/// Catalog name for `provider/model`, or `None` when no catalog carries one.
///
/// The models.dev catalog wins because its names are curated across providers
/// (`GPT-5.6 Sol`, `Claude Fable 5`). A provider's own model list is the
/// fallback, and only when it named the model: discovery stores the id as the
/// display name for providers that publish no name, and echoing the id back as
/// a name would be noise.
///
/// Resolved once per process; see [`NameCache`].
pub fn model_display_name(provider: &str, model: &str) -> Option<String> {
    memoized(Answers::Names, provider, model, read_model_display_name)
}

/// [`model_display_name`], or `None` when another locally known model from
/// the same provider carries the same name.
///
/// For text that names one model on its own, such as a status line: two
/// models with one name (`gpt-5.6-sol` and `gpt-5.6-sol-pro`, both
/// `GPT-5.6 Sol`) would read alike there, so each keeps its id instead.
/// Resolved once per process like names; see [`NameCache`].
pub fn unambiguous_model_display_name(provider: &str, model: &str) -> Option<String> {
    memoized(Answers::Unambiguous, provider, model, |provider, model| {
        let name = model_display_name(provider, model)?;
        let shared = catalog::locally_known_models()
            .iter()
            .filter(|entry| entry.provider == provider && entry.model != model)
            .any(|entry| model_display_name(&entry.provider, &entry.model).as_ref() == Some(&name));
        (!shared).then_some(name)
    })
}

/// Which memoized lookup a [`NameCache`] map holds.
#[derive(Clone, Copy)]
enum Answers {
    Names,
    Unambiguous,
}

impl NameCache {
    fn answers(&self, answers: Answers) -> &HashMap<NameKey, Option<String>> {
        match answers {
            Answers::Names => &self.names,
            Answers::Unambiguous => &self.unambiguous,
        }
    }

    fn answers_mut(&mut self, answers: Answers) -> &mut HashMap<NameKey, Option<String>> {
        match answers {
            Answers::Names => &mut self.names,
            Answers::Unambiguous => &mut self.unambiguous,
        }
    }
}

/// Looks `provider/model` up among `answers`, computing and storing the
/// answer with `read` on a miss.
fn memoized(
    answers: Answers,
    provider: &str,
    model: &str,
    read: impl FnOnce(&str, &str) -> Option<String>,
) -> Option<String> {
    // Publication can change the endpoint between key selection and the
    // underlying read. Include both in the invalidation window.
    let generation = cache().read().expect("model name cache").generation;
    let key = NameKey {
        provider: provider_models::cache_key(provider).to_string(),
        model: model.to_string(),
        catalog_fixture: models_dev::test_cache_dir(),
        provider_fixture: provider_models::test_cache_dir(),
    };
    {
        let cache = cache().read().expect("model name cache");
        if let Some(name) = cache.answers(answers).get(&key) {
            return name.clone();
        }
    }
    // `read` may look other names up, so the lock is not held across it.
    let name = read(provider, model);
    let mut cache = cache().write().expect("model name cache");
    if cache.generation == generation {
        cache.answers_mut(answers).insert(key, name.clone());
    }
    name
}

fn read_model_display_name(provider: &str, model: &str) -> Option<String> {
    if let Some(name) = models_dev::cached_model_metadata(provider, model)
        .and_then(|metadata| metadata.display_name)
    {
        return Some(name);
    }
    provider_models::cached_provider_model(provider, model)
        .map(|entry| entry.display_name)
        .filter(|name| name != model)
}

/// Drops this provider's resolved names so the next lookup reads the catalog.
///
/// Every catalog write calls this. Without it a lookup that missed keeps its
/// `None` for the rest of the process, which defeats the startup prefetch on the
/// launch that needs it: the system prompt asks for every name it wants before
/// a download can finish, so the names would first appear on the next launch.
pub(crate) fn forget_provider_display_names(provider: &str) {
    let mut cache = cache().write().expect("model name cache");
    cache.names.retain(|key, _| key.provider != provider);
    cache.unambiguous.retain(|key, _| key.provider != provider);
    cache.generation += 1;
}

/// Drops every resolved name, misses included, so the next lookup reads
/// the catalogs again. For a process that learns another process rewrote
/// them, as a daemon does when a client refreshed the model lists.
pub fn forget_model_display_names() {
    let mut cache = cache().write().expect("model name cache");
    cache.names.clear();
    cache.unambiguous.clear();
    cache.generation += 1;
}

/// Drops resolved names so a test can write a catalog row and read it back.
#[doc(hidden)]
pub fn clear_model_display_name_cache_for_tests() {
    forget_model_display_names();
}

/// Clears the process-global display-name cache on enter and drop.
///
/// Catalog fixtures swap the sqlite path for the duration of a test; without a
/// teardown clear, a name resolved against that fixture can leak into later
/// tests that never touch the fixture path.
#[doc(hidden)]
pub struct ModelDisplayNameCacheGuard;

impl Default for ModelDisplayNameCacheGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl ModelDisplayNameCacheGuard {
    #[doc(hidden)]
    pub fn new() -> Self {
        clear_model_display_name_cache_for_tests();
        Self
    }
}

impl Drop for ModelDisplayNameCacheGuard {
    fn drop(&mut self) {
        clear_model_display_name_cache_for_tests();
    }
}

/// `provider/model (Catalog Name)`, or `provider/model` when no name is known.
///
/// The id stays first and always present: it is the part a caller can act on.
pub fn model_reference_with_display_name(provider: &str, model: &str) -> String {
    let reference = crate::provider::model_reference(provider, model);
    match model_display_name(provider, model) {
        Some(name) => format!("{reference} ({name})"),
        None => reference,
    }
}

/// Waits for one full models.dev catalog hydrate when names can still arrive.
///
/// Call this before text that will call [`model_display_name`] or
/// [`model_reference_with_display_name`] and will not be rewritten (system
/// prompt lines). A warm snapshot is free. Mid-session switch notices rely on
/// the hydrate that interactive startup already awaited; they do not call this.
///
/// Returns how many rows the hydrate wrote.
pub async fn ensure_model_catalog_names() -> usize {
    models_dev::ensure_models_dev_catalog().await
}

#[cfg(test)]
#[path = "display_name_tests.rs"]
mod tests;
