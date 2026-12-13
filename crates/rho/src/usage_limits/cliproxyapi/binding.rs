//! A private activation per rho home. The URL and key are one immutable
//! credential: no config edit or inference login can send the key elsewhere.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context};
use rho_protocol::LimitsSectionId;
use rho_providers::{
    credentials::{open_credential_store, CredentialStoreBackend},
    model::catalog,
    provider::CliProxyApi,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::{Host, Url};
use uuid::Uuid;

use crate::{
    config::Config,
    config_writer::{edit_lock::acquire_edit_lock, write_atomically},
    credential_store,
    usage_limits_cache::Binding,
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
    inference: Option<Inference>,
}

/// The inference credential and model cache identity, not the management URL.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Inference([u8; 32]);

impl Inference {
    fn configured(config: &Config) -> Option<Self> {
        let profile = config.providers.proxy()?;
        let base = profile.base_url.as_str().trim_end_matches('/');
        Some(Self(Sha256::digest(base.as_bytes()).into()))
    }

    fn offers_models(self) -> anyhow::Result<bool> {
        let config = Config::load(None)?;
        if Self::configured(&config) != Some(self) {
            return Ok(false);
        }
        let _scope = config.providers.thread_scope()?;
        // The proxy always offers keyless selection too. Check the daemon's
        // endpoint-scoped chat models, not a login, default session or client list.
        let models =
            rho_providers::model::provider_models::cached_provider_models(CliProxyApi::NAME);
        Ok(models.iter().any(|row| {
            catalog::resolve_model_selection_for_provider(
                CliProxyApi::NAME,
                &row.model,
                catalog::SelectionAuthContext::none(),
            )
            .is_ok()
        }))
    }
}

impl Activation {
    pub(super) fn current(audience: super::Audience) -> anyhow::Result<Option<Self>> {
        let active = Self::read(&path()?)?;
        if audience == super::Audience::Device {
            let Some(profile) = active.and_then(|a| a.inference) else {
                return Ok(None);
            };
            if !profile.offers_models()? {
                return Ok(None);
            }
        }
        Ok(active)
    }

    fn read(file: &Path) -> anyhow::Result<Option<Self>> {
        let marker = match fs::symlink_metadata(file) {
            Ok(metadata) if metadata.is_file() => fs::read_to_string(file)?,
            Ok(_) => anyhow::bail!("invalid monitor activation"),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let (backend, nonce) = marker
            .split_once(':')
            .context("invalid monitor activation")?;
        // Pre-association and standalone monitors stay local-only.
        let (nonce, inference) = match nonce.split_once(':') {
            Some((nonce, digest)) => {
                let mut bytes = [0; 32];
                hex::decode_to_slice(digest, &mut bytes)?;
                (nonce, Some(Inference(bytes)))
            }
            None => (nonce, None),
        };
        Ok(Some(Self {
            inference,
            backend: CredentialStoreBackend::parse(backend)
                .map_err(|_| anyhow::anyhow!(STORE_ERROR))?,
            nonce: nonce.parse()?,
        }))
    }

    fn account(self) -> String {
        format!("monitoring:cliproxyapi:{}", self.nonce)
    }

    pub(super) fn section_id(self) -> LimitsSectionId {
        let public = Sha256::digest(format!("section:{}:{}", self.backend.as_str(), self.nonce));
        LimitsSectionId::new(format!("cliproxyapi:{}", hex::encode(public)))
    }

    pub(super) fn binding(self) -> Binding {
        let digest = Sha256::digest(format!("monitor:{}:{}", self.backend.as_str(), self.nonce));
        Binding::Credentials(digest.into())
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
    inference: Option<Inference>,
}

impl Setup {
    pub(crate) fn prepare(root: &str) -> anyhow::Result<Self> {
        let root = management_root(root).context("expected an HTTPS management URL ending in /v8/management (HTTP only on literal loopback)")?;
        ensure!(
            !path()?.try_exists()? && !path()?.with_extension("pending").try_exists()?,
            ALREADY_SET
        );
        Ok(Self {
            root,
            inference: Inference::configured(&Config::load(None)?),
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
        ensure!(
            !path()?.try_exists()? && !path()?.with_extension("pending").try_exists()?,
            ALREADY_SET
        );
        ensure!(
            credential_store::saved_policy_backend(None)?.unwrap_or_default() == self.backend,
            "credential store changed during setup; start again"
        );
        ensure!(
            Inference::configured(&Config::load(None)?) == self.inference,
            "CLIProxyAPI profile changed during setup; start again"
        );
        let active = Activation {
            inference: self.inference,
            backend: self.backend,
            nonce: Uuid::new_v4(),
        };
        let store =
            open_credential_store(self.backend).map_err(|_| anyhow::anyhow!(STORE_ERROR))?;
        let saved = serde_json::to_string(&Saved {
            root: self.root.into(),
            key,
        })?;
        // Keyring writes can fail after the value was stored. Keep the locator
        // recoverable by forget, but invisible to the daemon, until committed.
        let pending = file.with_extension("pending");
        let mut marker = format!("{}:{}", active.backend.as_str(), active.nonce);
        if let Some(profile) = active.inference {
            marker.push(':');
            marker.push_str(&hex::encode(profile.0));
        }
        write_atomically(&pending, &marker)?;
        store
            .set_secret(&active.account(), &saved)
            .map_err(|_| anyhow::anyhow!(STORE_ERROR))
            .context("setup incomplete; run rho daemon cliproxyapi forget to clean up")?;
        fs::rename(pending, file)
            .context("could not enable monitoring; run rho daemon cliproxyapi forget to clean up")
    }
}

pub(crate) fn forget() -> anyhow::Result<()> {
    let file = path()?;
    let _lock = acquire_edit_lock(&file)?;
    let pending = file.with_extension("pending");
    if file.try_exists()? {
        ensure!(!pending.try_exists()?, "conflicting monitor activations");
        fs::rename(file, &pending)?;
    }
    if let Some(active) = Activation::read(&pending)? {
        open_credential_store(active.backend)
            .and_then(|store| store.delete_secret(&active.account()))
            .map_err(|_| anyhow::anyhow!(STORE_ERROR))?;
        fs::remove_file(pending)?;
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
