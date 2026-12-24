//! Opening a session or a run that a row of the sessions list, `/jobs`, the
//! agent rail or `/attach` names, beside any turn: a subagent run opens
//! read-only in place, and a session is followed (`daemon_switch.rs`).

use rho_protocol::SessionId;

use super::{agent_rail::ChildTarget, daemon_launch::DaemonTarget, App, DefaultTerminal, Entry};
use crate::session::{Session, SessionTarget};

impl App {
    /// Opens `child`, saying why when it cannot.
    pub(super) async fn attach_child(
        &mut self,
        child: ChildTarget,
        terminal: &mut DefaultTerminal,
    ) {
        match child {
            ChildTarget::Run(run) => self.activate_subagent_row(&run),
            ChildTarget::Session(session) => self.open_session(session, terminal).await,
        }
    }

    /// Follows `session`, saved or not, from any workspace, idle or during a
    /// turn. Says why when it cannot, and then stays where it was.
    pub(super) async fn open_session(
        &mut self,
        session: SessionId,
        terminal: &mut DefaultTerminal,
    ) {
        // This TUI would quit it as one kept in memory, cancelling its turn.
        if let Err(error) = self.ensure_resume_saves() {
            self.insert_entry(&Entry::Notice(error.to_string()));
            return;
        }
        // A saved session opens as `/resume` does, with its checks, but
        // from any workspace. One the daemon has open and has not saved
        // yet, as a session just started, has no file to find: it is
        // followed by its id.
        let opened = match Session::workspace_of(session.as_str()) {
            Ok(Some(workspace)) => {
                let target = SessionTarget::new(session.as_str(), workspace);
                self.resume_daemon_target(target, terminal).await
            }
            Ok(None) => self.follow_unsaved_session(session, terminal).await,
            // The store could not say, so no check below would hold.
            Err(error) => Err(error),
        };
        if let Err(error) = opened {
            self.set_status(format!("could not attach session: {error:#}"));
        }
    }

    /// Follows `session`, which the daemon has loaded and has not saved. A
    /// launch that named an agent follows only that agent's sessions, and
    /// an unsaved session's agent is recorded nowhere this TUI reads, so
    /// such a launch refuses it until it saves.
    async fn follow_unsaved_session(
        &mut self,
        session: SessionId,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.info.session.resume_launch.definition.is_none(),
            "the session has saved nothing yet, so its agent cannot be checked against --agent; \
             attach once its first turn saves"
        );
        let short = super::session_picker::short_session_id(session.as_str());
        self.switch_daemon_session(
            DaemonTarget::Resume(session),
            &format!("attached session {short}"),
            terminal,
        )
        .await
    }
}
