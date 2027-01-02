//! CLI handlers for `rho sessions list`, `export`, `rename`, `rm`, and `cleanup`.

use std::{
    collections::BTreeMap,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use rho_protocol::{
    methods::{Method, SessionDelete, SessionRename},
    DeleteWork, SessionDeleteParams, SessionId, SessionRenameParams,
};
use serde::Serialize;

use crate::cli::{ExportFormat, SessionsCommand};
use rho_daemon_link::daemon::ConnectAs;
use rho_daemon_link::daemon_connect::{self, Reach};
use rho_other_agents::presentation::format_updated_ago;
use rho_sessions::{
    presentation::label::short_id,
    session::{is_cross_project, DeleteOptions, Session, SessionSummary},
};
use rho_tui::{write_session_export, ExportWriteOptions};

pub(super) async fn run(command: &SessionsCommand) -> anyhow::Result<()> {
    let cwd = std::env::current_dir()?;
    match command {
        SessionsCommand::List {
            all_projects,
            search,
            limit,
            json,
        } => {
            let mut sessions = if *all_projects {
                Session::list_all()?
            } else {
                Session::list(&cwd)?
            };
            if let Some(query) = search.as_deref() {
                sessions.retain(|session| session_matches(session, query));
            }
            if let Some(limit) = *limit {
                sessions.truncate(limit.get());
            }
            print_session_list(&sessions, *all_projects, *json)?;
        }
        SessionsCommand::Export {
            id_prefix,
            output,
            format,
            force,
        } => export_one(&cwd, id_prefix, output.as_deref(), *format, *force)?,
        SessionsCommand::Rm { ids, force, yes } => delete_sessions(&cwd, ids, *force, *yes).await?,
        SessionsCommand::Cleanup { force, yes } => {
            cleanup_missing_workspaces(*force, *yes).await?;
        }
        SessionsCommand::Rename { id_prefix, title } => {
            rename_one(&cwd, id_prefix, &title.join(" ")).await?;
        }
    }
    Ok(())
}

fn export_one(
    cwd: &Path,
    id_prefix: &str,
    output: Option<&Path>,
    format: Option<ExportFormat>,
    force: bool,
) -> anyhow::Result<()> {
    let path_arg = output
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let path = write_session_export(
        cwd,
        id_prefix,
        &ExportWriteOptions {
            path_arg: &path_arg,
            format: format.map(Into::into),
            force,
        },
    )?;
    println!("exported session transcript to {}", path.display());
    Ok(())
}

#[derive(Serialize)]
struct SessionListDocument<'a> {
    sessions: Vec<SessionListItem<'a>>,
}

#[derive(Serialize)]
struct SessionListItem<'a> {
    id: &'a str,
    cwd: String,
    created_at: u64,
    updated_at: u64,
    message_count: u64,
    title: Option<&'a str>,
    first_user_message: Option<&'a str>,
    last_user_message: Option<&'a str>,
}

fn print_session_list(
    sessions: &[SessionSummary],
    all_projects: bool,
    json: bool,
) -> anyhow::Result<()> {
    if json {
        let document = SessionListDocument {
            sessions: sessions
                .iter()
                .map(|session| SessionListItem {
                    id: &session.id,
                    cwd: rho_other_agents::paths::display(&session.cwd),
                    created_at: session.created_at,
                    updated_at: session.updated_at,
                    message_count: session.message_count,
                    title: session.title.as_deref(),
                    first_user_message: session.first_user_message.as_deref(),
                    last_user_message: session.last_user_message.as_deref(),
                })
                .collect(),
        };
        println!("{}", serde_json::to_string_pretty(&document)?);
        return Ok(());
    }

    if sessions.is_empty() {
        if all_projects {
            println!("no saved sessions");
        } else {
            println!("no saved sessions for this workspace");
        }
        return Ok(());
    }

    let now = rho_other_agents::subagent::unix_now_secs();
    let id_width = sessions
        .iter()
        .map(|session| short_id(&session.id).len())
        .max()
        .unwrap_or(8)
        .max(8);
    let updated_width = sessions
        .iter()
        .map(|session| format_updated_ago(session.updated_at, now).len())
        .max()
        .unwrap_or(8)
        .max(8);

    for session in sessions {
        // `--json` keeps the messages as saved.
        let title = rho_sessions::title::session_name(session)
            .as_deref()
            .map(one_line)
            .unwrap_or_else(|| "(untitled)".into());
        let updated = format_updated_ago(session.updated_at, now);
        if all_projects {
            println!(
                "{:<id_width$}  {:<updated_width$}  {}  {}",
                short_id(&session.id),
                updated,
                rho_other_agents::paths::display(&session.cwd),
                title,
            );
        } else {
            println!(
                "{:<id_width$}  {:<updated_width$}  {title}",
                short_id(&session.id),
                updated,
            );
        }
    }
    Ok(())
}

