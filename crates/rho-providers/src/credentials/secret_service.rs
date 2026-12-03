//! Non-interactive reads from the same Secret Service items that `keyring` writes.

use std::{
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use async_io::Timer;
use futures_util::future::{select, Either};
use secret_service::{EncryptionType, SecretService};
use tokio::sync::OnceCell;

use super::{os::SERVICE, CredentialError, CredentialResult};

/// Tripwire for one read. An unlocked lookup measured ~5 ms cold and under
/// 1 ms warm, and a whole session open against a fake service 112 ms, so only
/// a Secret Service that stopped answering reaches it.
const READ_DEADLINE: Duration = Duration::from_secs(2);
/// After a read misses its deadline, later reads fail at once for this long.
/// An auth scan makes up to two reads per auth mode, so without it a hung
/// service costs every read its full deadline. 30 s spans one session open
/// and still retries soon after the service recovers.
const UNRESPONSIVE_COOLDOWN: Duration = Duration::from_secs(30);
const LOCKED: &str = "the OS keyring (Secret Service) is locked; unlock it, or set `behavior.credential_store = \"file\"` in config.toml and sign in again";

/// When the last read missed its deadline.
static MISSED_DEADLINE_AT: Mutex<Option<Instant>> = Mutex::new(None);

/// Reads `account` without ever asking the Secret Service to unlock, which
/// would wait on a desktop prompt. Locked items are `StoreUnavailable`.
pub(super) fn get_secret(account: &str) -> CredentialResult<Option<String>> {
    static SERVICE_SESSION: OnceCell<SecretService<'static>> = OnceCell::const_new();
    let missed_at = *MISSED_DEADLINE_AT
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(missed_at) = missed_at.filter(|at| at.elapsed() < UNRESPONSIVE_COOLDOWN) {
        return Err(CredentialError::StoreUnavailable(format!(
            "the OS keyring (Secret Service) missed its {READ_DEADLINE:?} read deadline {:?} ago; reads fail without waiting for {UNRESPONSIVE_COOLDOWN:?} after a miss",
            missed_at.elapsed()
        )));
    }
    let started = Instant::now();
    let read = async {
        let service = SERVICE_SESSION
            .get_or_try_init(|| SecretService::connect(EncryptionType::Dh))
            .await
            .map_err(|error| {
                CredentialError::StoreUnavailable(format!(
                    "could not reach the Secret Service over the session D-Bus: {error}"
                ))
            })?;
        read_secret(service, account).await
    };
    match async_io::block_on(select(std::pin::pin!(read), Timer::after(READ_DEADLINE))) {
        Either::Left((result, _)) => result,
        Either::Right(_) => {
            *MISSED_DEADLINE_AT
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
            Err(CredentialError::StoreUnavailable(format!(
                "the OS keyring (Secret Service) did not answer a read within its {READ_DEADLINE:?} deadline (elapsed: {:?}); check the session D-Bus",
                started.elapsed()
            )))
        }
    }
}

async fn read_secret(
    service: &SecretService<'_>,
    account: &str,
) -> CredentialResult<Option<String>> {
    let found = service
        .search_items([("service", SERVICE), ("username", account)].into())
        .await
        .map_err(read_failed)?;
    match (found.unlocked.as_slice(), found.locked.as_slice()) {
        ([], []) => Ok(None),
        (_, [_, ..]) => Err(CredentialError::StoreUnavailable(LOCKED.into())),
        ([item], []) => {
            // Unlike keyring's lookup, GetSecret does not unlock, even if the
            // collection locks between SearchItems and this call.
            let secret = item.get_secret().await.map_err(read_failed)?;
            String::from_utf8(secret).map(Some).map_err(|_| {
                CredentialError::InvalidData("OS keyring credential is not UTF-8".into())
            })
        }
        _ => Err(CredentialError::StoreUnavailable(
            "multiple OS keyring items match the credential".into(),
        )),
    }
}

fn read_failed(error: secret_service::Error) -> CredentialError {
    CredentialError::StoreUnavailable(format!(
        "could not read the OS keyring (Secret Service): {error}"
    ))
}

#[cfg(test)]
#[path = "secret_service_tests.rs"]
mod tests;
