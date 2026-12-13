//! A private activation per rho home. The URL and key are one immutable
//! credential: no config edit or inference login can send the key elsewhere.

use std::{fs, io::ErrorKind, path::PathBuf};

use anyhow::{ensure, Context};
use rho_providers::credentials::{open_credential_store, CredentialStoreBackend};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::{Host, Url};
use uuid::Uuid;

use crate::{
    config_writer::{edit_lock::acquire_edit_lock, write_atomically},
    credential_store,
};

const STORE_ERROR: &str = "could not access the daemon's CLIProxyAPI monitoring credential";
const ALREADY_SET: &str =
    "monitoring is already configured; run rho daemon cliproxyapi forget before replacing it";

fn path() -> anyhow::Result<PathBuf> {
    Ok(crate::paths::rho_dir()?.join("cliproxyapi-monitor"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Activation {
    backend: CredentialStoreBackend,
    nonce: Uuid,
}

impl Activation {
    pub(super) fn current() -> anyhow::Result<Option<Self>> {
        let marker = match fs::read_to_string(path()?) {
            Ok(marker) => marker,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let (backend, nonce) = marker
            .split_once(':')
            .context("invalid monitor activation")?;
        Ok(Some(Self {
            backend: CredentialStoreBackend::parse(backend)
                .map_err(|_| anyhow::anyhow!(STORE_ERROR))?,
            nonce: nonce.parse()?,
        }))
    }

    fn account(self) -> String {
        format!("monitoring:cliproxyapi:{}", self.nonce)
    }

    pub(super) fn identity(self) -> [u8; 32] {
        Sha256::digest(format!("{}:{}", self.backend.as_str(), self.nonce)).into()
    }

    pub(super) fn load(self) -> Option<Connection> {
        let store = open_credential_store(self.backend).ok()?;
        let secret = store.get_secret_fresh(&self.account()).ok()??;
        let saved: Saved = serde_json::from_str(&secret).ok()?;
        Some(Connection {
            root: management_root(&saved.root)?,
            key: saved.key,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Saved {
    root: String,
    key: String,
}

pub(super) struct Connection {
    pub root: Url,
    pub key: String,
}

pub(crate) struct Setup {
    root: Url,
    backend: CredentialStoreBackend,
}

impl Setup {
    pub(crate) fn prepare(root: &str) -> anyhow::Result<Self> {
        let root = management_root(root).context("expected an HTTPS management URL ending in /v8/management (HTTP only on literal loopback)")?;
        ensure!(Activation::current()?.is_none(), ALREADY_SET);
        Ok(Self {
            root,
            backend: credential_store::saved_policy_backend(None)?.unwrap_or_default(),
        })
    }

    pub(crate) fn save(self, key: String) -> anyhow::Result<()> {
        ensure!(
            !key.is_empty() && key.bytes().all(|b| b.is_ascii_graphic()),
            "invalid management key"
        );
        let file = path()?;
        let _lock = acquire_edit_lock(&file)?;
        ensure!(Activation::current()?.is_none(), ALREADY_SET);
        ensure!(
            credential_store::saved_policy_backend(None)?.unwrap_or_default() == self.backend,
            "credential store changed during setup; start again"
        );
        let active = Activation {
            backend: self.backend,
            nonce: Uuid::new_v4(),
        };
        let store =
            open_credential_store(self.backend).map_err(|_| anyhow::anyhow!(STORE_ERROR))?;
        let saved = serde_json::to_string(&Saved {
            root: self.root.into(),
            key,
        })?;
        store
            .set_secret(&active.account(), &saved)
            .map_err(|_| anyhow::anyhow!(STORE_ERROR))?;
        let marker = format!("{}:{}", active.backend.as_str(), active.nonce);
        if let Err(error) = write_atomically(&file, &marker) {
            store
                .delete_secret(&active.account())
                .map_err(|_| anyhow::anyhow!(STORE_ERROR))?;
            return Err(error);
        }
        Ok(())
    }
}

pub(crate) fn forget() -> anyhow::Result<()> {
    let file = path()?;
    let _lock = acquire_edit_lock(&file)?;
    if let Some(active) = Activation::current()? {
        open_credential_store(active.backend)
            .and_then(|store| store.delete_secret(&active.account()))
            .map_err(|_| anyhow::anyhow!(STORE_ERROR))?;
        fs::remove_file(file)?;
    }
    Ok(())
}

pub(super) fn safe_segment(segment: &str) -> bool {
    !matches!(segment, "" | "." | "..")
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(&b))
}

fn management_root(input: &str) -> Option<Url> {
    let input = input.strip_suffix('/').unwrap_or(input);
    let (authority, path) = input.split_once("://")?.1.split_once('/')?;
    if authority.is_empty()
        || authority.contains(['@', '\\', '%'])
        || input.contains(['?', '#'])
        || input.chars().any(|c| c.is_whitespace() || c.is_control())
        || !input.ends_with("/v8/management")
        || !path.split('/').all(safe_segment)
    {
        return None;
    }
    let url = Url::parse(input).ok()?;
    match (url.scheme(), url.host()?) {
        ("https", _) => Some(url),
        ("http", Host::Ipv4(ip))
            if ip.is_loopback() && authority.split(':').next()? == ip.to_string() =>
        {
            Some(url)
        }
        ("http", Host::Ipv6(ip)) if ip.is_loopback() => Some(url),
        _ => None,
    }
}

#[cfg(test)]
#[path = "binding_tests.rs"]
mod tests;
