//! Push's setup on this machine: the APNs signing key and what it signs
//! for, kept as one entry in rho's credential store, never in
//! `config.toml`. `rho daemon push setup` writes it and `push remove`
//! deletes it, each in one write; the daemon reads it at start and again
//! when the CLI asks (`rho/device/push/reload`).

use anyhow::Context as _;
use rho_providers::credentials::CredentialStore;
use serde::{Deserialize, Serialize};

use crate::app::mcp_server::token_store::{self, StoredSet};

/// The credential-store account that holds push's setup.
const ACCOUNT: &str = "daemon-push-apns";

/// Cross-process lock file for push setup writes.
const LOCK_FILE: &str = ".rho-daemon-push.lock";

/// What `rho daemon push setup` saved: the `.p8` signing key, its id, the
/// team that owns it, and the app it pushes to. `Debug` leaves the key out.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ApnsSetup {
    /// The `.p8` file's text: a PKCS#8 P-256 private key in PEM.
    pub(crate) key_pem: String,
    /// The key's 10-character id, which Apple shows beside it.
    pub(crate) key_id: String,
    /// The 10-character id of the team that owns the key.
    pub(crate) team_id: String,
    /// The app's bundle id, which every push names as `apns-topic`.
    pub(crate) topic: String,
}

impl std::fmt::Debug for ApnsSetup {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ApnsSetup")
            .field("key_pem", &"..")
            .field("key_id", &self.key_id)
            .field("team_id", &self.team_id)
            .field("topic", &self.topic)
            .finish()
    }
}

/// Push's setup as one stored entry: absent until set up.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StoredPush {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) apns: Option<ApnsSetup>,
}

impl StoredSet for StoredPush {
    const ACCOUNT: &'static str = ACCOUNT;
    const WHAT: &'static str = "push setup";
    const LOCK_FILE: &'static str = LOCK_FILE;
    const GUARDED: &'static str = "push setup";
}

impl ApnsSetup {
    /// The setup for `key_pem`, checked: the key signs, and each id is what
    /// Apple issues, so a mistake shows at setup rather than at the first
    /// push.
    pub(crate) fn checked(
        key_pem: String,
        key_id: String,
        team_id: String,
        topic: String,
    ) -> anyhow::Result<Self> {
        let id = |what: &str, value: &str| -> anyhow::Result<()> {
            let valid = value.len() == 10 && value.bytes().all(|byte| byte.is_ascii_alphanumeric());
            anyhow::ensure!(
                valid,
                "{what} {value:?} is not 10 letters and digits, as Apple issues it"
            );
            Ok(())
        };
        id("--key-id", &key_id)?;
        id("--team-id", &team_id)?;
        let topic_ok = !topic.is_empty()
            && topic.len() <= 255
            && topic
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'));
        anyhow::ensure!(
            topic_ok,
            "--topic {topic:?} is not an app's bundle id, such as com.matthewyjiang.rho"
        );
        super::jwt::Signer::new(&key_pem, &key_id, &team_id)
            .context("the --key file is not an APNs .p8 key")?;
        Ok(Self {
            key_pem,
            key_id,
            team_id,
            topic,
        })
    }
}

/// The setup saved in `store`, if push is set up.
pub(crate) fn load(store: &dyn CredentialStore) -> anyhow::Result<Option<ApnsSetup>> {
    Ok(token_store::load::<StoredPush>(store)?.apns)
}

/// Saves `setup`, replacing any, in `store`.
pub(crate) fn save(store: &dyn CredentialStore, setup: ApnsSetup) -> anyhow::Result<()> {
    token_store::update_in(store, |stored: &mut StoredPush| {
        stored.apns = Some(setup);
        Ok(())
    })
}

/// Deletes the setup's entry from `store`; whether there was one. Writes
/// nothing when there was none, so a machine that never set push up gets
/// no entry, which a daemon would read at every start.
pub(crate) fn remove(store: &dyn CredentialStore) -> anyhow::Result<bool> {
    let _lock = rho_daemon_link::daemon::lock_account_file(
        &rho_daemon_link::daemon::account_lock_path(LOCK_FILE, StoredPush::GUARDED)?,
        StoredPush::GUARDED,
    )?;
    if load(store)?.is_none() {
        return Ok(false);
    }
    store
        .delete_secret(ACCOUNT)
        .context("could not delete the push setup from the credential store")?;
    Ok(true)
}
