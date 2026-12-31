//! What this machine tells a linked machine over their live link, and asks
//! of it for a person, each bounded by [`TELL_TIMEOUT`]: an unlink, what it
//! lets the other do here ([`report_grants`]), and a vouched device's code
//! ([`ask`]).

use std::sync::Arc;

use rho_protocol::{
    methods::{MeshGrantReport, Method},
    Client, ClientError, LinkGrant, MeshGrantReportParams,
};
use tokio::{sync::watch, time::Duration};

/// The longest this machine waits for a linked machine to answer what it
/// tells it about the link, an unlink or a grant, or asks of it for a
/// person ([`ask`]), a vouched device's code.
//
// A person waits on an unlink. The far daemon answers from its link store,
// within a millisecond (`STORE_POLL`), plus a relayed NetBird round trip of
// a few hundred; past 10 s the link is as good as down, and the other side
// learns when it next reaches this one. A vouched device's code is two
// writes to the same store, as a pairing code's mint is.
pub(crate) const TELL_TIMEOUT: Duration = Duration::from_secs(10);

/// What a live connection reports to a linked machine of what it may do
/// here ([`report_grants`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Report {
    pub(super) grant: LinkGrant,
    /// Whether this machine takes its vouches for devices.
    pub(super) vouch_accepted: bool,
}

/// Reports `report`, what this machine lets a linked machine do here, over
/// `client`, its connection, at once and again on each change, best
/// effort: one the far side did not take is reported again with the next
/// change or connection. Returns once the machine is forgotten.
pub(super) async fn report_grants(client: Arc<Client>, mut report: watch::Receiver<Report>) {
    loop {
        let Report {
            grant,
            vouch_accepted,
        } = report.borrow_and_update().clone();
        let params = MeshGrantReportParams::new(&grant).with_vouch_accepted(vouch_accepted);
        tell::<MeshGrantReport>(&client, &params).await;
        if report.changed().await.is_err() {
            return;
        }
    }
}

/// Asks `M` of a linked machine over `client`, its connection, for a
/// person who waits on the answer, as on an unlink's: the answer, or `None`
/// when it took over [`TELL_TIMEOUT`].
pub(crate) async fn ask<M: Method>(
    client: &Client,
    params: &M::Params,
) -> Option<Result<M::Result, ClientError>> {
    tokio::time::timeout(TELL_TIMEOUT, client.request::<M>(params))
        .await
        .ok()
}

/// Sends `params` over `client`, a linked machine's connection, waiting at
/// most [`TELL_TIMEOUT`]: its answer, or none, logged.
pub(super) async fn tell<M: Method>(client: &Client, params: &M::Params) -> Option<M::Result> {
    match ask::<M>(client, params).await {
        Some(Ok(answer)) => Some(answer),
        Some(Err(error)) => {
            tracing::info!(target: "rho_coding_agent::app::mesh::supervisor::tell", method = M::NAME, %error, "a linked machine refused what this one told it");
            None
        }
        None => {
            tracing::info!(target: "rho_coding_agent::app::mesh::supervisor::tell",
                method = M::NAME,
                "a linked machine did not answer within TELL_TIMEOUT ({TELL_TIMEOUT:?})"
            );
            None
        }
    }
}
