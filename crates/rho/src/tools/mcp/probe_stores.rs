//! The credential stores a probe reads a server's secrets and OAuth tokens
//! through, so testing a server never changes what a session would find:
//! [`UnsavedFirst`] for `env_from_secret` and `headers_from_secret` values,
//! [`ScratchWrites`] for a draft's OAuth tokens.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, PoisonError},
};

use rho_providers::credentials::{CredentialError, CredentialResult, CredentialStore};

use super::secrets::account_name;

/// Server `identity`'s secrets as a probe reads them: values a settings
/// form holds and has not stored, by name, before those `saved` holds, if
/// any. Writes are refused. Each value it hands out is kept in `served`, so
/// the probe can keep it out of what it returns. Not `Debug`: it holds
/// secret values.
pub(super) struct UnsavedFirst {
    accounts: BTreeMap<String, String>,
    saved: Option<Arc<dyn CredentialStore>>,
    served: Served,
}

/// The secret values a probe's stores handed out. Clones share them.
#[derive(Clone, Default)]
pub(super) struct Served(Arc<Mutex<Vec<String>>>);

impl Served {
    fn keep(&self, value: &Option<String>) {
        if let Some(value) = value.as_ref().filter(|value| !value.is_empty()) {
            self.lock().push(value.clone());
        }
    }

    /// `text` with each value handed out replaced by `[redacted]`, longest
    /// first, so a value that holds another is replaced whole.
    pub(super) fn redact(&self, text: &str) -> String {
        let mut values = self.lock().clone();
        values.sort_by_key(|value| std::cmp::Reverse(value.len()));
        values.dedup();
        values.iter().fold(text.to_owned(), |text, value| {
            text.replace(value, "[redacted]")
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl UnsavedFirst {
    pub(super) fn new(
        identity: &str,
        unsaved: BTreeMap<String, String>,
        saved: Option<Arc<dyn CredentialStore>>,
        served: Served,
    ) -> Self {
        Self {
            accounts: unsaved
                .into_iter()
                .map(|(name, value)| (account_name(identity, &name), value))
                .collect(),
            saved,
            served,
        }
    }

    fn read(
        &self,
        account: &str,
        saved: impl FnOnce(&dyn CredentialStore) -> CredentialResult<Option<String>>,
    ) -> CredentialResult<Option<String>> {
        let value = match (self.accounts.get(account), &self.saved) {
            (Some(value), _) => Some(value.clone()),
            (None, Some(store)) => saved(store.as_ref())?,
            (None, None) => None,
        };
        self.served.keep(&value);
        Ok(value)
    }
}

impl CredentialStore for UnsavedFirst {
    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        self.read(account, |store| store.get_secret(account))
    }

    fn get_secret_fresh(&self, account: &str) -> CredentialResult<Option<String>> {
        self.read(account, |store| store.get_secret_fresh(account))
    }

    fn environment_variable(&self, name: &str) -> Option<String> {
        // Nothing on a server's start reads one through this store; forward
        // it as a decorator must, and answer as the trait's default does
        // without a store behind.
        match &self.saved {
            Some(store) => store.environment_variable(name),
            None => std::env::var(name).ok(),
        }
    }

    fn set_secret(&self, _account: &str, _secret: &str) -> CredentialResult<()> {
        Err(refused())
    }

    fn delete_secret(&self, _account: &str) -> CredentialResult<bool> {
        Err(refused())
    }
}

fn refused() -> CredentialError {
    CredentialError::StoreUnavailable("an MCP probe changes no stored secret".to_owned())
}

/// `store` with every write kept apart and thrown away with it: a read sees
/// what was written through it, else what `store` holds. A draft's OAuth
/// tokens go through one, so testing a server at another address cannot
/// clear or replace the tokens its saved entry logs in with.
pub(super) struct ScratchWrites {
    store: Arc<dyn CredentialStore>,
    /// Written values by account; `None` for a deleted one.
    written: Mutex<HashMap<String, Option<String>>>,
}

impl ScratchWrites {
    pub(super) fn new(store: Arc<dyn CredentialStore>) -> Self {
        Self {
            store,
            written: Mutex::new(HashMap::new()),
        }
    }

    fn written(&self) -> std::sync::MutexGuard<'_, HashMap<String, Option<String>>> {
        self.written.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl CredentialStore for ScratchWrites {
    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        match self.written().get(account) {
            Some(written) => Ok(written.clone()),
            None => self.store.get_secret(account),
        }
    }

    fn get_secret_fresh(&self, account: &str) -> CredentialResult<Option<String>> {
        match self.written().get(account) {
            Some(written) => Ok(written.clone()),
            None => self.store.get_secret_fresh(account),
        }
    }

    fn environment_variable(&self, name: &str) -> Option<String> {
        self.store.environment_variable(name)
    }

    fn set_secret(&self, account: &str, secret: &str) -> CredentialResult<()> {
        self.written()
            .insert(account.to_owned(), Some(secret.to_owned()));
        Ok(())
    }

    fn delete_secret(&self, account: &str) -> CredentialResult<bool> {
        let existed = self.get_secret(account)?.is_some();
        self.written().insert(account.to_owned(), None);
        Ok(existed)
    }
}

#[cfg(test)]
#[path = "probe_stores_tests.rs"]
mod tests;
