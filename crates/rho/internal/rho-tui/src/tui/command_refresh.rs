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

use super::{
    daemon_session::RefreshedCommands, during_turn::Delivery, App, ComposerMode, DefaultTerminal,
    Entry,
};

/// The reads of the session's commands, and the submit that waits on one.
#[derive(Debug, Default)]
pub(super) struct CommandRefresh {
    /// The one read in flight.
    pending: Option<Read>,
    /// Whether another read follows the one in flight, which started
    /// before the submit that waits on the list did.
    again: bool,
    /// How many times the session's options were shown, so a read's answer
    /// does not replace options shown after it started.
    options_shown: u64,
    /// Whether the composer's command asked for a read already; cleared once
    /// the composer holds no command.
    palette_asked: bool,
    /// The composer text, pastes in full, whose submit waits on the read.
    waiting: Option<String>,
    /// What sent it, when a turn ran.
    delivery: Delivery,
    /// The composer text submitted again once the list was read, whose
    /// command the list still lacking is refused.
    refreshed: Option<String>,
    /// Whether the daemon predates the read, so none is sent again.
    unsupported: bool,
}

/// A read in flight, and the options it may replace.
#[derive(Debug)]
struct Read {
    answer: JoinHandle<RefreshedCommands>,
    options_shown: u64,
}

impl CommandRefresh {
    pub(super) fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Has the submit that waits, if it is a message after all, go as
    /// `delivery`.
    pub(super) fn resubmit_as(&mut self, delivery: Delivery) {
        self.delivery = delivery;
    }

    /// Notes that the session's options were shown.
    pub(super) fn options_shown(&mut self) {
        self.options_shown += 1;
    }
}

impl App {
    /// Whether a submit of `/name`, which the session's list lacks, waits
    /// for the list to be read again: once for the composer's text. The
    /// composer keeps the text meanwhile, and the status says what it waits
    /// for.
    pub(super) fn wait_for_command(&mut self, name: &str) -> bool {
        let text = self.expanded_input();
        let refresh = &mut self.command_refresh;
        if refresh.unsupported || refresh.refreshed.as_ref() == Some(&text) {
            return false;
        }
        if refresh.waiting.as_ref() != Some(&text) {
            refresh.waiting = Some(text);
            // A read in flight may predate the file, so another follows it.
            if refresh.pending.is_some() {
                refresh.again = true;
            } else {
                self.start_command_refresh();
            }
        }
        self.set_status(format!("looking for /{name} in the session's commands"));
        true
    }

    /// Forgets the reads of the session left behind.
    pub(super) fn reset_command_refresh(&mut self) {
        if let Some(read) = self.command_refresh.pending.take() {
            read.answer.abort();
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
            if self.command_refresh.pending.is_none() && !self.command_refresh.unsupported {
                self.start_command_refresh();
            }
        }
        let Some(read) = self
            .command_refresh
            .pending
            .take_if(|read| read.answer.is_finished())
        else {
            return Ok(false);
        };
        let answer = read.answer.await.unwrap_or_else(|error| {
            RefreshedCommands::Failed(format!("the read stopped: {error}"))
        });
        let error = match answer {
            RefreshedCommands::Listed(commands) => {
                if !self.list_commands(commands, read.options_shown) {
                    // Options shown since may predate the files, so a
                    // waiting submit reads them again.
                    if self.command_refresh.waiting.is_some() {
                        self.start_command_refresh();
                    }
                    return Ok(true);
                }
                None
            }
            RefreshedCommands::Unsupported => {
                self.command_refresh.unsupported = true;
                self.command_refresh.again = false;
                None
            }
            RefreshedCommands::Failed(error) => {
                self.command_refresh.again = false;
                Some(error)
            }
        };
        if std::mem::take(&mut self.command_refresh.again) {
            self.start_command_refresh();
            return Ok(true);
        }
        let delivery = std::mem::take(&mut self.command_refresh.delivery);
        let Some(waiting) = self.command_refresh.waiting.take() else {
            if let Some(error) = error {
                tracing::warn!(target: "rho_coding_agent::tui::command_refresh", %error, "could not refresh the session's commands");
            }
            return Ok(true);
        };
        if let Some(error) = error {
            let notice = format!("could not refresh the session's commands: {error}");
            self.insert_entry(&Entry::Error(notice.clone()));
            self.set_status(notice);
            return Ok(true);
        }
        self.set_status_quiet("");
        // The person changed the composer since, so it sends nothing.
        if self.expanded_input() != waiting {
            return Ok(true);
        }
        self.command_refresh.refreshed = Some(waiting);
        let submitted = if self.daemon_turn_runs() {
            self.submit_during_turn(delivery, terminal).await
        } else {
            self.submit(terminal).await
        };
        self.command_refresh.refreshed = None;
        submitted.map(|()| true)
    }

    fn start_command_refresh(&mut self) {
        let answer = tokio::spawn(self.info.session.daemon.refresh_commands());
        self.command_refresh.pending = Some(Read {
            answer,
            options_shown: self.command_refresh.options_shown,
        });
    }

    /// Lists `commands`, read as the options shown for the `options_shown`th
    /// time were, as the session's. Options shown since stand unless they
    /// list the same; returns whether the session lists `commands`.
    fn list_commands(&mut self, commands: Vec<SessionCommand>, options_shown: u64) -> bool {
        if options_shown != self.command_refresh.options_shown {
            return self
                .daemon_options
                .as_ref()
                .is_some_and(|options| options.commands == commands);
        }
        self.info.session.daemon.commands_refreshed(&commands);
        if let Some(options) = &mut self.daemon_options {
            options.commands = commands;
        }
        true
    }
}
