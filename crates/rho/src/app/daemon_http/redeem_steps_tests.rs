//! What others see, and may do, between the steps of a redeem: each test
//! acts as the redeem reaches one access of the credential store, so
//! nothing depends on how threads happen to run.

use std::{
    fs::OpenOptions,
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex},
    thread::JoinHandle,
    time::Duration,
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    BridgeToken, DaemonId, DaemonIdentity, Device, DeviceClientId, PairResponse, PairingCode,
};
use rho_providers::credentials::{
    CredentialError, CredentialResult, CredentialStore, MemoryCredentialStore,
};
use tempfile::TempDir;

use super::{redeem, Pairing, RedeemRefused};
use crate::app::{
    daemon_http::{
        device_origins::{DeviceOrigins, Vouch},
        devices::{self, Connected},
        pairing_codes::{DeviceName, PairingCodeSet},
        tokens::DaemonTokenSet,
    },
    mcp_server::token_store::{Accounts, StoredSet},
    mesh::store::{DialToken, LinkSet, Linked},
};

const NOW: u64 = 1_800_000_000;
const MAC: &str = "6f1c2a9e-4d0b-4b8e-9a51-0c77e3a2b41d";

/// One access of the store, about to happen, by its account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Access<'a> {
    Read(&'a str),
    Write(&'a str),
}

/// What a test does before an access, which fails when this does.
type Step = Box<dyn Fn(Access<'_>) -> CredentialResult<()> + Send + Sync>;

/// A store that takes a step before each access.
struct SteppedStore {
    saved: Arc<MemoryCredentialStore>,
    step: Step,
}

impl CredentialStore for SteppedStore {
    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        (self.step)(Access::Read(account))?;
        self.saved.get_secret(account)
    }

    fn set_secret(&self, account: &str, secret: &str) -> CredentialResult<()> {
        (self.step)(Access::Write(account))?;
        self.saved.set_secret(account, secret)
    }

    fn delete_secret(&self, account: &str) -> CredentialResult<bool> {
        self.saved.delete_secret(account)
    }
}

/// A bridge's credential store, and the directory of its accounts' locks,
/// which is its state directory too.
struct Bridge {
    saved: Arc<MemoryCredentialStore>,
    home: TempDir,
}

impl Bridge {
    fn new() -> Self {
        Self {
            saved: Arc::default(),
            home: TempDir::new().unwrap(),
        }
    }

    fn home(&self) -> PathBuf {
        self.home.path().to_owned()
    }

    fn accounts(&self) -> Accounts {
        Accounts::at(self.saved.clone(), self.home())
    }

    /// The same accounts, taking `step` before each access.
    fn stepped(
        &self,
        step: impl Fn(Access<'_>) -> CredentialResult<()> + Send + Sync + 'static,
    ) -> Accounts {
        let store = SteppedStore {
            saved: self.saved.clone(),
            step: Box::new(step),
        };
        Accounts::at(Arc::new(store), self.home())
    }

    fn mint(&self, name: DeviceName) -> PairingCode {
        self.accounts()
            .update(|codes: &mut PairingCodeSet| codes.mint(name, NOW))
            .unwrap()
            .code
    }

    fn devices(&self) -> Vec<Device> {
        devices::list(&*self.saved, &Connected::default()).unwrap()
    }

    /// Each device listed, with its client's id.
    fn clients(&self) -> Vec<(String, Option<DeviceClientId>)> {
        self.devices()
            .into_iter()
            .map(|device| (device.name, device.client_id))
            .collect()
    }
}

fn client(id: &str) -> DeviceClientId {
    DeviceClientId::new(id).unwrap()
}

/// Redeems `code` in `accounts` as a device that calls itself "phone".
fn pair(
    accounts: &Accounts,
    home: &Path,
    code: &PairingCode,
    client_id: &str,
) -> Result<PairResponse, RedeemRefused> {
    let pairing = Pairing {
        device_name: "phone".to_owned(),
        platform: None,
        client_id: Some(client(client_id)),
    };
    redeem(accounts, home, code, pairing, NOW)
}

/// What is wrong with the devices saved at one moment.
#[derive(Debug, Default, PartialEq, Eq)]
struct Wrong {
    /// Those listed without a client id, though each sent one.
    without_id: Vec<String>,
    /// Those still paired after every client was revoked right then.
    not_revoked: Vec<String>,
}

/// [`Wrong`] of what `saved` holds now, revoking in a copy of it.
fn wrong_now(saved: &MemoryCredentialStore) -> Wrong {
    let copy = Bridge::new();
    for account in [DaemonTokenSet::ACCOUNT, DeviceOrigins::ACCOUNT] {
        if let Some(secret) = saved.get_secret(account).unwrap() {
            copy.saved.set_secret(account, &secret).unwrap();
        }
    }
    let without_id = copy
        .devices()
        .into_iter()
        .filter(|device| device.client_id.is_none())
        .map(|device| device.name)
        .collect();
    for id in ["old-app", "new-app"] {
        devices::revoke_client(&copy.accounts(), &client(id)).unwrap();
    }
    let not_revoked = copy
        .devices()
        .into_iter()
        .map(|device| device.name)
        .collect();
    Wrong {
        without_id,
        not_revoked,
    }
}

// Covers: at no moment of a pairing is a device that sent its client's id
// saved without it, so none is listed without it and none outlives a
// revoke of its client landing then: neither the device being paired, nor
// the one whose name it takes, until that one's token is gone.
// Owner: daemon_http::redeem.
#[test]
fn a_device_is_never_saved_without_the_client_id_it_sent() {
    let old = ("phone".to_owned(), Some(client("old-app")));
    let new = |name: &str| (name.to_owned(), Some(client("new-app")));
    let cases = [
        (DeviceName::FromDevice, vec![old, new("phone-2")]),
        (
            DeviceName::chosen("phone".to_owned()).unwrap(),
            vec![new("phone")],
        ),
    ];
    for (name, paired) in cases {
        let bridge = Bridge::new();
        let first = bridge.mint(DeviceName::FromDevice);
        pair(&bridge.accounts(), bridge.home.path(), &first, "old-app").unwrap();

        let code = bridge.mint(name);
        let moments = Arc::new(Mutex::new(Vec::new()));
        let stepped = bridge.stepped({
            let (saved, moments) = (bridge.saved.clone(), moments.clone());
            move |_| {
                moments.lock().unwrap().push(wrong_now(&saved));
                Ok(())
            }
        });
        pair(&stepped, bridge.home.path(), &code, "new-app").unwrap();

        let mut wrong = std::mem::take(&mut *moments.lock().unwrap());
        wrong.push(wrong_now(&bridge.saved));
        wrong.retain(|wrong| *wrong != Wrong::default());
        assert_eq!((wrong, bridge.clients()), (Vec::new(), paired));
    }
}

// Covers: two devices pairing at once both keep their clients' ids: the
// second, under way as the first is about to save its token, does not
// prune the first's origin as one no token holds.
// Owner: daemon_http::redeem.
#[test]
fn two_devices_pairing_at_once_keep_both_client_ids() {
    let bridge = Bridge::new();
    let (first, second) = (
        bridge.mint(DeviceName::FromDevice),
        bridge.mint(DeviceName::FromDevice),
    );
    let (under_way, started) = mpsc::channel();
    let second_accounts = bridge.stepped(move |access| {
        if access == Access::Write(PairingCodeSet::ACCOUNT) {
            under_way.send(()).unwrap();
        }
        Ok(())
    });
    let started = Mutex::new(started);
    let other: Arc<Mutex<Option<JoinHandle<()>>>> = Arc::default();
    let first_accounts = bridge.stepped({
        let (home, other) = (bridge.home(), other.clone());
        move |access| {
            if access == Access::Write(DaemonTokenSet::ACCOUNT) {
                let (accounts, home, code) =
                    (second_accounts.clone(), home.clone(), second.clone());
                *other.lock().unwrap() = Some(std::thread::spawn(move || {
                    pair(&accounts, &home, &code, "second-app").unwrap();
                }));
                let started = started.lock().unwrap();
                started.recv_timeout(Duration::from_secs(30)).unwrap();
            }
            Ok(())
        }
    });
    pair(&first_accounts, bridge.home.path(), &first, "first-app").unwrap();
    let other = other.lock().unwrap().take().expect("the second started");
    other.join().unwrap();

    assert_eq!(
        bridge.clients(),
        [
            ("phone".to_owned(), Some(client("first-app"))),
            ("phone-2".to_owned(), Some(client("second-app"))),
        ]
    );
}

// Covers: a vouched client revoked while its device redeems the code, once
// the vouch was found good, has no device left: the revoke comes before
// the vouch is taken or after the device is paired, never between.
// Owner: daemon_http::redeem.
#[test]
fn a_vouched_client_revoked_as_it_pairs_has_no_device_left() {
    let bridge = Bridge::new();
    let accounts = bridge.accounts();
    let mac = DaemonId::new(MAC).unwrap();
    let token = |digit: &str| -> BridgeToken {
        format!("rho_daemon_{}", digit.repeat(64)).parse().unwrap()
    };
    accounts
        .update(|links: &mut LinkSet| {
            let linked = Linked {
                peer: DaemonIdentity::new(mac.clone(), "mac"),
                url: "ws://100.75.181.167:8766/ws".to_owned(),
                dial_token: DialToken::from(&token("a")),
                its_token: token("b"),
                may_there: None,
            };
            Ok(links.linked(linked, NOW).unwrap())
        })
        .unwrap();
    let minted = accounts
        .update(|codes: &mut PairingCodeSet| codes.mint_vouched(NOW))
        .unwrap();
    accounts
        .update(|origins: &mut DeviceOrigins| {
            let vouch = Vouch {
                client_id: client("laptop-ui"),
                vouched_by: mac,
            };
            origins.vouched(&minted.code, vouch, minted.expires_at, NOW);
            Ok(())
        })
        .unwrap();

    let waiting: Arc<Mutex<Option<JoinHandle<()>>>> = Arc::default();
    let stepped = bridge.stepped({
        let (accounts, waiting) = (accounts.clone(), waiting.clone());
        let tokens_lock = bridge.home.path().join(DaemonTokenSet::LOCK_FILE);
        move |access| {
            // The links are read to tell whether the vouch still stands.
            if access == Access::Read(LinkSet::ACCOUNT) {
                let accounts = accounts.clone();
                let revoke = move || {
                    devices::revoke_client(&accounts, &client("laptop-ui")).unwrap();
                };
                // Here and now if nothing holds it off, else as soon as
                // the redeem lets it.
                if is_free(&tokens_lock) {
                    revoke();
                } else {
                    *waiting.lock().unwrap() = Some(std::thread::spawn(revoke));
                }
            }
            Ok(())
        }
    });
    pair(&stepped, bridge.home.path(), &minted.code, "laptop-ui").unwrap();
    if let Some(revoke) = waiting.lock().unwrap().take() {
        revoke.join().unwrap();
    }
    let tokens: DaemonTokenSet = accounts.load().unwrap();
    assert_eq!(tokens, DaemonTokenSet::default());
}

/// Whether no one holds the lock file at `path`.
fn is_free(path: &Path) -> bool {
    match OpenOptions::new().read(true).write(true).open(path) {
        Ok(file) => fs2::FileExt::try_lock_exclusive(&file).is_ok(),
        Err(_) => true,
    }
}

// Covers: when a device's client id or its token cannot be saved, the
// device is told it did not pair, and that is so: no token is left that
// nobody was given, and the device whose name it was to take stays paired
// as it was.
// Owner: daemon_http::redeem.
#[test]
fn a_pairing_that_cannot_be_saved_changes_no_device() {
    for refused in [DeviceOrigins::ACCOUNT, DaemonTokenSet::ACCOUNT] {
        let bridge = Bridge::new();
        let first = bridge.mint(DeviceName::FromDevice);
        pair(&bridge.accounts(), bridge.home.path(), &first, "old-app").unwrap();
        let before = bridge.devices();

        let code = bridge.mint(DeviceName::chosen("phone".to_owned()).unwrap());
        let stepped = bridge.stepped(move |access| {
            if access == Access::Write(refused) {
                return Err(CredentialError::StoreUnavailable("full".to_owned()));
            }
            Ok(())
        });
        let answer = pair(&stepped, bridge.home.path(), &code, "new-app");
        assert!(
            matches!(answer, Err(RedeemRefused::Failed(_))),
            "{refused}: {answer:?}"
        );
        assert_eq!(bridge.devices(), before, "{refused}");
    }
}
