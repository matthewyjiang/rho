//! A session's seen state, as another client of the sandbox's daemon reads it.

use std::time::Duration;

use rho_protocol::{
    methods::JobListQueried, Client, ClientHello, ClientInfo, DaemonNotification, FinishedJobs,
    JobListQuery, JobListResponse, JobSummary, Notifications, SessionSeen,
};
use rho_tui_pty::IsolatedHome;

/// Failure bound for one state to arrive.
const WAIT: Duration = Duration::from_secs(20);

/// Another client of the sandbox's daemon, following its jobs.
pub(super) struct OtherClient {
    /// For a test's own requests; dropping it ends the follow. Not every test
    /// binary has some.
    #[allow(dead_code)]
    pub(super) client: Client,
    notifications: Notifications,
    pub(super) jobs: JobListResponse,
}

impl OtherClient {
    pub(super) async fn connect(home: &IsolatedHome) -> Self {
        let socket = home.daemon_socket().expect("a daemon runs");
        let stream = tokio::net::UnixStream::connect(socket).await.unwrap();
        let hello = ClientHello::frontend(ClientInfo {
            name: "seen-test".into(),
            version: "0".into(),
        });
        let (client, notifications, _) = Client::handshake(stream, hello).await.unwrap();
        let jobs = client
            .request::<JobListQueried>(&JobListQuery::following(FinishedJobs::Include))
            .await
            .unwrap();
        Self {
            client,
            notifications,
            jobs,
        }
    }

    /// The seen state of the one session, once `holds` is true of it.
    pub(super) async fn seen_once(
        &mut self,
        what: &str,
        holds: impl Fn(SessionSeen) -> bool,
    ) -> SessionSeen {
        self.session_job(what, |job| holds(job.seen)).await.seen
    }

    /// The job of the one session, once `holds` is true of it.
    pub(super) async fn session_job(
        &mut self,
        what: &str,
        holds: impl Fn(&JobSummary) -> bool,
    ) -> JobSummary {
        let wait = async {
            loop {
                if let Some(job) = self.jobs.jobs.iter().find(|job| job.session.is_some()) {
                    if holds(job) {
                        return job.clone();
                    }
                }
                let next = self.notifications.recv().await;
                if let DaemonNotification::JobChanged(changed) =
                    next.expect("the connection stays open")
                {
                    self.jobs.apply(changed);
                }
            }
        };
        tokio::time::timeout(WAIT, wait)
            .await
            .unwrap_or_else(|_| panic!("the daemon never said the session was {what}"))
    }
}

pub(super) fn seen(seen: SessionSeen) -> bool {
    seen.seen_at_ms.is_some()
}
