//! `/remember [global] <text>` writes a standing instruction without a model turn.

use super::{statusline::path::compact_cwd, App, CommandInvocation, Entry};

const USAGE: &str = "usage: /remember [global] <text>";

impl App {
    pub(super) fn execute_remember_command(
        &mut self,
        invocation: &CommandInvocation,
    ) -> anyhow::Result<()> {
        let args = invocation.args.trim();
        let mut parts = args.splitn(2, char::is_whitespace);
        let global = parts.next().is_some_and(|part| part == "global");
        let text = if global {
            parts.next().unwrap_or_default().trim()
        } else {
            args
        };
        // Collapsed pastes are expanded before dispatch. Keep memories to one
        // line, just like the slash command parser, rather than writing a marker.
        if text.is_empty() || text.contains(['\n', '\r']) {
            self.set_status(USAGE);
            return Ok(());
        }

        let path = if global {
            let Some(home) = rho_other_agents::paths::home_dir() else {
                self.insert_entry(&Entry::Error(
                    "could not remember instruction: home directory unavailable".into(),
                ));
                self.set_status("remember failed");
                return Ok(());
            };
            rho_sessions::paths::user_agents_md(&home)
        } else {
            // This is the first project AGENTS.md loaded by prompt discovery:
            // Git root when present, otherwise the current working directory.
            // One written where another folder's applies would never be read.
            let Some(root) = rho_sessions::workspace::known_project_root(&self.info.runtime.cwd)
            else {
                self.insert_entry(&Entry::Error(
                    "could not remember instruction: these are worktrees of another folder, whose AGENTS.md applies here; add it there".into(),
                ));
                self.set_status("remember failed");
                return Ok(());
            };
            root.join("AGENTS.md")
        };
        let display_path = compact_cwd(&path);
        let saved = rho_other_agents::paths::rho_dir().and_then(|rho_dir| {
            rho_sessions::prompt::agents_md::append_instruction(
                &path,
                &rho_other_agents::paths::state_path(&rho_dir, "locks"),
                text,
            )
        });
        if let Err(error) = saved {
            self.insert_entry(&Entry::Error(format!(
                "could not remember instruction in {display_path}: {error}"
            )));
            self.set_status("remember failed");
            return Ok(());
        }

        let display = format!("remembered in {display_path}");
        let context = format!(
            "The user added this standing instruction to {}. Apply it in this session:\n- {text}",
            rho_sessions::paths::prompt_data(&path),
        );
        self.insert_entry(&Entry::Notice(display.clone()));
        // The daemon adds it to the session between turns and reports a
        // refusal itself.
        self.configure_daemon(rho_protocol::SessionChange::Context {
            text: context,
            display,
        })?;
        self.set_status("instruction remembered");
        Ok(())
    }
}
