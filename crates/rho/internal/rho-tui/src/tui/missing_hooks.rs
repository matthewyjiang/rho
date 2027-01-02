//! The hooks the session runs without because a hooks file is wrong. Each is
//! said once in the transcript, and the message box's top rule counts them
//! for as long as they are missing.
//!
//! The answer to an attach names them, and the session's hooks report once no
//! turn runs. Before the first prompt opens a session, the hooks files say
//! what it would miss.

use crate::tui::daemon_failure::ask_on;
use rho_protocol::{
    methods::{HooksList, SessionInspect},
    ClientEnvironment, HooksFileStatus, HooksListParams, SessionInspectParams, SessionReport,
};

use super::{
    daemon_requests::{on_attachment, on_connection, Target},
    divider::DividerCaption,
    theme::Theme,
    App, Entry,
};
use rho_daemon_link::daemon_client::Daemon;
use rho_sessions::hooks::{HookReport, MissingHookView};

const SEE: &str = "/hooks";

/// Whose missing hooks to read.
#[derive(Debug, PartialEq)]
pub(super) enum MissingHooksOf {
    /// The session, which is open.
    Session,
    /// The session its first prompt would open, by its hooks files.
    Draft(HooksListParams),
}

impl MissingHooksOf {
    /// `None` when the daemon does not say, as during a turn, whose end reads
    /// them again.
    pub(super) async fn read(
        self,
        target: &mut tokio::sync::watch::Receiver<Target>,
        daemon: &Daemon,
    ) -> Option<Vec<MissingHookView>> {
        match self {
            Self::Session => {
                let (_, answer) = on_attachment(target, |link, session| async move {
                    ask_on::<SessionInspect>(
                        &link,
                        &SessionInspectParams {
                            session,
                            report: SessionReport::Hooks,
                        },
                    )
                    .await
                })
                .await?;
                let report: HookReport = serde_json::from_value(answer.ok()?.report).ok()?;
                Some(report.missing)
            }
            Self::Draft(params) => {
                let answer = on_connection(target, daemon, |link| {
                    let params = params.clone();
                    async move { ask_on::<HooksList>(&link, &params).await }
                })
                .await?;
                let files = answer.ok()?.files;
                Some(files.into_iter().flat_map(missing_in).collect())
            }
        }
    }
}

/// What a session would run without from `file`.
fn missing_in(file: rho_protocol::HooksFile) -> Vec<MissingHookView> {
    match file.status {
        _ if !file.scope.loads() => Vec::new(),
        HooksFileStatus::Invalid { error } => vec![MissingHookView {
            path: rho_other_agents::paths::display(&file.path),
            error,
            may_block: true,
        }],
        _ => file.missing.iter().map(MissingHookView::from).collect(),
    }
}

impl App {
    /// Reads which hooks the session misses, or would once it opens.
    pub(super) fn read_missing_hooks(&self) {
        let daemon = &self.info.session.daemon;
        let of = match daemon.is_draft() {
            true => MissingHooksOf::Draft(HooksListParams::new(
                Some(daemon.workspace().to_path_buf()),
                ClientEnvironment::of_this_process(),
            )),
            false => MissingHooksOf::Session,
        };
        daemon.read_missing_hooks(of);
    }

    /// Shows that the session runs without `missing`, each once.
    pub(super) fn show_missing_hooks(&mut self, missing: Vec<MissingHookView>) {
        let shown = std::mem::replace(&mut self.missing_hooks, missing.clone());
        for hook in missing.iter().filter(|hook| !shown.contains(hook)) {
            self.insert_entry(&Entry::Error(hook.warning()));
        }
    }

    /// The count of them for the message box's top rule; `None` without any,
    /// or while a request is open, whose own keys that rule then carries.
    pub(super) fn missing_hooks_caption(&self) -> Option<DividerCaption> {
        if self.missing_hooks.is_empty() || self.input_ui.request_or_composer().is_request() {
            return None;
        }
        let label = match self.missing_hooks.len() {
            1 => "hook missing".to_owned(),
            count => format!("{count} hooks missing"),
        };
        let style = match self.missing_hooks.iter().any(|hook| hook.may_block) {
            true => Theme::error(),
            false => Theme::warning(),
        };
        DividerCaption::new([format!("{label} · {SEE}"), label], style)
    }
}
