//! Reading the daemon's settings on a connection, at attach and again
//! after the daemon restarts, which forgets the connection's subscription
//! and the TUI's registration.

use rho_protocol::{
    methods::{ConfigGet, ConfigRegister, ConfigSchemaAnswered, ModelListMethod},
    ClientEnvironment, ConfigGetParams, ConfigRegisterParams, ConfigSchemaParams, ModelListParams,
};
use tokio::sync::mpsc;

use super::{
    daemon_events::DaemonView,
    daemon_settings::{tui_client, DaemonSettings, ListedModels, SettingsNamespace},
};
use crate::app::daemon_client::{Daemon, Link, SettingsChange};

/// Routes `rho/config/changed` and `rho/model/changed` to the receiver
/// this returns, replacing any earlier route.
pub(super) fn route_settings(daemon: &Daemon) -> mpsc::UnboundedReceiver<SettingsChange> {
    let (sender, changes) = mpsc::unbounded_channel();
    daemon.route_settings(sender);
    changes
}

impl DaemonView {
    /// The view of what the settings route carried.
    pub(super) fn of_settings(change: SettingsChange) -> Self {
        match change {
            SettingsChange::Config(changed) => Self::SettingsChanged(Box::new(changed)),
            SettingsChange::Models(list) => Self::ModelsChanged(Box::new(list)),
        }
    }
}

/// The view of a settings read.
pub(super) fn settings_loaded(settings: anyhow::Result<DaemonSettings>) -> DaemonView {
    DaemonView::SettingsLoaded(settings.map(Box::new).map_err(|error| format!("{error:#}")))
}

/// Registers the `tui` client's settings, and reads the agent schema,
/// both namespaces' values, and the models a model setting may take,
/// which subscribes this connection to their changes. Models the daemon
/// cannot list leave the other settings readable.
///
/// The daemon answers a connection's requests concurrently, so the reads
/// go together: one round trip for all of them, but the `tui` namespace's,
/// which waits for the registration it reads. A failed registration is
/// the error reported, then the schema's, then the agent namespace's.
pub(super) async fn load_settings(link: &Link) -> anyhow::Result<DaemonSettings> {
    let tui_specs = crate::tui::client_settings::tui_setting_specs();
    let tui = async {
        link.ask::<ConfigRegister>(&ConfigRegisterParams {
            client: tui_client(),
            settings: tui_specs.clone(),
        })
        .await?;
        link.ask::<ConfigGet>(&ConfigGetParams {
            namespace: SettingsNamespace::Tui.wire(),
        })
        .await
    };
    let agent_get = ConfigGetParams {
        namespace: SettingsNamespace::Agent.wire(),
    };
    let model_list = ModelListParams {
        environment: ClientEnvironment::of_this_process(),
    };
    let (tui, schema, agent, models) = tokio::join!(
        tui,
        link.ask::<ConfigSchemaAnswered>(&ConfigSchemaParams {}),
        link.ask::<ConfigGet>(&agent_get),
        link.ask::<ModelListMethod>(&model_list),
    );
    let tui = tui?;
    let models = match models {
        Ok(list) => ListedModels::Listed(list),
        Err(error) => ListedModels::Unlisted(error.to_string()),
    };
    Ok(DaemonSettings::new(
        schema?,
        tui_specs,
        agent?.into(),
        tui.into(),
        models,
    ))
}
