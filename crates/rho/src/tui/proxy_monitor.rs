//! Optional quota setup after a committed CLIProxyAPI login. Only the daemon
//! owns the draft, and only the link that created it can enable it.

use std::{fmt, future::Future, pin::Pin, sync::Arc};

use crossterm::event::{KeyCode, KeyEvent};
use rho_protocol::{
    methods::{MonitorEnable, MonitorGet, MonitorValidate},
    ClientError, ErrorCode, MonitorEnableParams, MonitorGetParams, MonitorGetResponse,
    MonitorPreview, MonitorState, MonitorValidateParams, MonitorValidateResponse,
};
use rho_providers::model::catalog::LoginTarget;

use super::{
    daemon_login::LoginModelLists, line_editor::LineEditor, masked_input::apply_masked_key, App,
    ComposerMode, DefaultTerminal, Entry,
};
use crate::{app::daemon_client::Link, clipboard::SessionKind};

mod view;

pub(super) struct Wizard {
    target: LoginTarget,
    link: Arc<Link>,
    base: String,
    state: MonitorState,
    step: Step,
    fully_visible: bool,
}

impl fmt::Debug for Wizard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Wizard").finish_non_exhaustive()
    }
}

enum Step {
    Offer,
    Address(LineEditor),
    Confirm(MonitorPreview),
    Key(MonitorPreview, LineEditor),
    Testing(Pin<Box<dyn Future<Output = Step> + Send>>),
    Review {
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

impl App {
    pub(super) async fn finish_proxy_login(
        &mut self,
        target: LoginTarget,
        lists: LoginModelLists,
        base: String,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        self.refresh_login(&target, lists, terminal).await?;
        if SessionKind::detect() != SessionKind::Remote {
            if let Ok(link) = self.info.session.daemon.connected_link().await {
                match inspect(&link, &base).await {
                    Ok(state) => {
                        self.input_ui
                            .set_composer(ComposerMode::ProxyMonitor(Box::new(Wizard {
                                target,
                                link,
                                base,
                                state,
                                step: Step::Offer,
                                fully_visible: false,
                            })));
                        self.set_status("CLIProxyAPI inference saved");
                        return Ok(());
                    }
                    Err(message) => self.insert_entry(&Entry::Notice(message.into())),
                }
            }
        }
        self.resume_login(target, terminal).await
    }

    pub(super) async fn monitor_key(
        &mut self,
        key: KeyEvent,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        let ComposerMode::ProxyMonitor(wizard) = self.input_ui.composer_mut() else {
            return Ok(false);
        };
        if key.code == KeyCode::Esc
            || (key.code == KeyCode::Enter && matches!(wizard.step, Step::Done(_)))
        {
            let ComposerMode::ProxyMonitor(wizard) = self.input_ui.take_composer() else {
                unreachable!()
            };
            if wizard.link.is_alive() {
                let _ = wizard
                    .link
                    .request::<MonitorGet>(&MonitorGetParams::default())
                    .await;
            }
            self.resume_login(wizard.target, terminal).await?;
        } else {
            wizard.key(key).await;
        }
        self.clear_transient_key_state();
        Ok(true)
    }
}

async fn inspect(link: &Link, base: &str) -> Result<MonitorState, &'static str> {
    match link
        .request::<MonitorGet>(&MonitorGetParams::default())
        .await
    {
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
            Err("update the local daemon to set up quota monitoring")
        }
        _ => Err(UNKNOWN),
    }
}

/// The composer owns the pending request. Esc drops it; no detached response
/// can update a later login. A passive get invalidates even a late validation.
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
                Step::Testing(request) => request.await,
                _ => std::future::pending().await,
            }
        } => result,
    };
    wizard.fully_visible = false;
}

impl Wizard {
    pub(super) fn paste(&mut self, text: &str) {
        if let Step::Address(editor) | Step::Key(_, editor) = &mut self.step {
            editor.insert_text(text);
        }
    }

    async fn key(&mut self, key: KeyEvent) {
        if !self.link.is_alive() {
            self.step = Step::Done(LOST.into());
            return;
        }
        if !self.fully_visible {
            return;
        }
        let enter = key.code == KeyCode::Enter && key.modifiers.is_empty();
        self.step = match &mut self.step {
            Step::Offer if enter => Step::Address(LineEditor::new("")),
            Step::Address(editor) if enter => {
                let params = MonitorGetParams::preview(editor.value.trim());
                match self.link.request::<MonitorGet>(&params).await {
                    Ok(MonitorGetResponse {
                        state,
                        inference_base: Some(base),
                        preview: Some(preview),
                        ..
                    }) if base == self.base && state == self.state => Step::Confirm(preview),
                    Err(error) if error.error_code() == Some(ErrorCode::InvalidParams) => {
                        Step::Retry("Enter the full HTTPS management.html or /v8/management URL. HTTP requires literal loopback.".into())
                    }
                    Ok(_) => Step::Done(CHANGED.into()),
                    Err(_) => Step::Retry(UNKNOWN.into()),
                }
            }
            Step::Confirm(preview) if enter => Step::Key(preview.clone(), LineEditor::new("")),
            Step::Key(preview, editor) if enter && !editor.value.is_empty() => {
                let params = MonitorValidateParams::new(preview, std::mem::take(&mut editor.value));
                let destination = std::mem::take(&mut preview.destination);
                let link = Arc::clone(&self.link);
                Step::Testing(Box::pin(async move {
                    let result = link.request::<MonitorValidate>(&params).await;
                    validation(result, destination)
                }))
            }
            Step::Address(editor) | Step::Key(_, editor) => {
                let _ = apply_masked_key(editor, key);
                return;
            }
            Step::Retry(_) if enter => self.restart().await,
            Step::Review { .. } if key.code == KeyCode::Char('r') => self.restart().await,
            Step::Review { validation, .. }
                if key.code == KeyCode::Char('e') && key.modifiers.is_empty() =>
            {
                let params = MonitorEnableParams::new(std::mem::take(validation));
                match self.link.request::<MonitorEnable>(&params).await {
                    Ok(saved) if saved.cleanup_pending => Step::Done(
                        "Monitoring enabled. Check the credential store for incomplete cleanup."
                            .into(),
                    ),
                    Ok(_) => Step::Done("Quota monitoring enabled. Use /limits to refresh.".into()),
                    Err(error) if error.error_code() == Some(ErrorCode::ConfigConflict) => {
                        Step::Retry(CHANGED.into())
                    }
                    Err(_) => {
                        let association = match inspect(&self.link, &self.base).await {
                            Ok(state) => view::association(state),
                            Err(_) => "Current status unknown.",
                        };
                        Step::Retry(format!("Save unconfirmed. {association} Check cliproxyapi-monitor.pending and the credential store before retrying."))
                    }
                }
            }
            _ => return,
        };
        self.fully_visible = false;
    }

    async fn restart(&mut self) -> Step {
        match inspect(&self.link, &self.base).await {
            Ok(state) => {
                self.state = state;
                Step::Offer
            }
            Err(message) => Step::Done(message.into()),
        }
    }
}

fn validation(result: Result<MonitorValidateResponse, ClientError>, destination: String) -> Step {
    match result {
        Ok(MonitorValidateResponse::Ready {
            validation,
            eligible,
            skipped,
        }) if eligible > 0 && !validation.is_empty() => Step::Review {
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
