use crate::tui::DefaultTerminal;

use super::{sessions_view::Scope, App, CommandInvocation, ComposerMode, Entry, Session};
use crate::session::SessionListing;

impl App {
    /// The id the followed session is saved under, once it is.
    pub(super) fn current_session_id(&self) -> Option<String> {
        self.info.session.daemon.saved_id().map(str::to_owned)
    }

    /// `/resume`: the list of this folder's sessions, or the session an id
    /// names, in any folder.
    pub(super) async fn execute_resume_command(
        &mut self,
        invocation: CommandInvocation,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let id = invocation.args.trim();
        if id.is_empty() {
            self.open_folder_sessions();
            return Ok(());
        }
        if let Err(error) = self.ensure_resume_saves() {
            self.insert_entry(&Entry::Notice(error.to_string()));
            return Ok(());
        }
        // The daemon reopens the session, as the agent it was saved as, and
        // says on its next turn when its model or prompt changed.
        if let Err(error) = self.resume_daemon_session(id, terminal).await {
            self.input_ui.set_composer(ComposerMode::Input);
            self.insert_entry(&Entry::Error(format!(
                "could not resume session: {error:#}"
            )));
            self.set_status("resume failed");
        }
        Ok(())
    }

    /// Checked before the daemon opens a saved session: this TUI would quit
    /// it as one kept in memory, cancelling its turn.
    pub(super) fn ensure_resume_saves(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.info.session.no_save,
            "resume unavailable with --no-save; start Rho without it to resume"
        );
        Ok(())
    }

    /// Opens the list of the sessions of this TUI's folder.
    fn open_folder_sessions(&mut self) {
        self.open_sessions_view(Scope::folder(&self.info.runtime.cwd));
    }

    /// `rho --resume` without an id: the list of this folder's sessions,
    /// when any was saved in it.
    pub(super) fn open_sessions_at_start(&mut self) {
        match Session::list(&self.info.runtime.cwd, SessionListing::PersonFacing) {
            Ok(sessions) if sessions.iter().any(|session| session.has_messages()) => {
                self.open_folder_sessions();
            }
            Ok(_) => self.set_status("no saved sessions in this folder; /sessions lists all"),
            Err(error) => {
                self.insert_entry(&Entry::Error(format!("could not list sessions: {error}")));
            }
        }
    }
}
