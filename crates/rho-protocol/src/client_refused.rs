//! A connection whose hello the daemon refused for its version, which still
//! serves updating or restarting the daemon ([`crate::RefusedConnection`]).

use crate::methods::*;
use crate::{Client, ClientError};

/// A connection to a daemon older than this client that refused its hello
/// but serves updating or restarting it, as
/// [`crate::VersionRefusal::connection`] says: a person's frontend brings
/// the daemon up to date without a console, then connects again. It sends
/// only what such a connection serves, in shapes every version reads, and
/// hears no notifications.
pub struct RefusedClient {
    client: Client,
}

impl RefusedClient {
    pub(crate) fn new(client: Client) -> Self {
        Self { client }
    }

    /// [`DAEMON_RESTART`]: the daemon restarts, interrupting the turns under
    /// way, and closes the connection.
    pub async fn restart(&self) -> Result<RestartResponse, ClientError> {
        self.client.request::<Restart>(&RestartParams {}).await
    }

    /// [`DAEMON_UPDATE`]: the update starts, and its output streams.
    pub async fn update(
        &self,
        params: &DaemonUpdateParams,
    ) -> Result<DaemonUpdateResponse, ClientError> {
        self.client.request::<DaemonUpdateMethod>(params).await
    }

    /// [`DAEMON_UPDATE_RESULT`]: what the update did, once it is over.
    pub async fn update_result(
        &self,
        params: &DaemonUpdateResultParams,
    ) -> Result<DaemonUpdateResult, ClientError> {
        self.client
            .request::<DaemonUpdateResultMethod>(params)
            .await
    }

    /// [`DAEMON_UPDATE_CHECK`]: whether a newer rho is available, where the
    /// refusal's [`crate::RefusedConnection::update_check`] says the
    /// connection serves it.
    pub async fn update_check(&self) -> Result<DaemonUpdateCheck, ClientError> {
        self.update_check_with(&DaemonUpdateCheckParams::default())
            .await
    }

    /// [`Self::update_check`], asking as `params` say. A channel only where
    /// [`crate::RefusedConnection::release_channels`] says the connection
    /// takes one.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): give RefusedClient::update_check the params and drop update_check_with.
    pub async fn update_check_with(
        &self,
        params: &DaemonUpdateCheckParams,
    ) -> Result<DaemonUpdateCheck, ClientError> {
        self.client.request::<DaemonUpdateCheckMethod>(params).await
    }

    /// [`HOST_STREAM_READ`] of the update's output.
    pub async fn read_stream(
        &self,
        params: &HostStreamReadParams,
    ) -> Result<HostStreamReadResponse, ClientError> {
        self.client.request::<HostStreamRead>(params).await
    }

    /// [`HOST_STREAM_CLOSE`] of the update's output.
    pub async fn close_stream(
        &self,
        params: &HostStreamCloseParams,
    ) -> Result<HostStreamCloseResponse, ClientError> {
        self.client.request::<HostStreamClose>(params).await
    }
}
