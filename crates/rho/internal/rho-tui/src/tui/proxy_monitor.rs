//! Optional quota setup after a committed CLIProxyAPI login. The daemon
//! owns the draft, and only the link that created it can enable it.

use crate::tui::daemon_failure::ask_on;
use std::{fmt, sync::Arc};

use crossterm::event::{KeyCode, KeyEvent};
use futures_util::{future::BoxFuture, FutureExt};
use rho_protocol::{
    methods::{MonitorEnable, MonitorGet, MonitorValidate},
    ErrorCode, MonitorEnableParams, MonitorGetParams, MonitorGetResponse, MonitorPreview,
    MonitorState, MonitorValidateParams, MonitorValidateResponse,
};
use rho_providers::model::catalog::LoginTarget;

use super::{
    daemon_login::{LoginModel, LoginModelLists},
    line_editor::LineEditor,
    masked_input::apply_masked_key,
    App, ComposerMode, DefaultTerminal, Entry,
};
use crate::clipboard::SessionKind;
use rho_daemon_link::daemon_client::Link;

mod view;

pub(super) struct Wizard {
    target: LoginTarget,
    model: LoginModel,
    link: Arc<Link>,
    base: String,
    step: Step,
    fully_visible: bool,
}

impl fmt::Debug for Wizard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Wizard").finish_non_exhaustive()
    }
}

impl Drop for Wizard {
    fn drop(&mut self) {
        if matches!(
            self.step,
            Step::Waiting(Operation::Saving, _) | Step::Done(_) | Step::Offer(_)
        ) {
            return;
        }
        // Client::request queues the whole request on first poll. Discard even
        // a late validation without holding the composer for an acknowledgement.
        let _ = ask_on::<MonitorGet>(&self.link, &MonitorGetParams::default()).now_or_never();
    }
}

enum Operation {
    Inspecting,
    Previewing,
    Testing,
    Saving,
}

enum Step {
    Waiting(Operation, BoxFuture<'static, Step>),
    Offer(MonitorState),
    Address(MonitorState, LineEditor),
    Confirm(MonitorState, MonitorPreview),
    Key(MonitorState, MonitorPreview, LineEditor),
    Review {
        state: MonitorState,
        destination: String,
        validation: String,
        eligible: usize,
        skipped: usize,
    },
    Retry(String),
    Done(String),
}

const LOST: &str = "Connection lost. Check monitoring on the daemon machine before trying again.";
const CHANGED: &str = "Setup changed. Check the inference profile and restart /login cliproxyapi.";
const UNKNOWN: &str = "Could not confirm quota setup. Check or update the local daemon.";
const UNCONFIRMED: &str =
    "quota save unconfirmed; check monitoring on the daemon machine before retrying";

impl App {
    pub(super) async fn finish_proxy_login(
        &mut self,
        target: LoginTarget,
        lists: LoginModelLists,
        base: String,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let model = self.refresh_login(&target, lists, terminal).await?;
        if SessionKind::detect() == SessionKind::Remote {
            return self.resume_login(target, model, terminal).await;
        }
        let Ok(link) = self.info.session.daemon.connected_link().await else {
            return self.resume_login(target, model, terminal).await;
        };
        self.input_ui
            .set_composer(ComposerMode::ProxyMonitor(Box::new(Wizard {
                step: Step::inspect(&link, &base),
                target,
                model,
                link,
                base,
                fully_visible: false,
            })));
        self.set_status("CLIProxyAPI inference saved");
        Ok(())
    }

    pub(super) async fn monitor_key(
        &mut self,
        key: KeyEvent,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        let ComposerMode::ProxyMonitor(wizard) = self.input_ui.composer_mut() else {
            return Ok(false);
        };
        let leave = key.code == KeyCode::Esc
            || (key.code == KeyCode::Enter && matches!(wizard.step, Step::Done(_)));
        if !leave {
            wizard.key(key);
            self.clear_transient_key_state();
            return Ok(true);
        }
        let target = wizard.target.clone();
        let model = wizard.model.clone();
        let saving = matches!(wizard.step, Step::Waiting(Operation::Saving, _));
        let unchanged = self
            .info
            .services
            .config_repository
            .load()
            .is_ok_and(|config| {
                config
                    .providers
                    .proxy()
                    .is_some_and(|proxy| proxy.base_url.as_str() == wizard.base)
            });
        self.input_ui.set_composer(ComposerMode::Input);
        self.clear_transient_key_state();
        if saving {
            self.insert_entry(&Entry::Notice(UNCONFIRMED.into()));
        }
        if unchanged {
            self.resume_login(target, model, terminal).await?;
        } else {
            self.insert_entry(&Entry::Notice(
                "inference profile changed; check /login cliproxyapi before switching models"
                    .into(),
            ));
            self.advance_setup_screen_after_login(terminal);
        }
        Ok(true)
    }
}

/// Both terminal loops poll the same composer-owned request. Closing or
/// replacing the composer drops the future instead of routing a late reply.
pub(super) async fn advance(composer: &mut ComposerMode) {
    let ComposerMode::ProxyMonitor(wizard) = composer else {
        return std::future::pending().await;
    };
    if matches!(wizard.step, Step::Done(_)) {
        return std::future::pending().await;
    }
    wizard.step = tokio::select! {
        () = wizard.link.closed() => Step::Done(LOST.into()),
        result = async {
            match &mut wizard.step {
                Step::Waiting(_, request) => request.await,
                _ => std::future::pending().await,
            }
        } => result,
    };
    wizard.fully_visible = false;
}

impl Wizard {
    pub(super) fn paste(&mut self, text: &str) {
        if let Step::Address(_, editor) | Step::Key(_, _, editor) = &mut self.step {
            editor.insert_text(text);
        }
    }

