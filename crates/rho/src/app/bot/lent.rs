//! Folders of this machine that the bot of a linked one reads for its
//! channels. What the link lets that machine do is checked before
//! (`daemon_host::mesh::linked_bot`); which folder a person allowed which
//! channel only that machine knows. Nothing here answers with a path outside
//! the folder or an error's own words.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use rho_protocol::{BotLinkedReadParams, BotLinkedReadResponse as Answer, BotReadTool};
use rho_sdk::{tool::ToolErrorKind, ScopedWorkspacePolicy, ToolHost, ToolHostCall, Workspace};
use rho_tools::{CodingToolKind, CodingToolOptions, FileLimit};
use serde_json::{Map, Value};

use super::{
    folders,
    service::Bots,
    session::{changed, shares},
    there::PATIENCE,
};
use crate::{
    app::machines_cli::shown_folder, caller_context::Workspaces, paths::canonicalize,
    paths::is_plain_absolute,
};
use rho_other_agents::paths::home_dir;

/// How long a read may take here, a folder on a dead share included. The
/// machine that asks would take one that takes longer than it waits for gone.
const LONGEST_READ: Duration = PATIENCE.saturating_sub(Duration::from_secs(2));

/// A folder the bot of a linked machine may use.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Lent {
    /// Every link on the way resolved.
    pub(crate) path: PathBuf,
    /// The same from `~`, for its person.
    pub(crate) shown: String,
    pub(crate) lead: Option<String>,
}

/// Why it may not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotLent {
    OutsideLink,
    NotReadable,
}

/// The folder it reads in.
struct Limit(PathBuf);

impl FileLimit for Limit {
    fn allows(&self, path: &Path) -> bool {
        shares(&self.0, path)
    }

    fn note(&self, path: &Path) -> Option<String> {
        changed(path)
    }
}

impl Bots {
    /// `asked`, absolute or from `~`, if a linked machine that `link` lets
    /// work in these folders may have its bot read it. It says no more of a
    /// path outside them than that it is.
    pub(crate) fn lend(&self, asked: &Path, link: &Workspaces) -> Result<Lent, NotLent> {
        let home = home_dir();
        let path = match (asked.strip_prefix("~"), &home) {
            (Ok(rest), Some(home)) => home.join(rest),
            _ => asked.to_path_buf(),
        };
        if !is_plain_absolute(&path) {
            return Err(NotLent::NotReadable);
        }
        match canonicalize(&path) {
            Ok(real) if link.allows(&real) => {}
            Err(_) if link.allows(&path) => return Err(NotLent::NotReadable),
            Ok(_) | Err(_) => return Err(NotLent::OutsideLink),
        }
        let path = folders::readable(&path, &self.0.rho_home).map_err(|_| NotLent::NotReadable)?;
        Ok(Lent {
            shown: shown_folder(&path, home.as_deref()),
            lead: self.lead_of(&path),
            path,
        })
    }

    /// Runs the tool `params` names, for a linked machine that `link` lets
    /// work in these folders. Answers with at most `max_bytes` of text.
    pub(crate) async fn read_lent(
        &self,
        params: BotLinkedReadParams,
        link: Workspaces,
        max_bytes: usize,
    ) -> Answer {
        let read = self.read_checked(params, link, max_bytes);
        tokio::time::timeout(LONGEST_READ, read)
            .await
            .unwrap_or(Answer::TooSlow)
    }

    async fn read_checked(
        &self,
        params: BotLinkedReadParams,
        link: Workspaces,
        max_bytes: usize,
    ) -> Answer {
        let BotLinkedReadParams {
            folder,
            path,
            tool,
            arguments,
            max_bytes: asked_bytes,
            ..
        } = params;
        let bots = self.clone();
        let lent = tokio::task::spawn_blocking(move || {
            // Still what a person allowed, and not led elsewhere since.
            let lent = bots.lend(&folder, &link).ok()?;
            (lent.path == folder).then_some(folder)
        });
        let Ok(Some(folder)) = lent.await else {
            return Answer::NotAllowed;
        };
        if arguments.contains_key("path") {
            return Answer::BadArguments;
        }
        if !path.as_deref().is_none_or(stays_inside)
            || !patterns(tool, &arguments).all(stays_inside)
        {
            return Answer::Nothing;
        }
        let max_bytes =
            usize::try_from(asked_bytes).map_or(max_bytes, |asked| asked.min(max_bytes));
        run(&folder, path.as_deref(), tool, arguments, max_bytes).await
    }
}

async fn run(
    folder: &Path,
    path: Option<&str>,
    tool: BotReadTool,
    mut arguments: Map<String, Value>,
    max_bytes: usize,
) -> Answer {
    let kind = match tool {
        BotReadTool::ReadFile => CodingToolKind::ReadFile,
        BotReadTool::Grep => CodingToolKind::Grep,
        BotReadTool::Glob => CodingToolKind::Glob,
        _ => return Answer::BadArguments,
    };
    let options = CodingToolOptions::new()
        .max_output_bytes(max_bytes)
        .file_limit(Arc::new(Limit(folder.to_path_buf())));
    let tool = rho_tools::coding_tool(kind, options);
    let path = path.unwrap_or(".");
    arguments.insert("path".to_owned(), path.into());
    let name = tool.spec().name;
    let host = Workspace::new(folder).map(|folder| {
        ToolHost::builder()
            .tool_shared(tool)
            .workspace(folder.without_network_paths())
            .workspace_policy(ScopedWorkspacePolicy::new().allow_read_paths())
            .build()
    });
    let Ok(Ok(host)) = host else {
        return Answer::NotAllowed;
    };
    match host.invoke(ToolHostCall::new(name, arguments.into())).await {
        Ok(output) => {
            let mut content = output.content().to_owned();
            if !output.images().is_empty() {
                content += "\n(You can't see pictures of a linked machine.)";
            }
            Answer::Read { content }
        }
        Err(rho_sdk::Error::Tool(error)) if error.kind() == ToolErrorKind::InvalidArguments => {
            Answer::BadArguments
        }
        Err(_) => {
            // It is there, so what went wrong is what was asked of it, such
            // as a pattern that is none.
            let (folder, path) = (folder.to_path_buf(), folder.join(path));
            let is_there = tokio::task::spawn_blocking(move || {
                std::fs::canonicalize(path).is_ok_and(|path| shares(&folder, &path))
            });
            match is_there.await {
                Ok(true) => Answer::BadArguments,
                Ok(false) | Err(_) => Answer::Nothing,
            }
        }
    }
}

/// The arguments of `tool` that match file names.
fn patterns(tool: BotReadTool, arguments: &Map<String, Value>) -> impl Iterator<Item = &str> {
    let name = match tool {
        BotReadTool::Glob => Some("pattern"),
        BotReadTool::Grep => Some("glob"),
        _ => None,
    };
    let pattern = name.and_then(|name| arguments.get(name)?.as_str());
    pattern.into_iter()
}

/// Whether `path`, or a pattern of paths, goes down only from the folder it
/// is in. By how it is written, on either kind of system.
pub(super) fn stays_inside(path: &str) -> bool {
    let is_drive = path.as_bytes().get(1) == Some(&b':');
    let mut parts = path.split(['/', '\\', '{', ',', '}']);
    !path.starts_with(['/', '\\']) && !is_drive && parts.all(|part| part != "..")
}

#[cfg(test)]
#[path = "lent_tests.rs"]
mod tests;
