//! A new session before its first prompt, which the daemon does not have
//! yet: the TUI shows the options it will open with, takes setting changes
//! and added directories as a daemon session would, and keeps the context
//! a `!` command or `/remember` adds. The first prompt opens it with all of that, so a
//! TUI that never prompts leaves nothing behind in the daemon.

use crate::tui::daemon_failure::reach;
use std::sync::Arc;

use anyhow::Context;
use rho_protocol::{ClientEnvironment, ErrorCode, SessionChange, SessionNewParams};
use tokio::sync::watch;

use super::{
    attach::{Attached, Connection},
    initial_settings::{carry, changes_between, configure_all, open_new, ModelChange, Refused},
    DaemonSession, Following, Target, LOST, NOT_OPENED,
};
use crate::tui::{
    daemon_events::DaemonView,
    daemon_launch::{DaemonLaunch, InitialSettings},
    daemon_options::{change_failure, setting_name},
    daemon_requests::DaemonRequests,
    daemon_settings_read::{load_settings, route_settings, settings_loaded},
};
use rho_daemon_link::daemon_client::Link;
use rho_sessions::app::{DraftOptions, SettingChangeError, SettingOrigin};

/// Why a draft could not open while no model is set up, which the TUI
/// can choose itself.
const NO_MODEL: &str =
    "no model is set up: choose one with /model, after /login if no provider is signed in";

/// A session the first prompt opens.
pub(super) struct Draft {
    pub(super) options: DraftOptions,
    // Never carried by SettingOrigins, even when /new keeps the model.
    persistent_reasoning: bool,
    /// Context a `!` command or `/remember` added, in order, sent once
    /// the session opened and before its first prompt.
    context: Vec<SessionChange>,
    /// The connection the settings were read on.
    settings_link: Arc<Link>,
}

impl DaemonSession {
    /// The live connection on which this frontend read its model list. A
    /// replacement connection has no credential context until settings load.
    pub(in crate::tui) fn settings_link(&self) -> Option<Arc<Link>> {
        match &self.following {
            Following::Draft(draft) => draft
                .settings_link
                .is_alive()
                .then(|| draft.settings_link.clone()),
            Following::Attached(_) => self.live_link().ok(),
        }
    }

    /// Connects to the daemon, on a connection of its own, for a new
    /// session the first prompt opens with `options`.
    pub(super) async fn drafted(
        launch: DaemonLaunch,
        options: DraftOptions,
    ) -> anyhow::Result<Self> {
        let Connection {
            daemon,
            link,
            settings_changes,
        } = Connection::open().await?;
        let settings = load_settings(&link).await;
        let (target, requests) = watch::channel(Target::Unopened);
        let pending = vec![
            settings_loaded(settings),
            DaemonView::Options(Box::new(options.options())),
            DaemonView::PersistentReasoning(
                options.supports_persistent_reasoning().then_some(false),
            ),
        ];
        Ok(Self {
            requests: Some(DaemonRequests::new(requests, Arc::clone(&daemon))),
            daemon,
            launch,
            settings_changes,
            target,
            pending,
            logins: None,
            following: Following::Draft(Box::new(Draft {
                options,
                persistent_reasoning: false,
                context: Vec::new(),
                settings_link: link,
            })),
        })
    }

    /// The options of a session not opened yet, as they are now; `None`
    /// once it opened, whose options the daemon reports.
    pub(in crate::tui) fn draft_options(&self) -> Option<rho_protocol::SessionOptions> {
        match &self.following {
            Following::Draft(draft) => Some(draft.options.options()),
            Following::Attached(_) => None,
        }
    }

    /// Whether the session waits for its first prompt to open.
    pub(in crate::tui) fn is_draft(&self) -> bool {
        matches!(self.following, Following::Draft(_))
    }

