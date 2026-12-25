use std::{collections::HashMap, os::unix::net::UnixStream, time::Duration};

use pretty_assertions::assert_eq;
use secret_service::{EncryptionType, SecretService};
use zbus::{
    connection::Builder,
    fdo,
    zvariant::{ObjectPath, Value},
    Guid,
};

use super::{read_secret, CredentialError};

const SERVICE_PATH: &str = "/org/freedesktop/secrets";
const LOCKED_PATH: &str = "/org/freedesktop/secrets/collection/test/locked";
const LOCKED_ACCOUNT: &str = "locked-account";
const TEST_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Default)]
struct FakeService {
    unlock_calls: usize,
}

// Dispatch in wire order so the subsequent miss also fences any earlier Unlock call.
#[zbus::interface(name = "org.freedesktop.Secret.Service", spawn = false)]
impl FakeService {
    fn open_session(
        &self,
        algorithm: &str,
        _input: Value<'_>,
    ) -> fdo::Result<(Value<'static>, ObjectPath<'static>)> {
        if algorithm != "plain" {
            return Err(fdo::Error::NotSupported(algorithm.into()));
        }
        Ok((
            Value::from(""),
            ObjectPath::try_from("/org/freedesktop/secrets/session/test")
                .expect("valid session path"),
        ))
    }

    fn search_items(
        &self,
        attributes: HashMap<&str, &str>,
    ) -> (Vec<ObjectPath<'static>>, Vec<ObjectPath<'static>>) {
        let locked =
            if attributes == HashMap::from([("service", "rho"), ("username", LOCKED_ACCOUNT)]) {
                vec![ObjectPath::try_from(LOCKED_PATH).expect("valid item path")]
            } else {
                Vec::new()
            };
        (Vec::new(), locked)
    }

    fn unlock(
        &mut self,
        _items: Vec<ObjectPath<'_>>,
    ) -> fdo::Result<(Vec<ObjectPath<'static>>, ObjectPath<'static>)> {
        self.unlock_calls += 1;
        Err(fdo::Error::AccessDenied(
            "interactive unlock is forbidden".into(),
        ))
    }
}

struct LockedItem;

#[zbus::interface(name = "org.freedesktop.Secret.Item")]
impl LockedItem {
    #[zbus(property)]
    fn locked(&self) -> bool {
        true
    }
}

// Covers: a locked credential must report unavailability without prompting to unlock.
// Owner: provider credential backend wire contract.
#[tokio::test(flavor = "current_thread")]
async fn locked_search_result_does_not_unlock() {
    tokio::time::timeout(TEST_TIMEOUT, async {
        let (server, client) = UnixStream::pair().expect("create private socket pair");
        let server = Builder::async_io_unix_stream(server)
            .server(Guid::generate())
            .expect("configure peer server")
            .p2p()
            .serve_at(SERVICE_PATH, FakeService::default())
            .expect("register fake Secret Service")
            .serve_at(LOCKED_PATH, LockedItem)
            .expect("register locked item");
        let client = Builder::async_io_unix_stream(client).p2p();
        let (server, client) = tokio::try_join!(server.build(), client.build())
            .expect("authenticate private D-Bus peers");
        let service = SecretService::connect_with_existing(EncryptionType::Plain, client)
            .await
            .expect("open plain Secret Service session");

        let result = read_secret(&service, LOCKED_ACCOUNT).await;
        assert!(
            matches!(result, Err(CredentialError::StoreUnavailable(_))),
            "expected a locked credential to be unavailable, got {result:?}"
        );
        assert_eq!(
            read_secret(&service, "missing-account")
                .await
                .expect("read missing account"),
            None
        );
        let fake = server
            .object_server()
            .interface::<_, FakeService>(SERVICE_PATH)
            .await
            .expect("retrieve fake Secret Service");
        assert_eq!(fake.get().await.unlock_calls, 0, "read issued Unlock");
    })
    .await
    .expect("private Secret Service test exceeded its deadline");
}
