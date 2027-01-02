//! A private activation per rho home. The URL and key are one immutable
//! credential: no config edit or inference login can send the key elsewhere.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context};
use rho_protocol::{LimitsSectionId, MonitorState};
use rho_providers::{credentials::CredentialStoreBackend, model::catalog, provider::CliProxyApi};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::{Host, Url};
use uuid::Uuid;

use crate::usage_limits_cache::Binding;
use rho_atomic_file::write_atomically;
use rho_sessions::{config::Config, credential_store, edit_lock::acquire_edit_lock};

const STORE_ERROR: &str = "could not access the daemon's CLIProxyAPI monitoring credential";

fn path() -> anyhow::Result<PathBuf> {
    Ok(rho_other_agents::paths::state_path(
        &rho_other_agents::paths::rho_dir()?,
        "cliproxyapi-monitor",
    ))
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
        Self::parse(&marker).map(Some)
    }

    fn parse(marker: &str) -> anyhow::Result<Self> {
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
        Ok(Self {
            inference,
            backend: CredentialStoreBackend::parse(backend)
                .map_err(|_| anyhow::anyhow!(STORE_ERROR))?,
            nonce: nonce.parse()?,
        })
    }

    fn account(self) -> String {
        format!("monitoring:cliproxyapi:{}", self.nonce)
    }

    pub(super) fn section_id(self) -> LimitsSectionId {
        let public = Sha256::digest(format!("section:{}:{}", self.backend.as_str(), self.nonce));
        LimitsSectionId::new(format!("cliproxyapi:{}", hex::encode(public)))
    }

    pub(super) fn binding(self) -> Binding {
        let digest = Sha256::digest(format!("monitor:{}", self.marker()));
        Binding::Credentials(digest.into())
    }

    pub(super) fn load(self) -> Option<Connection> {
        let store = credential_store::under_way::open(self.backend).ok()?;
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

#[derive(Debug, thiserror::Error)]
#[error("monitor setup changed")]
pub(super) struct Changed;

#[derive(PartialEq, Eq)]
pub struct Snapshot {
    backend: CredentialStoreBackend,
    active: Option<Activation>,
    inference: Option<Inference>,
    pub base: Option<String>,
    // Forget must also invalidate a draft started with monitoring off.
    epoch: Option<Uuid>,
}

impl Snapshot {
    pub(crate) fn current() -> anyhow::Result<Self> {
        let file = path()?;
        let epoch = match fs::read_to_string(file.with_extension("epoch")) {
            Ok(id) => Some(id.parse()?),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let config = Config::load(None)?;
        Ok(Self {
            backend: credential_store::saved_policy_backend(None)?.unwrap_or_default(),
            inference: Inference::configured(&config),
            base: config
                .providers
                .proxy()
                .map(|proxy| proxy.base_url.as_str().to_owned()),
            active: Activation::read(&file)?,
            epoch,
        })
    }

    pub fn state(&self) -> MonitorState {
        match self.active {
            None => MonitorState::Off,
            Some(active) if self.inference.is_some() && self.inference == active.inference => {
                MonitorState::CurrentProfile
            }
            Some(_) => MonitorState::Other,
        }
    }

    pub(super) fn install(&self, connection: Connection) -> anyhow::Result<bool> {
        let file = path()?;
        let _lock = acquire_edit_lock(&file)?;
        ensure!(Self::current()? == *self, Changed);
        cleanup(&file, self.active)?;
        let active = Activation {
            inference: self.inference,
            backend: self.backend,
            nonce: Uuid::new_v4(),
        };
        let store = credential_store::under_way::open(self.backend)
            .map_err(|_| anyhow::anyhow!(STORE_ERROR))?;
        let saved = serde_json::to_string(&Saved {
            root: connection.root.into(),
            key: connection.key,
        })?;
        let marker = active.marker();
        // Journal both locators before touching the keyring. Either side of
        // the atomic switch, only the inactive credential needs cleanup.
        let pending = file.with_extension("pending");
        let journal = match self.active {
            Some(old) => format!("{marker}\n{}", old.marker()),
            None => marker.clone(),
        };
        write_atomically(&pending, &journal)?;
        store
            .set_secret(&active.account(), &saved)
            .map_err(|_| anyhow::anyhow!(STORE_ERROR))?;
        if let Err(error) = self.activate(&file, &marker) {
            ensure!(Activation::read(&file)? == self.active, STORE_ERROR);
            cleanup(&file, self.active).map_err(|_| anyhow::anyhow!(STORE_ERROR))?;
            return Err(error);
        }
        Ok(cleanup(&file, Some(active)).is_err())
    }

    // Serialize the switch with profile edits, never the blocking keyring calls.
    fn activate(&self, file: &Path, marker: &str) -> anyhow::Result<()> {
        let _config = acquire_edit_lock(&Config::default_path()?)?;
        ensure!(Self::current()? == *self, Changed);
        write_atomically(file, marker)
    }
}

impl Activation {
    fn marker(self) -> String {
        let mut marker = format!("{}:{}", self.backend.as_str(), self.nonce);
        if let Some(profile) = self.inference {
            marker.push(':');
            marker.push_str(&hex::encode(profile.0));
        }
        marker
    }
}

fn cleanup(file: &Path, current: Option<Activation>) -> anyhow::Result<()> {
    let pending = file.with_extension("pending");
    match fs::symlink_metadata(&pending) {
        Ok(metadata) => ensure!(metadata.is_file(), "invalid pending monitor activation"),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    }
    let journal = fs::read_to_string(&pending)?;
    let mut retained = Vec::new();
    for line in journal.lines() {
        match Activation::parse(line) {
            Ok(record) if current.is_some_and(|a| a.nonce == record.nonce) => {}
            Ok(record)
                if credential_store::under_way::open(record.backend)
                    .and_then(|store| store.delete_secret(&record.account()))
                    .is_ok() => {}
            _ => retained.push(line.to_owned()),
        }
    }
    if !retained.is_empty() {
        // Forget must still recognize the active marker if cleanup failed.
        if let Some(active) = current {
            retained.push(active.marker());
        }
        write_atomically(&pending, &retained.join("\n"))?;
        anyhow::bail!("could not finish credential cleanup; check cliproxyapi-monitor.pending and the credential store");
    }
    fs::remove_file(pending)?;
    Ok(())
}

pub fn forget() -> anyhow::Result<()> {
    let file = path()?;
    let _lock = acquire_edit_lock(&file)?;
    write_atomically(&file.with_extension("epoch"), &Uuid::new_v4().to_string())?;
    if let Some(active) = Activation::read(&file)? {
        // Disable before keyring access, even if cleanup of an interrupted
        // replacement will need another attempt.
        let pending = file.with_extension("pending");
        if pending.try_exists()? {
            let journal = fs::read_to_string(&pending)?;
            ensure!(
                journal.lines().any(|line| line == active.marker()),
                "conflicting monitor activations"
            );
            fs::remove_file(&file)?;
        } else {
            fs::rename(&file, pending)?;
        }
    }
    cleanup(&file, None)
}

pub(super) fn destination(input: &str) -> Option<Url> {
    let address = input.split_once('#').map_or(input, |(address, _)| address);
    if let Some(prefix) = address.strip_suffix("/management.html") {
        return management_root(&format!("{prefix}/v8/management"));
    }
    management_root(input)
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
