//! `/add-dir [path]` adds a directory to the session's workspace scope, and
//! `/remove-dir <path>` takes one out again.

use std::path::Path;

use super::{App, CommandInvocation, Entry};

impl App {
    pub(super) fn execute_add_dir_command(
        &mut self,
        invocation: &CommandInvocation,
    ) -> anyhow::Result<()> {
        let raw = invocation.args.trim();
        if raw.is_empty() {
            self.list_added_dirs("/add-dir <path>");
            return Ok(());
        }
        let dir = match rho_sessions::added_dirs::resolve(
            Path::new(raw),
            &self.info.runtime.cwd,
            rho_other_agents::paths::home_dir().as_deref(),
        ) {
            Ok(dir) => dir,
            Err(error) => {
                self.insert_entry(&Entry::Error(format!("could not add directory: {error}")));
                return Ok(());
            }
        };
        // The daemon's notice says it was added; a refusal says why not.
        self.configure_daemon(rho_protocol::SessionChange::AddDirectory { path: dir })
    }

    pub(super) fn execute_remove_dir_command(
        &mut self,
        invocation: &CommandInvocation,
    ) -> anyhow::Result<()> {
        let raw = invocation.args.trim();
        if raw.is_empty() {
            self.list_added_dirs("/remove-dir <path>");
            return Ok(());
        }
        // Only made absolute: one gone from the disk can be removed too.
        let dir = match rho_sessions::added_dirs::expand(
            Path::new(raw),
            &self.info.runtime.cwd,
            rho_other_agents::paths::home_dir().as_deref(),
        ) {
            Ok(dir) => dir,
            Err(error) => {
                self.insert_entry(&Entry::Error(format!(
                    "could not remove directory: {error}"
                )));
                return Ok(());
            }
        };
        self.configure_daemon(rho_protocol::SessionChange::RemoveDirectory { path: dir })
    }

    /// Lists the added directories, which the session's options keep
    /// current, and how the command that asked is used.
    fn list_added_dirs(&mut self, usage: &str) {
        let dirs = self.info.runtime.added_dirs.as_slice();
        let listing = if dirs.is_empty() {
            "none".to_string()
        } else {
            dirs.iter()
                .map(|dir| rho_other_agents::paths::display(dir))
                .collect::<Vec<_>>()
                .join(", ")
        };
        self.insert_entry(&Entry::Notice(format!(
            "added directories: {listing}. usage: {usage}"
        )));
    }
}
