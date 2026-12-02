//! The credential stores a probe reads a server's secrets and OAuth tokens
//! through, so testing a server never changes what a session would find:
//! [`UnsavedFirst`] for `env_from_secret` and `headers_from_secret` values,
//! [`ScratchTokens`] for the OAuth tokens of a draft that logs in elsewhere.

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

    /// Records `values` the probe started a server with some other way.
    pub(super) fn extend(&self, values: impl IntoIterator<Item = String>) {
        self.lock()
            .extend(values.into_iter().filter(|value| !value.is_empty()));
    }

    /// `tail`, the end of a server's standard error, as text a person may
    /// see, redacted as [`Self::redact`] does. When it was `cut` from a
    /// longer output, a start that is the end of a value handed out, whose
    /// beginning the cut dropped, is redacted too.
    pub(super) fn tail_text(&self, tail: &[u8], cut: bool) -> Option<String> {
        let tail = self.covered(tail, cut);
        let text = String::from_utf8_lossy(&tail);
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    }

    /// `text` with each value handed out replaced by `[redacted]`. Every
    /// place a value occurs is found first, overlapping ones included, so
    /// two values that share bytes are both hidden whole.
    pub(super) fn redact(&self, text: &str) -> String {
        String::from_utf8_lossy(&self.covered(text.as_bytes(), /*cut*/ false)).into_owned()
    }

    /// `bytes` with each run that is part of a value handed out replaced by
    /// one `[redacted]`: every occurrence of a value, and, when `cut`, the
    /// longest start that is a value's end.
    fn covered(&self, bytes: &[u8], cut: bool) -> Vec<u8> {
        let values = self.lock();
        let mut hidden = vec![false; bytes.len()];
        for value in values.iter().map(String::as_bytes) {
            for start in 0..bytes.len() {
                if bytes[start..].starts_with(value) {
                    hidden[start..start + value.len()].fill(true);
                }
            }
            if cut {
                let fragment = (1..value.len())
                    .map(|from| &value[from..])
                    .find(|end| bytes.starts_with(end));
                if let Some(end) = fragment {
                    hidden[..end.len()].fill(true);
                }
            }
        }
        let mut out = Vec::with_capacity(bytes.len());
        for (index, &byte) in bytes.iter().enumerate() {
            match (hidden[index], index > 0 && hidden[index - 1]) {
                (false, _) => out.push(byte),
                (true, false) => out.extend_from_slice(b"[redacted]"),
                (true, true) => {}
            }
        }
        out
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

/// An empty token store whose writes last only as long as it does: a
/// draft that logs in somewhere its saved entry does not starts without the
/// saved tokens, so they are neither sent to its address nor cleared or
/// replaced by its start. `store` answers only for environment variables.
pub(super) struct ScratchTokens {
    store: Arc<dyn CredentialStore>,
    written: Mutex<HashMap<String, String>>,
}

impl ScratchTokens {
    pub(super) fn new(store: Arc<dyn CredentialStore>) -> Self {
        Self {
            store,
            written: Mutex::new(HashMap::new()),
        }
    }

    fn written(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.written.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl CredentialStore for ScratchTokens {
    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        Ok(self.written().get(account).cloned())
    }

    fn get_secret_fresh(&self, account: &str) -> CredentialResult<Option<String>> {
        self.get_secret(account)
    }

    fn environment_variable(&self, name: &str) -> Option<String> {
        self.store.environment_variable(name)
    }

    fn set_secret(&self, account: &str, secret: &str) -> CredentialResult<()> {
        self.written().insert(account.to_owned(), secret.to_owned());
        Ok(())
    }

    fn delete_secret(&self, account: &str) -> CredentialResult<bool> {
        Ok(self.written().remove(account).is_some())
    }
}

#[cfg(test)]
#[path = "probe_stores_tests.rs"]
mod tests;