    /// Opens the session the first prompt opens, with the settings
    /// chosen meanwhile, and attaches to it; nothing once it is open. The
    /// settings apply before the attach; the rest are the config the
    /// daemon read as it opened the session. One carried from the session
    /// `/new` replaced keeps the new session's own when the daemon
    /// refuses it, but for a model it knows and can't open the session on,
    /// as when that model's prompt file is broken: that fails the open, as
    /// a chosen one does, rather than run the prompt on another model
    /// unsaid. A carried model without credentials stays too, and asks for
    /// a login. A chosen one the daemon refuses fails the open and leaves
    /// the draft, so no turn runs on settings nobody chose, and the session
    /// it made, which nothing follows or saved, is discarded at the
    /// daemon's next idle sweeps.
    pub(in crate::tui) async fn open_drafted(&mut self) -> anyhow::Result<()> {
        let Following::Draft(draft) = &self.following else {
            return Ok(());
        };
        let mut setup = self.launch.setup.clone();
        // The launch's, and those `/add-dir` added since.
        setup.additional_directories = draft.options.added_dirs().to_vec();
        // The daemon opens the session on the model its setup names, else
        // on the config's, which a chosen one is switched from once open.
        // The setup names it while `config.toml` names none, and when it is
        // carried, so a broken prompt file for it fails the open rather
        // than leave the session on the config's model.
        let link = reach(&self.daemon).await.context(LOST)?;
        let picked = link
            .applies_setup_models()
            .then(|| draft.options.picked_model())
            .flatten();
        let carried = draft.options.origins().model_origin() == SettingOrigin::Carried;
        if carried
            || self
                .launch
                .config_now()
                .is_none_or(|(settled, _)| settled.conversation_model.is_none())
        {
            setup.model = picked.clone();
        }
        let mut params = SessionNewParams::new(
            self.launch.cwd.clone(),
            ClientEnvironment::of_this_process(),
        )
        .agent(self.launch.agent.clone())
        .setup(setup);
        let mut created = open_new(&link, &mut params, picked).await;
        // A carried model the daemon does not take: the config's.
        if let Err(refused) = &created {
            if carried
                && params.setup.model.is_some()
                && refused.error_code() == Some(ErrorCode::InvalidParams)
            {
                params.setup.model = None;
                created = open_new(&link, &mut params, /*model*/ None).await;
            }
        }
        let created = match created {
            Ok(created) => created,
            Err(refused) if refused.error_code() == Some(ErrorCode::ModelRequired) => {
                anyhow::bail!(NO_MODEL)
            }
            Err(error) => {
                return Err(anyhow::Error::new(error).context("could not open a daemon session"))
            }
        };
        let link = self.daemon.current().await.context(LOST)?;
        let model = if draft.options.switched_model() {
            ModelChange::Switch
        } else {
            ModelChange::Setup
        };
        // Chosen settings must apply; carried ones from the session `/new`
        // replaced apply where the daemon takes them, as they did when
        // `/new` opened the session at once. Both keep the model-first
        // order, since the model decides what the others may pick. The
        // draft's config may be older than the daemon's, whose own stands.
        // Opt-in is required, even if all the other settings came from
        // config. An older daemon or a differently routed provider must
        // refuse the open rather than send an ordinary first prompt.
        let changes = changes_between(&created.options, &draft.options.options(), model);
        let chosen = changes.into_iter().map(|change| {
            let origin = draft.options.origins().of(&change);
            (change, origin)
        });
        let opt_in = draft.persistent_reasoning.then_some((
            SessionChange::PersistentReasoning { enabled: true },
            SettingOrigin::Chosen,
        ));
        for (change, origin) in chosen.chain(opt_in) {
            match origin {
                SettingOrigin::Config => {}
                SettingOrigin::Carried => {
                    carry(&link, &created.session, vec![change]).await;
                }
                SettingOrigin::Chosen => {
                    if let Err(refused) = configure_all(&link, &created.session, vec![change]).await
                    {
                        let Refused { change, error } = *refused;
                        return Err(anyhow::Error::new(error).context(format!(
                            "could not set the session's {}",
                            setting_name(&change)
                        )));
                    }
                }
            }
        }
        let origins = draft.options.origins().clone();
        let settings_link = Arc::clone(&draft.settings_link);
        let Attached {
            mut attachment,
            link,
            views,
            // A new session runs no turn for them to wait for.
            queued: _,
        } = Self::attach(
            &self.daemon,
            created.session,
            Some(params),
            &self.launch,
            InitialSettings::Kept,
        )
        .await?;
        attachment.origins = origins;
        // A connection since the settings were read has none of their
        // subscription.
        if !Arc::ptr_eq(&link, &settings_link) {
            self.settings_changes = route_settings(&self.daemon);
            self.pending
                .push(settings_loaded(load_settings(&link).await));
        }
        // Nothing to replay: the transcript keeps what the TUI showed
        // before the session opened.
        self.pending.extend(
            views
                .into_iter()
                .filter(|view| !matches!(view, DaemonView::Clear)),
        );
        self.target.send_replace(Target::Attached {
            link,
            session: attachment.id.clone(),
        });
        let Following::Draft(draft) = std::mem::replace(
            &mut self.following,
            Following::Attached(Box::new(attachment)),
        ) else {
            unreachable!("the draft was matched above");
        };
        let requests = self
            .requests
            .as_ref()
            .expect("followed session has requests");
        for context in draft.context {
            requests.carry(context)?;
        }
        Ok(())
    }

