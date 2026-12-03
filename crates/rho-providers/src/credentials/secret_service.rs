//! Non-interactive reads from the same Secret Service items that `keyring` writes.

use std::time::{Duration, Instant};

use async_io::Timer;
use futures_util::future::{select, Either};
use secret_service::{EncryptionType, SecretService};
use tokio::sync::OnceCell;

use super::{os::SERVICE, CredentialError, CredentialResult};

const READ_DEADLINE: Duration = Duration::from_secs(2);
const LOCKED: &str = "the OS keyring (Secret Service) is locked; unlock it or set `behavior.credential_store = \"file\"` in config.toml";

pub(super) fn get_secret(account: &str) -> CredentialResult<Option<String>> {
    static SERVICE_SESSION: OnceCell<SecretService<'static>> = OnceCell::const_new();
    let started = Instant::now();
    let read = async {
        let service = SERVICE_SESSION
            .get_or_try_init(|| SecretService::connect(EncryptionType::Dh))
            .await
            .map_err(|error| {
                unavailable(format!(
                    "could not reach the Secret Service over the session D-Bus: {error}"
                ))
            })?;
        read_secret(service, account).await
    };
    match async_io::block_on(select(std::pin::pin!(read), Timer::after(READ_DEADLINE))) {
        Either::Left((result, _)) => result,
        Either::Right(_) => Err(unavailable(format!(
            "OS keyring (Secret Service) read exceeded its {READ_DEADLINE:?} deadline (elapsed: {:?}); check the session D-Bus or set `behavior.credential_store = \"file\"` in config.toml",
            started.elapsed()
        ))),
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
        (_, [_, ..]) => Err(unavailable(LOCKED.into())),
        ([item], []) => {
            // Unlike keyring's lookup, GetSecret does not unlock, even if the
            // collection locks between SearchItems and this call.
            let secret = item.get_secret().await.map_err(read_failed)?;
            String::from_utf8(secret).map(Some).map_err(|_| {
                CredentialError::InvalidData("OS keyring credential is not UTF-8".into())
            })
        }
        _ => Err(unavailable(
            "multiple OS keyring items match the credential".into(),
        )),
    }
}

fn unavailable(reason: String) -> CredentialError {
    CredentialError::StoreUnavailable(reason)
}

fn read_failed(error: secret_service::Error) -> CredentialError {
    unavailable(format!(
        "could not read the OS keyring (Secret Service): {error}"
    ))
}

#[cfg(test)]
#[path = "secret_service_tests.rs"]
mod tests;
