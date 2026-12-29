//! Shared take-terminal-session login for external CLIs.
//!
//! Policy (program, args, copy, confirm-vs-direct) stays on
//! [`ExternalLoginSpec`]. This module owns suspend/spawn/restore and the
//! child-result × auth-probe state machine.

use std::future::Future;
use std::pin::Pin;

use crate::tui::DefaultTerminal;
use anyhow::Context;

use rho_other_agents::cli_runtime::CliExecutable;

#[cfg(unix)]
use super::external_editor;
use super::{
    background_tasks::{SessionOutput, TaskId},
    setup_screen::NoticeTone,
    App, Entry,
};

pub(super) type QueryFuture<S, E> = Pin<Box<dyn Future<Output = Result<S, E>> + Send>>;

/// The CLI an external login signs in to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExternalLogin {
    ClaudeCode,
    Antigravity,
    Devin,
    Kiro,
}

/// Ask before the first handoff, or hand the terminal over immediately.
#[derive(Clone, Copy)]
pub(super) enum LoginConfirm<S, E> {
    /// Query first; confirm before handing off (Claude Code).
    Prompt {
        prompt_unsigned: fn(&mut App),
        prompt_signed_in: fn(&mut App, S),
        failed_status: &'static str,
        cannot_start: fn(&E) -> bool,
    },
    /// Hand off immediately (Antigravity).
    Direct,
}

/// How a completed login is recorded in the transcript.
#[derive(Clone, Copy)]
pub(super) enum CompleteAnnouncement {
    /// Status bar only (Claude already inserted a handoff notice).
    StatusOnly,
    /// Transcript notice plus status bar (Antigravity).
    NoticeAndStatus,
}

/// Copy and status-line prefix for one external login.
pub(super) struct LoginAuthCopy<S, E> {
    pub status_line_prefix: &'static str,
    pub signed_in_notice: fn(&S) -> String,
    pub incomplete_signed_out: fn(&S) -> String,
    pub incomplete_query_error: fn(&E) -> String,
    pub failed: fn(&anyhow::Error) -> String,
    pub child_failed_but_signed_in: fn(&anyhow::Error, &S) -> String,
}

/// Feature policy for one external CLI login.
pub(super) struct ExternalLoginSpec<S, E> {
    pub login: ExternalLogin,
    pub command_label: &'static str,
    pub resolve: fn() -> Result<CliExecutable, E>,
    pub login_args: &'static [&'static str],
    pub query: fn() -> QueryFuture<S, E>,
    pub is_signed_in: fn(&S) -> bool,
    pub copy: LoginAuthCopy<S, E>,
    pub confirm: LoginConfirm<S, E>,
    pub handoff_notice: String,
    pub handoff_status: String,
    pub complete_announcement: CompleteAnnouncement,
}

/// Post-login status outcome recorded in the transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum LoginAuthOutcome {
    Complete { notice: String },
    Incomplete { message: String },
    Failed { message: String },
}

/// A finished sign-in check and how to record it.
pub(super) struct CheckedLogin {
    outcome: LoginAuthOutcome,
    status_line_prefix: &'static str,
    announcement: CompleteAnnouncement,
}

impl App {
    pub(super) async fn start_external_login<S, E>(
        &mut self,
        terminal: &mut DefaultTerminal,
        spec: ExternalLoginSpec<S, E>,
    ) -> anyhow::Result<()>
    where
        S: 'static,
        E: std::error::Error + Send + Sync + 'static,
    {
        match spec.confirm {
            LoginConfirm::Direct => self.run_external_login(terminal, spec).await,
            LoginConfirm::Prompt {
                prompt_unsigned,
                prompt_signed_in,
                failed_status,
                cannot_start,
            } => match (spec.query)().await {
                Ok(status) if (spec.is_signed_in)(&status) => {
                    prompt_signed_in(self, status);
                    Ok(())
                }
                Ok(_) => {
                    prompt_unsigned(self);
                    Ok(())
                }
                Err(error) if cannot_start(&error) => {
                    prompt_unsigned(self);
                    Ok(())
                }
                Err(error) => {
                    self.fail_sign_in(failed_status, error.to_string());
                    Ok(())
                }
            },
        }
    }