    /// Takes `change` for the session not opened yet: a setting applies
    /// to the draft, whose options show as the daemon's would; context
    /// waits for the session to open. Either counts as finished now, as
    /// the app counts every change it asked for.
    pub(super) fn configure_draft(
        &mut self,
        change: SessionChange,
        made_on: Option<Arc<rho_sessions::config::Config>>,
    ) {
        let Following::Draft(draft) = &mut self.following else {
            return;
        };
        let options = &mut draft.options;
        let applied = match &change {
            SessionChange::Model { model, auth, .. } => options.set_model(model, auth.as_deref()),
            SessionChange::Reasoning { level } => options.set_reasoning(*level),
            SessionChange::FastMode { enabled } => options.set_fast_mode(*enabled),
            SessionChange::PersistentReasoning { enabled } => {
                if *enabled && !options.supports_persistent_reasoning() {
                    Err(SettingChangeError::Unsupported(
                        "persistent reasoning is not available for this model".into(),
                    ))
                } else {
                    draft.persistent_reasoning = *enabled;
                    Ok(())
                }
            }
            // Against the classifier models saved since the draft was
            // made, which a model picker for Auto may just have saved.
            SessionChange::PermissionMode { mode } => options.set_permission_mode(
                *mode,
                made_on
                    .as_deref()
                    .expect("a permission mode change moves a setting"),
            ),
            SessionChange::Context { .. } => {
                draft.context.push(change.clone());
                Ok(())
            }
            SessionChange::AddDirectory { path } => options.add_directory(path.clone()),
            SessionChange::RemoveDirectory { path } => options.remove_directory(path).map(drop),
            // The session reads the agent and model lists as it opens; the
            // draft's models follow the auths the app reads
            // (`set_draft_auths`) and the lists the daemon fetches
            // (`model_lists_changed`).
            SessionChange::AgentCatalog | SessionChange::ModelCatalog => Ok(()),
            // Each needs a turn or a saved conversation, which a session
            // has only once its first prompt opened it.
            SessionChange::ModelAfterCompaction { .. }
            | SessionChange::SelectNode { .. }
            | SessionChange::RewindWorkspace { .. } => {
                Err(SettingChangeError::Unsupported(NOT_OPENED.into()))
            }
            // `SessionChange` is non-exhaustive; the TUI sends only the above.
            _ => Err(SettingChangeError::Unsupported(NOT_OPENED.into())),
        };
        self.pending.push(DaemonView::ConfigureFinished {
            refused: applied.is_err(),
        });
        match (applied, &change) {
            (
                Ok(()),
                SessionChange::AddDirectory { path } | SessionChange::RemoveDirectory { path },
            ) => {
                let did = match change {
                    SessionChange::RemoveDirectory { .. } => "removed",
                    _ => "added",
                };
                // As the daemon says it of an opened session.
                self.pending.push(DaemonView::Notice(format!(
                    "{did} directory {}",
                    rho_other_agents::paths::display(path)
                )));
                self.pending
                    .push(DaemonView::Options(Box::new(draft.options.options())));
            }
            (Ok(()), _) => {
                if let Some(made_on) = made_on {
                    draft.options.chose(&change, made_on);
                }
                draft.publish_options(&mut self.pending);
            }
            (Err(error), _) => self.pending.push(DaemonView::Error(format!(
                "{}: {error}",
                change_failure(&change)
            ))),
        }
    }

    /// Lists the models of `auths` in a draft's options, as the app read
    /// them from the credential store; nothing once the session opened,
    /// whose options the daemon reports.
    pub(in crate::tui) fn set_draft_auths(&mut self, auths: &[String]) {
        if let Following::Draft(draft) = &mut self.following {
            if draft.options.set_available_auths(auths) {
                draft.publish_options(&mut self.pending);
            }
        }
    }

    /// Shows what a draft will open with now that `config.toml` changed;
    /// nothing once the session opened, which keeps the settings it opened
    /// with. A file that does not load leaves the draft as it was, as the
    /// daemon keeps its last good settings.
    pub(in crate::tui) fn config_changed(&mut self) {
        let Following::Draft(draft) = &mut self.following else {
            return;
        };
        if let Some((config, _)) = self.launch.config_now() {
            draft.options.follow_config(config);
            draft.publish_options(&mut self.pending);
        }
    }

    /// Lists a draft's models again once the daemon fetched model lists,
    /// which may add or drop some; nothing once the session opened, whose
    /// options the daemon refreshes itself.
    pub(in crate::tui) fn model_lists_changed(&mut self) {
        if let Following::Draft(draft) = &self.following {
            self.pending
                .push(DaemonView::Options(Box::new(draft.options.options())));
        }
    }
}

impl Draft {
    fn publish_options(&mut self, pending: &mut Vec<DaemonView>) {
        let supported = self.options.supports_persistent_reasoning();
        if !supported {
            self.persistent_reasoning = false;
        }
        pending.push(DaemonView::Options(Box::new(self.options.options())));
        pending.push(DaemonView::PersistentReasoning(
            supported.then_some(self.persistent_reasoning),
        ));
    }
}
