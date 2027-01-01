//! Client settings namespaces: each client registers its settings' specs,
//! and the daemon stores their values in `clients/<name>.toml`, one file per
//! client, so `config.toml` keeps its strict key check without knowing any
//! client's schema.
//!
//! A schema lives until the daemon stops, and a client registers again
//! after a restart. A key the file holds that the schema does not list is
//! left on disk and not served, so an older client cannot drop a newer
//! one's settings. A file that stops reading keeps its last good values in
//! force, as `config.toml` does; a value its setting refuses reads as the
//! default.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

use rho_protocol::{
    ClientName, ConfigError as WireError, ConfigGetResponse, ConfigRegisterParams, ConfigRevision,
    ConfigSetResponse, ConfigWatch, ConfigWriter, ErrorCode, RpcError, SettingChange, SettingSpec,
};
use tokio::sync::{watch, Mutex};

use super::{
    file::{self, Contents, Edit, ReadError},
    refused, wire_errors,
    writer_run::WriterRun,
};
use rho_sessions::config::{client_specs_problem, spec_values, write_changes, ConfigDocument};

/// Every registered client's namespace.
pub(super) struct Clients {
    dir: PathBuf,
    registered: Mutex<HashMap<ClientName, Arc<Mutex<Client>>>>,
}

/// One registered client's schema and published state.
struct Client {
    specs: Vec<SettingSpec>,
    /// What the file held at the last read; `None` before the first.
    seen: Option<Contents>,
    /// The file as it last read, served while it does not read.
    good: ConfigDocument,
    state: watch::Sender<Arc<ConfigGetResponse>>,
    run: WriterRun,
    saving_at: Option<Instant>,
}

impl Default for Client {
    fn default() -> Self {
        Self {
            specs: Vec::new(),
            seen: None,
            good: ConfigDocument::default(),
            state: watch::Sender::new(Arc::new(ConfigGetResponse {
                revision: ConfigRevision::new(""),
                values: Default::default(),
                errors: Vec::new(),
            })),
            run: WriterRun::default(),
            saving_at: None,
        }
    }
}

impl Clients {
    pub(super) fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            registered: Mutex::default(),
        }
    }

    /// Replaces the schema of `params.client`, then publishes its values
    /// under it.
    pub(super) async fn register(&self, params: ConfigRegisterParams) -> Result<(), RpcError> {
        let ConfigRegisterParams { client, settings } = params;
        if let Some(problem) = client_specs_problem(&settings) {
            return Err(RpcError::new(ErrorCode::InvalidParams, problem));
        }
        let path = self.path(&client);
        let asked = Instant::now();
        let entry = self
            .registered
            .lock()
            .await
            .entry(client)
            .or_default()
            .clone();
        let mut entry = entry.lock().await;
        let now = entry.read(&path, asked).await;
        entry.specs = settings;
        entry.seen = None;
        entry.take_read(now, &path);
        Ok(())
    }

    pub(super) async fn get(&self, name: &ClientName) -> Result<ConfigWatch, RpcError> {
        let path = self.path(name);
        let asked = Instant::now();
        let mut client = self.client(name).await?;
        let now = client.read(&path, asked).await;
        client.take_read(now, &path);
        Ok(ConfigWatch::new(client.state.subscribe()))
    }

    pub(super) async fn set(
        &self,
        name: &ClientName,
        revision: &ConfigRevision,
        writer: Option<ConfigWriter>,
        changes: &[SettingChange],
    ) -> Result<ConfigSetResponse, RpcError> {
        let path = self.path(name);
        let asked = Instant::now();
        let mut client = self.client(name).await?;
        if client.read(&path, asked).await == Contents::Saving {
            return Err(RpcError::new(
                ErrorCode::ConfigConflict,
                ReadError::Saving.message(&path),
            ));
        }
        // Locked before the revision check, so the file the client read is
        // the one changed.
        let mut edit = Edit::open(&path)?;
        let current = client.take_read(Contents::of(&edit.doc), &path);
        let admitted = client.run.admit(current, revision, writer)?;
        write_changes(&mut edit.doc, &client.specs, changes).map_err(refused)?;
        let (values, _) = spec_values(&edit.doc, &client.specs);
        // Settings an editor got wrong meanwhile are reported, as on a read.
        edit.write(|_| Ok(()))?;
        client.take_read(Contents::of(&edit.doc), &path);
        // The settings meant, as for `config.toml` ([`super::ConfigStore`]'s
        // `save_agent`).
        let revision = file::revision(&values);
        client.run.landed(admitted, revision.clone());
        Ok(ConfigSetResponse { revision })
    }

    async fn client(
        &self,
        name: &ClientName,
    ) -> Result<tokio::sync::OwnedMutexGuard<Client>, RpcError> {
        let client = self
            .registered
            .lock()
            .await
            .get(name)
            .cloned()
            .ok_or_else(|| unregistered(name))?;
        Ok(client.lock_owned().await)
    }

    fn path(&self, name: &ClientName) -> PathBuf {
        self.dir.join(format!("{name}.toml"))
    }
}

impl Client {
    /// Like `ConfigStore::lock_agent`, share a timed-out wait with requests
    /// already queued for this file. A new request gets a fresh look.
    async fn read(&mut self, path: &Path, asked: Instant) -> Contents {
        if self.saving_at.is_some_and(|at| at >= asked) {
            return Contents::Saving;
        }
        let now = Contents::read_client(path).await;
        self.saving_at = (now == Contents::Saving).then(Instant::now);
        now
    }

    fn take_read(&mut self, now: Contents, path: &Path) -> ConfigRevision {
        if now != Contents::Saving && self.seen.as_ref() == Some(&now) {
            return self.state.borrow().revision.clone();
        }
        let revision = self.publish(now.document(), path);
        self.seen = Some(now);
        revision
    }

    /// Publishes the values of `read`, a read of the file at `path`, or its
    /// last good values with why it did not read. Returns the revision now
    /// in force.
    fn publish(&mut self, read: Result<ConfigDocument, ReadError>, path: &Path) -> ConfigRevision {
        let (values, errors) = match read {
            Ok(doc) => {
                let (values, errors) = spec_values(&doc, &self.specs);
                self.good = doc;
                (values, wire_errors(&errors))
            }
            Err(error) => {
                let (values, _) = spec_values(&self.good, &self.specs);
                let error = WireError {
                    key: None,
                    message: error.message(path),
                };
                (values, vec![error])
            }
        };
        let state = ConfigGetResponse {
            revision: file::revision(&values),
            values,
            errors,
        };
        let revision = state.revision.clone();
        self.state.send_if_modified(|current| {
            let changed = **current != state;
            if changed {
                *current = Arc::new(state);
            }
            changed
        });
        revision
    }
}

fn unregistered(name: &ClientName) -> RpcError {
    RpcError::new(
        ErrorCode::InvalidParams,
        format!("client `{name}` has not registered its settings"),
    )
}
