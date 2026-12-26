//! A stand-in for the daemon host, so transport tests need no app code.

use std::{collections::BTreeSet, sync::Arc};

use rho_protocol::{
    BuildId, CredentialStoreKind, CredentialStoreStatus, DaemonFeature, DaemonStatus, ErrorCode,
    JobListResponse, ReplaceParams, ReplaceResponse, RpcError, Service, SettingsService,
    StoreSelectedBy, PROTOCOL_VERSION,
};

use super::{
    paths::DaemonPaths,
    platform::Listener,
    shutdown::{Ending, Shutdown},
};

pub(crate) use super::platform::StopTarget;

/// A stand-in for a daemon that refuses every client: it listens where the
/// daemon of `paths` would, and answers a hello with a version mismatch.
pub(crate) struct RefusingListener(Listener);

impl RefusingListener {
    /// Listens on the endpoint of `paths`, preparing its runtime directory.
    pub(crate) fn bind(paths: &DaemonPaths) -> Self {
        paths.prepare_runtime_dir().unwrap();
        Self(Listener::bind(paths).unwrap())
    }

    /// Takes the next client and ends without answering it, as a daemon that
    /// makes way at that moment does.
    #[cfg(unix)]
    pub(crate) async fn leave_next(mut self) {
        drop(self.0.accept().await.unwrap());
    }

    /// Answers the next client's hello with `refusal`.
    pub(crate) async fn refuse_next(&mut self, refusal: rho_protocol::VersionMismatch) {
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
/// `rho/daemon/replace` by requesting its shutdown, naming the features it
/// was made with. It hosts no sessions, and leaves every other method to
/// [`Service`]'s defaults.
pub(crate) struct StubHost {
    shutdown: Shutdown,
    features: BTreeSet<DaemonFeature>,
}

impl StubHost {
    pub(crate) fn new(shutdown: &Shutdown) -> Arc<Self> {
        Self::naming(shutdown, BTreeSet::new())
    }

    /// A stub whose hello answer names `features`.
    pub(crate) fn naming(shutdown: &Shutdown, features: BTreeSet<DaemonFeature>) -> Arc<Self> {
        Arc::new(Self {
            shutdown: shutdown.clone(),
            features,
        })
    }
}

/// What restarting [`StubHost`] costs: nobody uses it.
const UNUSED: rho_protocol::RestartCost = rho_protocol::RestartCost {
    in_progress: 0,
    clients: 0,
};

/// What [`StubHost`] reports, distinct from any real daemon's status.
pub(super) fn test_status() -> DaemonStatus {
    DaemonStatus {
        pid: 0,
        version: "test".to_owned(),
        protocol: PROTOCOL_VERSION,
        started_at: 0,
        uptime_secs: 0,
        jobs: 0,
        in_progress: 0,
        socket: "/test/daemon.sock".into(),
        credential_store: CredentialStoreStatus {
            store: CredentialStoreKind::File,
            selected_by: StoreSelectedBy::Environment,
            unreachable: None,
        },
        upgrade: None,
    }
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

    async fn status(&self) -> DaemonStatus {
        test_status()
    }

    async fn stop(&self) {
        self.shutdown.request(Ending::Stop, |_| {});
    }

    fn features(&self) -> BTreeSet<DaemonFeature> {
        self.features.clone()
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
