//! Telling the daemon that the person saw a session.

use rho_protocol::{
    methods::SessionSeenMethod, Client, DaemonFeature, SessionId, SessionSeenParams,
};

/// Tells the daemon behind `client` that the person saw `session`, which
/// stops every client from listing it as unread. A daemon that keeps no such
/// state is not asked, and a failure is not worth showing: at worst the
/// session stays unread.
pub(crate) async fn mark_seen(client: &Client, session: SessionId) {
    if !client
        .daemon_features()
        .contains(&DaemonFeature::SessionSeen)
    {
        return;
    }
    let params = SessionSeenParams::new(session);
    if let Err(error) = client.request::<SessionSeenMethod>(&params).await {
        tracing::debug!(%error, "could not report a session as seen");
    }
}
