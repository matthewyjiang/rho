#[cfg(test)]
use rho_sessions::title::sanitize_title;

use super::App;

#[cfg(test)]
pub(super) fn sanitize_session_title(title: &str) -> Option<String> {
    sanitize_title(title)
}

impl App {
    /// Title of the current session, as the daemon last reported it.
    pub(super) fn session_title(&self) -> Option<String> {
        self.daemon_title.clone()
    }

    /// What names the session outside this terminal: its title, or before it
    /// has one, the folder it works in.
    pub(super) fn session_name(&self) -> String {
        self.session_title()
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| rho_other_agents::paths::dir_name(&self.info.runtime.cwd))
    }
}
