//! Reading the daemon's settings on a connection, at attach and again
//! after the daemon restarts, which forgets the connection's subscription
//! and the TUI's registration.

use crate::tui::daemon_failure::{ask, ask_on};
use rho_protocol::{
    methods::{ConfigGet, ConfigRegister, ConfigSchemaAnswered, ModelListMethod},
    ClientEnvironment, ConfigChangedParams, ConfigGetParams, ConfigRegisterParams,
    ConfigSchemaParams, DaemonFeature, ModelListParams,
};
use tokio::sync::mpsc;

use super::{
    daemon_events::DaemonView,
    daemon_settings::{tui_client, DaemonSettings, ListedModels, SettingsNamespace},
    exclusive_screen::ExclusiveOccupant,
    settings_screen::SettingsUpdate,
    sync_state::{SyncReading, SyncUpdate},
    App,
};
use rho_daemon_link::daemon::DAEMON_RESTART_TIMEOUT;
use rho_daemon_link::daemon_client::{Daemon, Link, SettingsChange};
use rho_daemon_link::machines_sync::View;

/// Routes `rho/config/changed`, `rho/model/changed` and
/// `rho/shared/changed` to the receiver this returns, replacing any earlier route.
pub(super) fn route_settings(daemon: &Daemon) -> mpsc::UnboundedReceiver<SettingsChange> {
    let (sender, changes) = mpsc::unbounded_channel();
    daemon.route_settings(sender);
    changes
}

impl DaemonView {
    /// The card that says the project's hooks are off, as a line that says
    /// where to see them.
    pub(super) fn hooks_off(self) -> Self {
        match self {
            Self::Card(card) => Self::Notice(format!("{}. See /hooks", card.title)),
            other => other,
        }
    }

    /// A card that shows as its title until opened.
    pub(super) fn on_one_line(self) -> Self {
        match self {
            Self::Card(card) => Self::LineCard(card),
            other => other,
        }
    }

    /// The view of what the settings route carried.
    pub(super) fn of_settings(change: SettingsChange) -> Self {
        match change {
            SettingsChange::Config(changed) => Self::SettingsChanged(Box::new(changed)),
            SettingsChange::Models(list) => Self::ModelsChanged(Box::new(list)),
            SettingsChange::Shared => Self::Sync(SyncUpdate::Changed),
        }
    }
}

/// The view of a settings read.
pub(super) fn settings_loaded(settings: anyhow::Result<DaemonSettings>) -> DaemonView {
    DaemonView::SettingsLoaded(settings.map(Box::new).map_err(|error| format!("{error:#}")))
}

impl App {
    /// The credential store choice edited config.toml outside the daemon's
    /// settings writer. Read the agent values and their revision together now,
    /// so the first model save still detects edits made during sign-in.
    pub(super) async fn refresh_setup_settings(&mut self) -> anyhow::Result<()> {
        let ExclusiveOccupant::Setup(screen) = &mut self.exclusive else {
            return Ok(());
        };
        if !screen.store_needs_read {
            return Ok(());
        }
        let daemon = self.info.session.daemon.daemon();
        let params = ConfigGetParams {
            namespace: SettingsNamespace::Agent.wire(),
        };
        let read = ask::<ConfigGet>(&daemon, &params);
        let agent = tokio::time::timeout(DAEMON_RESTART_TIMEOUT, read).await??;
        screen.store_needs_read = false;
        self.show_daemon_settings(SettingsUpdate::Changed(Box::new(ConfigChangedParams {
            namespace: params.namespace,
            revision: agent.revision,
            values: agent.values,
            errors: agent.errors,
        })));
        Ok(())
    }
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
        ask_on::<ConfigRegister>(
            link,
            &ConfigRegisterParams {
                client: tui_client(),
                settings: tui_specs.clone(),
            },
        )
        .await?;
        ask_on::<ConfigGet>(
            link,
            &ConfigGetParams {
                namespace: SettingsNamespace::Tui.wire(),
            },
        )
        .await
    };
    let agent_get = ConfigGetParams {
        namespace: SettingsNamespace::Agent.wire(),
    };
    let model_list = ModelListParams {
        environment: ClientEnvironment::of_this_process(),
    };
    // Read whether or not this machine syncs, which subscribes it to when
    // that changes. A failure is shown in `/config` and `/machines`.
    let sync = async {
        if !link.names(DaemonFeature::SharedSetup) {
            return SyncReading::Unsupported;
        }
        match View::read(link.client()).await {
            Ok(view) => SyncReading::Read(Box::new(view)),
            Err(error) => SyncReading::Failed(error.to_string()),
        }
    };
    let (tui, schema, agent, models, sync) = tokio::join!(
        tui,
        ask_on::<ConfigSchemaAnswered>(link, &ConfigSchemaParams {}),
        ask_on::<ConfigGet>(link, &agent_get),
        ask_on::<ModelListMethod>(link, &model_list),
        sync,
    );
    let tui = tui?;
    let models = match models {
        Ok(list) => ListedModels::Listed(list),
        Err(error) => ListedModels::Unlisted(error.to_string()),
    };
    let mut settings = DaemonSettings::new(schema?, tui_specs, agent?.into(), tui.into(), models);
    settings.set_sync(sync);
    Ok(settings)
}