    fn key(&mut self, key: KeyEvent) {
        if !self.link.is_alive() {
            self.step = Step::Done(LOST.into());
            return;
        }
        if !self.fully_visible {
            return;
        }
        let enter = key.code == KeyCode::Enter && key.modifiers.is_empty();
        self.step = match &mut self.step {
            Step::Offer(state) if enter => Step::Address(*state, LineEditor::new("")),
            Step::Address(state, editor) if enter => Step::Waiting(
                Operation::Previewing,
                preview(
                    self.link.clone(),
                    self.base.clone(),
                    *state,
                    MonitorGetParams::preview(editor.value.trim()),
                )
                .boxed(),
            ),
            Step::Confirm(state, preview) if enter => {
                Step::Key(*state, preview.clone(), LineEditor::new(""))
            }
            Step::Key(state, preview, editor) if enter && !editor.value.is_empty() => {
                let params = MonitorValidateParams::new(preview, std::mem::take(&mut editor.value));
                let destination = std::mem::take(&mut preview.destination);
                Step::Waiting(
                    Operation::Testing,
                    validate(self.link.clone(), *state, destination, params).boxed(),
                )
            }
            Step::Address(_, editor) | Step::Key(_, _, editor) => {
                let _ = apply_masked_key(editor, key);
                return;
            }
            Step::Retry(_) if enter => Step::inspect(&self.link, &self.base),
            Step::Review { .. } if key.code == KeyCode::Char('r') => {
                Step::inspect(&self.link, &self.base)
            }
            Step::Review { validation, .. }
                if key.code == KeyCode::Char('e') && key.modifiers.is_empty() =>
            {
                let params = MonitorEnableParams::new(std::mem::take(validation));
                // Queue the confirmed write before a buffered Esc can close
                // this composer. Saving means we can only stop waiting.
                let mut save = enable(self.link.clone(), self.base.clone(), params).boxed();
                match save.as_mut().now_or_never() {
                    Some(result) => result,
                    None => Step::Waiting(Operation::Saving, save),
                }
            }
            _ => return,
        };
        self.fully_visible = false;
    }
}

impl Step {
    fn inspect(link: &Arc<Link>, base: &str) -> Self {
        let link = link.clone();
        let base = base.to_owned();
        Self::Waiting(
            Operation::Inspecting,
            async move {
                match inspect(&link, &base).await {
                    Ok(state) => Step::Offer(state),
                    Err(message) => Step::Done(message.into()),
                }
            }
            .boxed(),
        )
    }
}

async fn inspect(link: &Link, base: &str) -> Result<MonitorState, &'static str> {
    match ask_on::<MonitorGet>(link, &MonitorGetParams::default()).await {
        Ok(current) if current.inference_base.as_deref() != Some(base) => Err(CHANGED),
        Ok(current)
            if matches!(
                current.state,
                MonitorState::Off | MonitorState::CurrentProfile | MonitorState::Other
            ) =>
        {
            Ok(current.state)
        }
        Err(err) if err.error_code() == Some(ErrorCode::MethodNotFound) => {
            Err("Update the local daemon to set up quota monitoring.")
        }
        _ => Err(UNKNOWN),
    }
}

async fn preview(
    link: Arc<Link>,
    base: String,
    expected: MonitorState,
    params: MonitorGetParams,
) -> Step {
    match ask_on::<MonitorGet>(&link, &params).await {
        Ok(MonitorGetResponse {
            state,
            inference_base: Some(profile),
            preview: Some(preview),
            ..
        }) if base == profile && state == expected => Step::Confirm(state, preview),
        Err(error) if error.error_code() == Some(ErrorCode::InvalidParams) => Step::Retry(
            "Enter the full HTTPS management.html or /v8/management URL. \
                 HTTP requires literal loopback."
                .into(),
        ),
        Ok(_) => Step::Done(CHANGED.into()),
        Err(_) => Step::Retry(UNKNOWN.into()),
    }
}

async fn validate(
    link: Arc<Link>,
    state: MonitorState,
    destination: String,
    params: MonitorValidateParams,
) -> Step {
    match ask_on::<MonitorValidate>(&link, &params).await {
        Ok(MonitorValidateResponse::Ready {
            validation,
            eligible,
            skipped,
        }) if eligible > 0 && !validation.is_empty() => Step::Review {
            state,
            destination,
            validation,
            eligible,
            skipped,
        },
        Ok(MonitorValidateResponse::Failed { reason }) => Step::Retry(view::failure(reason)),
        Err(error) if error.error_code() == Some(ErrorCode::ConfigConflict) => {
            Step::Retry(CHANGED.into())
        }
        Err(error) if error.error_code() == Some(ErrorCode::InvalidParams) => Step::Retry(
            "Enter a dedicated management key without spaces or control characters.".into(),
        ),
        _ => Step::Retry(UNKNOWN.into()),
    }
}

async fn enable(link: Arc<Link>, base: String, params: MonitorEnableParams) -> Step {
    match ask_on::<MonitorEnable>(&link, &params).await {
        Ok(saved) if saved.cleanup_pending => Step::Done(
            "Monitoring enabled. Check the credential store for incomplete cleanup.".into(),
        ),
        Ok(_) => Step::Done("Quota monitoring enabled. Use /limits to refresh.".into()),
        Err(error) if error.error_code() == Some(ErrorCode::ConfigConflict) => {
            Step::Retry(CHANGED.into())
        }
        Err(_) => {
            let association = match inspect(&link, &base).await {
                Ok(state) => view::association(state),
                Err(_) => "Current status unknown.",
            };
            Step::Retry(format!(
                "Save unconfirmed. {association} Check cliproxyapi-monitor.pending \
                 and the credential store before retrying."
            ))
        }
    }
}
