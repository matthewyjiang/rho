use std::path::PathBuf;
#[cfg(any(test, feature = "test-support"))]
use std::sync::Arc;

use anyhow::Context;

use crate::config::Config;

/// Loads and persists the application configuration at one configured path.
#[derive(Clone, Debug)]
pub struct ConfigRepository {
    path: Option<PathBuf>,
    #[cfg(any(test, feature = "test-support"))]
    _temp_dir: Option<Arc<tempfile::TempDir>>,
}

impl ConfigRepository {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self {
            path,
            #[cfg(any(test, feature = "test-support"))]
            _temp_dir: None,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn temporary_for_tests() -> anyhow::Result<Self> {
        let temp_dir = Arc::new(tempfile::tempdir()?);
        Ok(Self {
            path: Some(temp_dir.path().join("config.toml")),
            _temp_dir: Some(temp_dir),
        })
    }

    pub fn configured_path(&self) -> anyhow::Result<PathBuf> {
        self.path
            .clone()
            .map(Ok)
            .unwrap_or_else(Config::default_path)
    }

    /// [`Self::configured_path`], from the current directory when relative.
    pub fn absolute_path(&self) -> anyhow::Result<PathBuf> {
        let path = self.configured_path()?;
        if path.is_absolute() {
            Ok(path)
        } else {
            Ok(std::env::current_dir()?.join(path))
        }
    }

    pub fn load(&self) -> anyhow::Result<Config> {
        Config::load(self.path.clone())
    }

    /// The config the file holds now, not waiting for a save under way
    /// ([`crate::settled_file`]): for the terminal's event loop, and only
    /// where a setting at its default does no harm.
    pub fn load_unsettled(&self) -> anyhow::Result<Config> {
        let path = self.configured_path()?;
        match std::fs::read_to_string(&path) {
            Ok(text) => Config::parse_settings(&text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(error) => Err(error.into()),
        }
        .with_context(|| format!("invalid config file {}", path.display()))
    }

    /// Opens the credential store this config chooses, as every rho process
    /// does before it reads a secret, and says which it opened.
    pub fn open_credential_store(
        &self,
    ) -> anyhow::Result<rho_providers::credentials::CredentialStoreBackend> {
        let path = self.configured_path()?;
        let mut config = self.load()?;
        crate::credential_store::initialize_from_config(&mut config, &path)
    }

    /// Saves every value of `config` that differs from the file, keeping
    /// the rest of the file as written.
    pub fn save(&self, config: &Config) -> anyhow::Result<()> {
        self.update(|saved| *saved = config.clone())
    }

    /// Loads the saved config, applies one typed mutation, and writes back
    /// only the keys it changed before returning.
    ///
    /// The file's edit lock is held from load to write; a concurrent writer
    /// makes this fail instead of waiting. Nothing is written when the
    /// mutation leaves an invalid config.
    pub fn update<T>(&self, update: impl FnOnce(&mut Config) -> T) -> anyhow::Result<T> {
        Config::edit(&self.configured_path()?, update)
    }
}

#[cfg(test)]
#[path = "config_repository_tests.rs"]
mod tests;
