//! A person's client of the sessions under test, on a real connection:
//! only the server says who sent a prompt or a steer.

use std::sync::Arc;

use rho_protocol::{
    self as wire, BuildId, Client, ClientHello, ClientInfo, DaemonInfo, DaemonStatus, RestartCost,
    RpcError, Service, SessionConfigureParams, SessionConfigureResponse, SessionPromptQuery,
    SessionPromptResponse, SessionSteerQuery, SessionSteerResponse, SettingsService,
};

use super::Sessions;

/// Serves prompts, steers and changes as the daemon does, from `Sessions`, which
/// lines them up.
struct Serving(Arc<Sessions>);

impl Service for Serving {
    fn refused_newer(&self, _: wire::ProtocolVersion) -> RestartCost {
        RestartCost {
            in_progress: 0,
            clients: 0,
        }
    }

    fn skewed(&self, _: &ClientInfo, _: &BuildId) -> RestartCost {
        RestartCost {
            in_progress: 0,
            clients: 0,
        }
    }

    fn identity(&self) -> rho_protocol::DaemonIdentity {
        rho_protocol::DaemonIdentity::new(
            rho_protocol::DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap(),
            "test",
        )
    }

    async fn status(&self) -> DaemonStatus {
        unreachable!("the test asks no status")
    }

    async fn stop(&self) {}

    async fn restart(&self) {}

    async fn list_jobs(&self) -> wire::JobListResponse {
        unreachable!("the test lists no jobs")
    }

    async fn attach_session(
        &self,
        params: wire::SessionAttachParams,
    ) -> Result<(wire::SessionAttachResponse, wire::Subscription), RpcError> {
        self.0.attach(params).await
    }

    async fn answer_prompt_query(
        &self,
        query: SessionPromptQuery,
    ) -> Result<SessionPromptResponse, RpcError> {
        self.0.prompt(query).await
    }

    async fn configure_session(
        &self,
        params: SessionConfigureParams,
    ) -> Result<SessionConfigureResponse, RpcError> {
        self.0.configure(params).await
    }

    async fn steer_session_query(
        &self,
        query: SessionSteerQuery,
    ) -> Result<SessionSteerResponse, RpcError> {
        self.0.steer(query).await
    }

    fn session_order(&self) -> &impl wire::SessionOrder {
        &*self.0
    }
}

impl SettingsService for Serving {}

/// A person's client, connected to `sessions`.
pub(super) async fn connect_person(sessions: &Arc<Sessions>) -> Client {
    connected(sessions).await.0
}

pub(super) async fn connected(sessions: &Arc<Sessions>) -> (Client, wire::Notifications) {
    let (stream, served) = tokio::io::duplex(1 << 20);
    let info = DaemonInfo {
        version: "test".into(),
        pid: 0,
        build: BuildId::of_this_crate(),
    };
    let service = Arc::new(Serving(Arc::clone(sessions)));
    tokio::spawn(async move {
        wire::serve_connection(served, &info, service, std::future::pending()).await
    });
    let hello = ClientHello::frontend(ClientInfo {
        name: "sessions-test".into(),
        version: "0".into(),
    });
    let (client, events, _) = Client::handshake(stream, hello).await.unwrap();
    (client, events)
}