/// Whether `query` is in `session`'s id, title, messages as saved or as
/// plain text, the list showing their first line that way, or workspace.
fn session_matches(session: &SessionSummary, query: &str) -> bool {
    let query = query.to_ascii_lowercase();
    let contains = |text: &str| text.to_ascii_lowercase().contains(&query);
    let message = |message: &Option<String>| {
        message.as_deref().is_some_and(|message| {
            contains(message)
                || rho_sessions::title::label(message).is_some_and(|plain| contains(&plain))
        })
    };
    if contains(&session.id)
        || session.title.as_deref().is_some_and(contains)
        || message(&session.first_user_message)
        || message(&session.last_user_message)
    {
        return true;
    }
    contains(&rho_other_agents::paths::display(&session.cwd))
}

/// Saves the title, with or without a daemon, then has one that runs save it
/// again, which tells its clients and names the session's job.
async fn rename_one(cwd: &Path, id_prefix: &str, title: &str) -> anyhow::Result<()> {
    let updated = Session::set_title(cwd, id_prefix, title)?;
    println!(
        "renamed session {} ({}) to {}",
        short_id(&updated.id),
        rho_other_agents::paths::display(&updated.cwd),
        one_line(&updated.title),
    );
    tell_daemon::<SessionRename>(&SessionRenameParams {
        session: SessionId::new(updated.id),
        title: updated.title,
    })
    .await;
    Ok(())
}

/// How long a command waits for a daemon that does not answer. Not a
/// measurement: one that runs answers in milliseconds, and nothing saved is
/// lost when it does not.
const TELL_DAEMON_TIMEOUT: Duration = Duration::from_secs(5);

/// Asks a daemon that runs for `M`, once the command did its own work on the
/// saved sessions. Best effort: that work stands whatever the daemon answers.
async fn tell_daemon<M: Method>(params: &M::Params) {
    let tell = async {
        let connection = daemon_connect::connect_with(Reach::Running, ConnectAs::Command).await;
        if let Ok(connection) = connection {
            let _ = connection.client.request::<M>(params).await;
        }
    };
    let _ = tokio::time::timeout(TELL_DAEMON_TIMEOUT, tell).await;
}

/// Has a daemon that runs forget the sessions just deleted now, also after
/// a failure, which may have deleted a session's children. Asked to delete
/// a session nothing is saved under, it looks for every one deleted without
/// it, so the request names a new id: a deleted one may also be saved in
/// another workspace, whose session would go. The daemon also looks by
/// itself.
async fn tell_daemon_of_deletes() {
    // It answers that it found none.
    tell_daemon::<SessionDelete>(&SessionDeleteParams {
        session: SessionId::new(rho_sdk::SessionId::new().as_str()),
        unless_attached: true,
        work: DeleteWork::Refuse,
    })
    .await;
}

