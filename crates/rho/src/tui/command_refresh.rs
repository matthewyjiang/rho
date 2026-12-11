//! Keeping the session's command list as current as its files: a prompt
//! template, skill, workflow or agent definition written while Rho runs is
//! offered and runs without a restart.
//!
//! The list is read again (`DaemonSession::refresh_commands`) when the
//! composer begins a command, so the palette offers what the files hold,
//! and when a submit names a command the list lacks. That submit waits for
//! the answer with the composer as typed, then goes again: the command runs
//! once listed, and is refused as unavailable when the files still lack it.
//! A read that fails says why. Each read is a request with an answer, so
//! nothing here keeps a clock.

use rho_protocol::SessionCommand;
use tokio::task::JoinHandle;

use super::{daemon_session::RefreshedCommands, App, ComposerMode, DefaultTerminal, Entry};

/// The reads of the session's commands, and the submit that waits on one.
#[derive(Debug, Default)]
pub(super) struct CommandRefresh {
    /// The one read in flight.
    pending: Option<JoinHandle<RefreshedCommands>>,
    /// Whether another read follows the one in flight, which started
    /// before the submit that waits on the list did.
    again: bool,
    /// Whether the composer's command asked for a read already; cleared once
    /// the composer holds no command.
    palette_asked: bool,
    /// The composer text whose submit waits on the read.
    waiting: Option<String>,
    /// The composer text submitted again once the list was read, whose
    /// command the list still lacking is refused.
    refreshed: Option<String>,
}

impl CommandRefresh {
    pub(super) fn is_pending(&self) -> bool {
        self.pending.is_some()
    }
}

impl App {
    /// Whether a submit of `/name`, which the session's list lacks, waits
    /// for the list to be read again: once for the composer's text. The
    /// composer keeps the text meanwhile, and the status says what it waits
    /// for.
    pub(super) fn wait_for_command(&mut self, name: &str) -> bool {
        let text = self.input_ui.text().to_owned();
        let refresh = &mut self.command_refresh;
        if refresh.refreshed.as_ref() == Some(&text) {
            return false;
        }
        if refresh.waiting.as_ref() != Some(&text) {
            refresh.again = refresh.pending.is_some();
            refresh.waiting = Some(text);
            self.start_command_refresh();
        }
        self.set_status(format!("looking for /{name} in the session's commands"));
        true
    }

    /// Forgets the reads of the session left behind.
    pub(super) fn reset_command_refresh(&mut self) {
        if let Some(pending) = self.command_refresh.pending.take() {
            pending.abort();
        }
        self.command_refresh = CommandRefresh::default();
    }

    /// Collects a finished read, submits again what waited on it, and
    /// starts the read a command the composer began calls for. Returns
    /// whether the screen must redraw.
    pub(super) async fn poll_command_refresh(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        let begins_command = matches!(self.input_ui.composer(), ComposerMode::Input)
            && self.input_ui.text().starts_with('/');
        if !begins_command {
            self.command_refresh.palette_asked = false;
        } else if !self.command_refresh.palette_asked {
            self.command_refresh.palette_asked = true;
            if self.command_refresh.pending.is_none() {
                self.start_command_refresh();
            }
        }
        let Some(pending) = self
            .command_refresh
            .pending
            .take_if(|pending| pending.is_finished())
        else {
            return Ok(false);
        };
        let answer = pending
            .await
            .unwrap_or_else(|error| Err(format!("the read stopped: {error}")));
        if let Ok(commands) = &answer {
            self.list_commands(commands.clone());
        }
        if std::mem::take(&mut self.command_refresh.again) && answer.is_ok() {
            self.start_command_refresh();
            return Ok(true);
        }
        let Some(waiting) = self.command_refresh.waiting.take() else {
            if let Err(error) = answer {
                tracing::warn!(%error, "could not refresh the session's commands");
            }
            return Ok(true);
        };
        if let Err(error) = answer {
            let notice = format!("could not refresh the session's commands: {error}");
            self.insert_entry(&Entry::Error(notice.clone()));
            self.set_status(notice);
            return Ok(true);
        }
        // The person changed the composer since, so it sends nothing.
        if self.input_ui.text() != waiting {
            self.set_status_quiet("");
            return Ok(true);
        }
        self.set_status_quiet("");
        self.command_refresh.refreshed = Some(waiting);
        // A command the session lists is queued during a turn, never sent
        // as a steer.
        let submitted = if self.daemon_turn_runs() {
            self.submit_during_turn(terminal).await
        } else {
            self.submit(terminal).await
        };
        self.command_refresh.refreshed = None;
        submitted.map(|()| true)
    }

    fn start_command_refresh(&mut self) {
        let read = self.info.session.daemon.refresh_commands();
        self.command_refresh.pending = Some(tokio::spawn(read));
    }

    /// Lists `commands` as the session's, as read again from their files.
    fn list_commands(&mut self, commands: Vec<SessionCommand>) {
        if let Some(options) = &mut self.daemon_options {
            options.commands.clone_from(&commands);
        }
        self.info.session.daemon.commands_refreshed(commands);
    }
}