    pub(super) async fn run_external_login<S, E>(
        &mut self,
        terminal: &mut DefaultTerminal,
        spec: ExternalLoginSpec<S, E>,
    ) -> anyhow::Result<()>
    where
        S: 'static,
        E: std::error::Error + Send + Sync + 'static,
    {
        self.insert_entry(&Entry::Notice(spec.handoff_notice.clone()));
        self.paint(terminal)?;

        let mut terminal_session = self
            .terminal_session
            .take()
            .context("terminal session is unavailable")?;
        let resolve = spec.resolve;
        let login_args = spec.login_args;
        let command_label = spec.command_label;
        let handoff_status = spec.handoff_status.clone();
        let suspended_run = terminal_session
            .run_suspended(terminal, &handoff_status, || async move {
                let executable = resolve().map_err(anyhow::Error::new)?;
                let mut command = executable
                    .try_command(login_args.iter().copied())
                    .map_err(anyhow::Error::new)?;
                command
                    .stdin(std::process::Stdio::inherit())
                    .stdout(std::process::Stdio::inherit())
                    .stderr(std::process::Stdio::inherit());
                #[cfg(unix)]
                let _signal_guard =
                    external_editor::unix_suspended_child_signals::SuspendedChildSignalGuard::install(
                        &mut command,
                    )
                    .with_context(|| {
                        format!("could not prepare {command_label} signal handling")
                    })?;
                let status = command.status().await.map_err(|source| {
                    anyhow::Error::from(source)
                        .context(format!("could not start {command_label}"))
                })?;
                if !status.success() {
                    return Err(anyhow::anyhow!("{command_label} exited with {status}"));
                }
                Ok(())
            })
            .await;
        self.terminal_session = Some(terminal_session);
        self.terminal_returned();
        self.ctrl_c_streak = 0;
        self.input_ui.clear_paste_burst();
        if let Err(resume_error) = suspended_run.resume_result {
            return Err(match suspended_run.operation_result {
                Ok(()) => resume_error,
                Err(operation_error) => resume_error
                    .context(format!("{command_label} also failed: {operation_error:#}")),
            });
        }

        // The check can take seconds, and input must work meanwhile.
        let status_line_prefix = spec.copy.status_line_prefix;
        let checking = format!("checking {status_line_prefix}");
        self.note_in_setup(NoticeTone::Info, checking.clone());
        self.set_status(checking);
        let task = TaskId::ExternalLoginCheck(spec.login);
        self.tasks.abort(|id| *id == task);
        self.tasks.spawn(
            task,
            async move {
                let status = (spec.query)().await;
                login_auth_outcome(
                    suspended_run.operation_result,
                    status,
                    spec.is_signed_in,
                    &spec.copy,
                )
            },
            move |result| {
                SessionOutput::ExternalLoginCheck(CheckedLogin {
                    outcome: result.unwrap_or_else(|error| LoginAuthOutcome::Failed {
                        message: format!("could not check {status_line_prefix}: {error}"),
                    }),
                    status_line_prefix,
                    announcement: spec.complete_announcement,
                })
                .into()
            },
        );
        Ok(())
    }

    /// Records a finished check in the transcript and the status bar.
    pub(super) fn apply_external_login_check(&mut self, checked: CheckedLogin) {
        let (message, suffix) = match checked.outcome {
            LoginAuthOutcome::Complete { notice } => {
                self.set_status(&notice);
                self.note_in_setup(NoticeTone::Info, notice.clone());
                if matches!(checked.announcement, CompleteAnnouncement::NoticeAndStatus) {
                    self.insert_entry(&Entry::Notice(notice));
                }
                return;
            }
            LoginAuthOutcome::Incomplete { message } => (message, "incomplete"),
            LoginAuthOutcome::Failed { message } => (message, "failed"),
        };
        self.fail_sign_in(format!("{} {suffix}", checked.status_line_prefix), message);
    }
}

/// Maps the login child's result and the sign-in status read after it.
fn login_auth_outcome<S, E>(
    child: anyhow::Result<()>,
    status: Result<S, E>,
    is_signed_in: fn(&S) -> bool,
    copy: &LoginAuthCopy<S, E>,
) -> LoginAuthOutcome {
    match (child, status) {
        (Ok(()), Ok(status)) if is_signed_in(&status) => LoginAuthOutcome::Complete {
            notice: (copy.signed_in_notice)(&status),
        },
        (Ok(()), Ok(status)) => LoginAuthOutcome::Incomplete {
            message: (copy.incomplete_signed_out)(&status),
        },
        (Ok(()), Err(error)) => LoginAuthOutcome::Incomplete {
            message: (copy.incomplete_query_error)(&error),
        },
        (Err(error), Ok(status)) if is_signed_in(&status) => LoginAuthOutcome::Complete {
            notice: (copy.child_failed_but_signed_in)(&error, &status),
        },
        (Err(error), Ok(_) | Err(_)) => LoginAuthOutcome::Failed {
            message: (copy.failed)(&error),
        },
    }
}

#[cfg(test)]
#[path = "external_login_tests.rs"]
mod tests;