/// Deletes the sessions `ids` name. Every id is resolved, and confirmed
/// when it is another workspace's, before any is deleted; they are deleted
/// in one batch, so naming a child after the parent it went with is no
/// failure, and one that fails does not stop the rest.
async fn delete_sessions(cwd: &Path, ids: &[String], force: bool, yes: bool) -> anyhow::Result<()> {
    let mut targets = Vec::with_capacity(ids.len());
    for id_prefix in ids {
        // Resolve once so confirmation and deletion retain the same workspace identity.
        let session = resolve_candidate(cwd, id_prefix)?;
        if is_cross_project(&session.cwd, cwd) && !yes {
            confirm_cross_project(&session)?;
        }
        targets.push(session.target());
    }

    let outcome = Session::delete_targets(&targets, DeleteOptions { force })?;

    let counted = |count: usize, noun: &str| match count {
        0 => String::new(),
        1 => format!(" and 1 {noun}"),
        count => format!(" and {count} {noun}s"),
    };
    for deleted in &outcome.deleted {
        if !deleted.forced_run_ids.is_empty() {
            eprintln!(
                "warning: force-deleted non-terminal run(s) for session {}: {}",
                short_id(&deleted.id),
                deleted.forced_run_ids.join(", ")
            );
        }
        println!(
            "deleted session {} ({}){}{}",
            short_id(&deleted.id),
            rho_other_agents::paths::display(&deleted.cwd),
            counted(deleted.deleted_child_sessions.len(), "child session"),
            counted(deleted.deleted_run_count, "related run"),
        );
    }
    for failure in &outcome.failures {
        eprintln!(
            "could not delete session {} ({}): {}",
            short_id(&failure.id),
            rho_other_agents::paths::display(&failure.cwd),
            failure.error
        );
    }
    tell_daemon_of_deletes().await;
    if !outcome.failures.is_empty() {
        anyhow::bail!(
            "could not delete {} of {} session(s)",
            outcome.failures.len(),
            targets.len()
        );
    }
    Ok(())
}

async fn cleanup_missing_workspaces(force: bool, yes: bool) -> anyhow::Result<()> {
    let candidates = Session::list_missing_workspaces()?;
    if candidates.is_empty() {
        println!("no sessions found for missing workspace directories");
        return Ok(());
    }

    let mut directories = BTreeMap::<PathBuf, usize>::new();
    for session in &candidates {
        *directories.entry(session.cwd.clone()).or_default() += 1;
    }
    if !yes {
        confirm_missing_workspace_cleanup(&directories, candidates.len())?;
    }

    let targets = candidates
        .into_iter()
        .map(|session| session.target())
        .collect::<Vec<_>>();
    let outcome = Session::cleanup_missing_targets(&targets, DeleteOptions { force })?;
    for deleted in &outcome.deleted {
        if !deleted.forced_run_ids.is_empty() {
            eprintln!(
                "warning: force-deleted non-terminal run(s) for session {}: {}",
                short_id(&deleted.id),
                deleted.forced_run_ids.join(", ")
            );
        }
    }
    for failure in &outcome.failures {
        eprintln!(
            "could not delete session {} ({}): {}",
            short_id(&failure.id),
            rho_other_agents::paths::display(&failure.cwd),
            failure.error
        );
    }

    let deleted = outcome.deleted.len();
    if !outcome.failures.is_empty() {
        tell_daemon_of_deletes().await;
        anyhow::bail!(
            "cleanup deleted {deleted} session(s), but {} failed",
            outcome.failures.len()
        );
    }
    if outcome.restored_workspaces > 0 {
        println!(
            "deleted {deleted} session(s); skipped {} after their workspace reappeared",
            outcome.restored_workspaces
        );
    } else {
        println!("deleted {deleted} session(s) for missing workspace directories");
    }
    tell_daemon_of_deletes().await;
    Ok(())
}

