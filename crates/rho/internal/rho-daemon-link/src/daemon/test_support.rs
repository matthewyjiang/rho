//! A stand-in for the daemon host, so transport tests need no app code.

use std::sync::Arc;

use rho_protocol::{
    BuildId, CredentialStoreKind, CredentialStoreStatus, DaemonStatus, ErrorCode, JobListResponse,
    ReplaceParams, ReplaceResponse, RpcError, Service, SettingsService, StoreSelectedBy,
};

use super::{
    paths::DaemonPaths,
    platform::Listener,
    shutdown::{Ending, Shutdown},
};

#[cfg(test)]
pub(crate) use super::platform::StopTarget;

/// A stand-in for a daemon that refuses every client: it listens where the
/// daemon of `paths` would, and answers a hello with a version mismatch.
pub struct RefusingListener(Listener);

impl RefusingListener {
    /// Listens on the endpoint of `paths`, preparing its runtime directory.
    pub fn bind(paths: &DaemonPaths) -> Self {
        paths.prepare_runtime_dir().unwrap();
        Self(Listener::bind(paths).unwrap())
    }

    /// Answers the next client's hello with `refusal`.
    pub async fn refuse_next(&mut self, refusal: rho_protocol::VersionMismatch) {
        use rho_protocol::{Message, MessageReader, MessageWriter, Response};

        let (read, write) = tokio::io::split(self.0.accept().await.unwrap());
        let hello = MessageReader::new(read).read_line().await.unwrap();
        let Message::Request(hello) = Message::parse(&hello.expect("a hello")).unwrap() else {
            panic!("expected a request");
        };
        let refused = RpcError::new(ErrorCode::VersionMismatch, refusal.to_string())
            .with_data(serde_json::to_value(refusal).unwrap());
        // The client may leave as soon as it has read the refusal.
        let _ = MessageWriter::new(write)
            .write(&Message::Response(Response {
                id: Some(hello.id),
                outcome: Err(refused),
            }))
            .await;
    }
}

/// Answers `status` with [`test_status`] and, like the real host, ends the
/// daemon on `rho/daemon/stop`, `rho/daemon/restart`, and
/// `rho/daemon/replace` by requesting its shutdown. It hosts no sessions, and leaves every other method to
/// [`Service`]'s defaults.
pub struct StubHost {
    shutdown: Shutdown,
}

impl StubHost {
    pub fn new(shutdown: &Shutdown) -> Arc<Self> {
        Arc::new(Self {
            shutdown: shutdown.clone(),
        })
    }
}

/// What restarting [`StubHost`] costs: nobody uses it.
const UNUSED: rho_protocol::RestartCost = rho_protocol::RestartCost {
    in_progress: 0,
    clients: 0,
};

fn test_identity() -> rho_protocol::DaemonIdentity {
    rho_protocol::DaemonIdentity::new(
        rho_protocol::DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap(),
        "test",
    )
}

/// What [`StubHost`] reports, distinct from any real daemon's status.
pub(super) fn test_status() -> DaemonStatus {
    let mut status = DaemonStatus::new(
        0,
        "test",
        "/test/daemon.sock",
        CredentialStoreStatus {
            store: CredentialStoreKind::File,
            selected_by: StoreSelectedBy::Environment,
            unreachable: None,
        },
    );
    status.identity = Some(test_identity());
    status
}

impl Service for StubHost {
    fn refused_newer(&self, _: rho_protocol::ProtocolVersion) -> rho_protocol::RestartCost {
        UNUSED
    }

    fn skewed(&self, _: &rho_protocol::ClientInfo, _: &BuildId) -> rho_protocol::RestartCost {
        UNUSED
    }

    async fn restart(&self) {
        self.shutdown.request(Ending::Restart, |_| {});
    }

    fn identity(&self) -> rho_protocol::DaemonIdentity {
        test_identity()
    }

    async fn status(&self) -> DaemonStatus {
        test_status()
    }

    async fn stop(&self) {
        self.shutdown.request(Ending::Stop, |_| {});
    }

    async fn replace(&self, _: ReplaceParams) -> Result<ReplaceResponse, RpcError> {
        self.shutdown.request(Ending::Replace, |_| {});
        Ok(ReplaceResponse::default())
    }

    async fn list_jobs(&self) -> JobListResponse {
        JobListResponse { jobs: Vec::new() }
    }
}

impl SettingsService for StubHost {}
