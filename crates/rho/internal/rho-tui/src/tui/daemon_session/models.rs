//! Having the daemon fetch the provider model lists for the TUI
//! (`rho/model/refresh`): the daemon owns them, so every client reads the
//! lists it fetched.

use crate::tui::daemon_failure::ask_on;
use rho_protocol::{
    methods::ModelRefresh, ClientEnvironment, ModelRefreshParams, ModelRefreshResponse,
    ModelRefreshTarget,
};

use super::DaemonSession;

impl DaemonSession {
    /// Has the daemon fetch the model lists with this process's
    /// credentials: `only` one provider's, or every signed-in provider's
    /// and the models.dev catalog. Answers once every fetch ended.
    pub(in crate::tui) fn refresh_models(
        &self,
        only: Option<ModelRefreshTarget>,
    ) -> impl std::future::Future<Output = anyhow::Result<ModelRefreshResponse>> + use<> {
        let params = ModelRefreshParams {
            environment: ClientEnvironment::of_this_process(),
            only,
        };
        let link = self.connected_link();
        async move {
            let link = link.await?;
            Ok(ask_on::<ModelRefresh>(&link, &params).await?)
        }
    }
}