fn confirm_missing_workspace_cleanup(
    directories: &BTreeMap<PathBuf, usize>,
    session_count: usize,
) -> anyhow::Result<()> {
    if !rho_sessions::stdio::stdin_is_terminal() {
        anyhow::bail!(
            "cleanup would delete {session_count} session(s) from {} missing workspace director{}; pass --yes to confirm",
            directories.len(),
            if directories.len() == 1 { "y" } else { "ies" }
        );
    }
    eprintln!("Sessions will be deleted for these missing workspace directories:");
    for (cwd, count) in directories {
        eprintln!(
            "  {}  ({count} session(s))",
            rho_other_agents::paths::display(cwd)
        );
    }
    eprint!("Delete {session_count} session(s)? [y/N] ");
    io::stderr().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let answer = line.trim();
    if !answer.eq_ignore_ascii_case("y") && !answer.eq_ignore_ascii_case("yes") {
        anyhow::bail!("cleanup cancelled");
    }
    Ok(())
}

pub(super) fn resolve_candidate(cwd: &Path, id_prefix: &str) -> anyhow::Result<SessionSummary> {
    // Prefer the same resolution rules as delete (local workspace first), but
    // do not resync every workspace just to confirm the target.
    let candidates = Session::find_by_id_prefix(cwd, id_prefix)?;
    match candidates.as_slice() {
        [] => anyhow::bail!("no session found matching '{id_prefix}'"),
        [only] => Ok(only.clone()),
        many => {
            let mut detail = many
                .iter()
                .map(|session| {
                    format!(
                        "  {}  {}",
                        short_id(&session.id),
                        rho_other_agents::paths::display(&session.cwd)
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            if detail.is_empty() {
                detail = "(no details)".into();
            }
            anyhow::bail!(
                "multiple sessions match '{id_prefix}'; use a longer UUID prefix\n{detail}"
            );
        }
    }
}

fn confirm_cross_project(session: &SessionSummary) -> anyhow::Result<()> {
    if !rho_sessions::stdio::stdin_is_terminal() {
        anyhow::bail!(
            "session {} belongs to workspace {}; pass --yes to delete cross-project sessions without a prompt",
            short_id(&session.id),
            rho_other_agents::paths::display(&session.cwd)
        );
    }
    eprint!(
        "Delete session {} from workspace {}? [y/N] ",
        short_id(&session.id),
        rho_other_agents::paths::display(&session.cwd)
    );
    io::stderr().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let answer = line.trim();
    if !answer.eq_ignore_ascii_case("y") && !answer.eq_ignore_ascii_case("yes") {
        anyhow::bail!("delete cancelled");
    }
    Ok(())
}

fn one_line(text: &str) -> String {
    let text = text.replace('\n', " ");
    if text.chars().count() <= 72 {
        return text;
    }
    let mut preview = text.chars().take(71).collect::<String>();
    preview.push('…');
    preview
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    // Covers: list search matches id/title/message, and an untitled
    // session's name as the list shows it, its Markdown left out; it
    // ignores unrelated rows.
    // Owner: pure unit
    #[test]
    fn session_search_filters_id_title_and_messages() {
        let session = SessionSummary {
            id: "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee".into(),
            path: PathBuf::from("/tmp/session"),
            cwd: PathBuf::from("/tmp/workspace"),
            created_at: 1,
            updated_at: 2,
            message_count: 3,
            title: Some("Fix login".into()),
            first_user_message: Some("please fix auth".into()),
            last_user_message: Some("retry".into()),
            added_dirs: Vec::new(),
            origin: None,
            agent: None,
            started_by: None,
            runs_on: None,
            mark: None,
            place: None,
        };
        assert!(session_matches(&session, "aaaa"));
        assert!(session_matches(&session, "LOGIN"));
        assert!(session_matches(&session, "auth"));
        assert!(session_matches(&session, "workspace"));
        assert!(!session_matches(&session, "billing"));
        let untitled = SessionSummary {
            title: None,
            first_user_message: Some("# Fix the **parser**\n\nin `lexer.rs`".into()),
            ..session
        };
        assert!(session_matches(&untitled, "the parser in lexer.rs"));
    }
}
