//! `rho worktrees delete`: says exactly what deleting each worktree loses,
//! asks, and deletes those still as it said. One that changed meanwhile
//! stays, and it asks again with what the worktree holds now.

use std::{
    collections::BTreeMap,
    io::{IsTerminal as _, Write as _},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::Context as _;
use rho_protocol::{
    methods, Client, DaemonFeature, SessionId, SessionListParams, WorktreeContents,
    WorktreeDeleteOutcome, WorktreeDeleteParams, WorktreeDeletion, WorktreeFolder, WorktreeHead,
    WorktreeInFolderLoss, WorktreeListParams, WorktreeLoss, WorktreeRefusal, WorktreeToDelete,
};

use super::human_bytes;
use rho_daemon_link::daemon::ConnectAs;
use rho_daemon_link::daemon_connect::{self, Reach};

/// A folder that can be deleted, and what the person is told of it.
struct Picked {
    folder: WorktreeFolder,
    loss: WorktreeLoss,
    seen: String,
}

pub(super) async fn run(asked: &[String], yes: bool) -> anyhow::Result<()> {
    // What goes is said on stdout: nobody is asked who can't read it.
    let can_ask = rho_sessions::stdio::stdin_is_terminal() && std::io::stdout().is_terminal();
    if !yes && !can_ask {
        anyhow::bail!(
            "deleting worktrees loses uncommitted work; pass --yes to delete them without a question"
        );
    }
    let connection =
        daemon_connect::connect_with(Reach::StartIfNeeded, ConnectAs::Frontend).await?;
    let client = connection.client;
    anyhow::ensure!(
        client
            .daemon_features()
            .contains(&DaemonFeature::WorktreeDelete),
        "the rho daemon is older than this rho and can't delete worktrees; run `rho daemon restart` once its jobs finish, then try again"
    );
    let cwd = std::env::current_dir().ok();
    let mut list = WorktreeListParams::new(/*measure*/ false);
    let names = asked.iter().filter_map(|asked| {
        let path = path_of(asked, cwd.as_deref());
        Some(path.file_name()?.to_str()?.to_owned())
    });
    list.names = Some(names.collect());
    let folders = client
        .request::<methods::WorktreeList>(&list)
        .await?
        .folders;
    let mut picked: Vec<WorktreeFolder> = Vec::new();
    for asked in asked {
        let folder = find(asked, cwd.as_deref(), &folders)
            .with_context(|| format!("{asked} is no folder in rho's worktree directory; `rho worktrees status` lists them"))?;
        if !picked.iter().any(|picked| picked.name == folder.name) {
            picked.push(folder.clone());
        }
    }
    let titles = titles(&client, &picked).await?;
    // Nothing goes while one of them can't: the person asked for all.
    let refused: Vec<String> = picked
        .iter()
        .filter_map(|folder| {
            let why = kept_by(&folder.deletion)?;
            Some(format!("{}: {why}", shown(&folder.name)))
        })
        .collect();
    anyhow::ensure!(
        refused.is_empty(),
        "could not delete, so nothing was deleted:\n  {}",
        refused.join("\n  ")
    );
    let mut kept = 0;
    while !picked.is_empty() {
        let round = delete(&client, picked, &titles, yes).await?;
        kept += round.kept;
        picked = round.changed;
        // Each is described again, so only a person can say yes to it.
        if yes {
            kept += picked.len();
            break;
        }
    }
    match kept {
        0 => Ok(()),
        1 => anyhow::bail!("1 worktree was not deleted"),
        kept => anyhow::bail!("{kept} worktrees were not deleted"),
    }
}

/// What asking once came to.
struct Round {
    /// How many could not be deleted.
    kept: usize,
    /// Those that stay since they changed, as they are now.
    changed: Vec<WorktreeFolder>,
}

/// Says what deleting `folders` loses, asks unless `yes`, and deletes them.
async fn delete(
    client: &Client,
    folders: Vec<WorktreeFolder>,
    titles: &BTreeMap<SessionId, String>,
    yes: bool,
) -> anyhow::Result<Round> {
    let mut round = Round {
        kept: 0,
        changed: Vec::new(),
    };
    let mut picked = Vec::new();
    let mut sizes = Vec::new();
    for folder in folders {
        if let Some(why) = kept_by(&folder.deletion) {
            eprintln!("could not delete {}: {why}", shown(&folder.name));
            round.kept += 1;
        } else if let WorktreeDeletion::Allowed { loss, seen } = folder.deletion.clone() {
            sizes.push(rho_sessions::worktree::size(&folder.path).await);
            picked.push(Picked { folder, loss, seen });
        }
    }
    if picked.is_empty() {
        return Ok(round);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    print!("{}", describe(&picked, &sizes, titles, now));
    std::io::stdout().flush()?;
    if !yes && !confirmed(picked.len())? {
        // As the person wants, so no failure.
        println!("left {} as is", counted(picked.len() as u64, "worktree"));
        return Ok(round);
    }
    let worktrees = picked
        .iter()
        .map(|picked| WorktreeToDelete::new(picked.folder.name.clone(), picked.seen.clone()))
        .collect();
    let results = client
        .request::<methods::WorktreeDelete>(&WorktreeDeleteParams::new(worktrees))
        .await?
        .results;
    for result in results {
        let name = shown(&result.name);
        let why = match result.outcome {
            WorktreeDeleteOutcome::Deleted => {
                println!("deleted {name}");
                continue;
            }
            WorktreeDeleteOutcome::Gone => {
                println!("{name} was deleted already");
                continue;
            }
            WorktreeDeleteOutcome::Changed { now } => {
                eprintln!("could not delete {name}: it changed since; it is still there");
                round.changed.push(*now);
                continue;
            }
            WorktreeDeleteOutcome::Refused { why } => refusal(&why),
            WorktreeDeleteOutcome::Failed { error } => shown(&error),
            _ => "the daemon gave an answer this rho does not know".to_owned(),
        };
        eprintln!("could not delete {name}: {why}");
        round.kept += 1;
    }
    Ok(round)
}

/// What keeps a folder from being deleted, `None` when nothing does.
pub(super) fn kept_by(deletion: &WorktreeDeletion) -> Option<String> {
    match deletion {
        WorktreeDeletion::Allowed {
            loss: WorktreeLoss::Worktree { .. } | WorktreeLoss::Leftover { .. },
            ..
        } => None,
        WorktreeDeletion::Allowed {
            loss: WorktreeLoss::Worktrees { worktrees, .. },
            ..
        } if worktrees.iter().all(|lost| {
            matches!(
                lost.loss,
                WorktreeInFolderLoss::Worktree { .. } | WorktreeInFolderLoss::Leftover { .. }
            )
        }) =>
        {
            None
        }
        // Nothing goes that the person was not told of.
        WorktreeDeletion::Allowed { .. } => {
            Some("this rho is older than the daemon and can't say what it would lose".to_owned())
        }
        WorktreeDeletion::Refused { why } => Some(refusal(why)),
        // A newer daemon's.
        _ => Some("the daemon gave a reason this rho does not know".to_owned()),
    }
}

/// The folder `asked` names: by its name, or by a path to it, absolute or
/// from `cwd`. Only the folder it is in is resolved, so a link never stands
/// for what it leads to.
fn find<'a>(
    asked: &str,
    cwd: Option<&Path>,
    folders: &'a [WorktreeFolder],
) -> Option<&'a WorktreeFolder> {
    if let Some(folder) = folders.iter().find(|folder| folder.name == asked) {
        return Some(folder);
    }
    let path = path_of(asked, cwd);
    let parent = rho_other_agents::paths::canonicalize(path.parent()?).ok()?;
    let path = parent.join(path.file_name()?);
    folders.iter().find(|folder| folder.path == path)
}

fn path_of(asked: &str, cwd: Option<&Path>) -> PathBuf {
    match cwd {
        Some(cwd) => cwd.join(asked),
        None => PathBuf::from(asked),
    }
}

/// What the sessions of `folders` are called.
async fn titles(
    client: &Client,
    folders: &[WorktreeFolder],
) -> anyhow::Result<BTreeMap<SessionId, String>> {
    let mut wanted: Vec<&SessionId> = folders
        .iter()
        .filter_map(|folder| folder.session.as_ref())
        .collect();
    let mut titles = BTreeMap::new();
    let mut params = SessionListParams::default();
    while !wanted.is_empty() {
        let page = client.request::<methods::SessionList>(&params).await?;
        for listed in page.sessions {
            if !wanted.contains(&&listed.session) {
                continue;
            }
            wanted.retain(|session| **session != listed.session);
            if let Some(title) = listed.title.or(listed.first_user_message) {
                titles.insert(listed.session, title);
            }
        }
        match page.next_cursor {
            Some(cursor) => params.cursor = Some(cursor),
            None => break,
        }
    }
    Ok(titles)
}

/// What the person is asked to lose.
fn describe(
    picked: &[Picked],
    sizes: &[u64],
    titles: &BTreeMap<SessionId, String>,
    now: u64,
) -> String {
    let mut text = String::new();
    for (Picked { folder, loss, .. }, size) in picked.iter().zip(sizes) {
        let title = folder.session.as_ref().and_then(|id| titles.get(id));
        let used = folder.used_at.map(|at| used(at, now));
        let heading: Vec<String> = title
            .map(|title| shown(title))
            .into_iter()
            .chain([shown(&folder.name)])
            .chain(used)
            .chain([human_bytes(*size)])
            .collect();
        text += &format!("{}\n", heading.join("  "));
        for line in effects(&folder.contents, loss) {
            text += &format!("  {line}\n");
        }
    }
    let ignores = |picked: &Picked| !matches!(picked.loss, WorktreeLoss::Leftover { .. });
    if picked.iter().any(ignores) {
        text += "Files git ignores, such as build output and .env files, are deleted too.\n";
    }
    text
}

/// What deleting a folder loses, and what it keeps, a line for each; for one
/// that holds several worktrees by each of them.
fn effects(contents: &WorktreeContents, loss: &WorktreeLoss) -> Vec<String> {
    match (contents, loss) {
        (WorktreeContents::Worktree { head, .. }, loss) => {
            let (loses, keeps) = worktree_effects(Some(head), loss);
            [loses].into_iter().chain(keeps).collect()
        }
        (_, WorktreeLoss::Leftover { files }) => {
            let files = counted(*files, "file");
            vec![format!("loses {files}; it is no longer a git worktree")]
        }
        (
            contents,
            WorktreeLoss::Worktrees {
                worktrees,
                loose_files,
            },
        ) => {
            let known = match contents {
                WorktreeContents::Worktrees { worktrees, .. } => worktrees.as_slice(),
                _ => &[],
            };
            let within = worktrees.iter().map(|lost| {
                let path = shown(&lost.path.display().to_string());
                if let WorktreeInFolderLoss::Leftover { files } = lost.loss {
                    let files = counted(files, "file");
                    return format!("{path}: loses {files}; its repository is gone or away, so it can't be brought back");
                }
                let head = known
                    .iter()
                    .find(|worktree| worktree.path == lost.path)
                    .map(|worktree| &worktree.head);
                let (loses, keeps) = worktree_effects(head, &lost.loss.clone().into());
                let keeps = keeps.map_or_else(String::new, |keeps| format!("; {keeps}"));
                format!("{path}: {loses}{keeps}")
            });
            let loose = (*loose_files > 0).then(|| {
                let files = counted(*loose_files, "file");
                format!("loses {files} outside its worktrees")
            });
            within.chain(loose).collect()
        }
        (_, loss) => vec![worktree_effects(None, loss).0],
    }
}

/// What deleting a worktree with `head` checked out loses, and what it keeps.
fn worktree_effects(head: Option<&WorktreeHead>, loss: &WorktreeLoss) -> (String, Option<String>) {
    let WorktreeLoss::Worktree {
        changed,
        untracked,
        commits,
    } = loss
    else {
        // Kept, by `kept_by`.
        return ("loses what this rho can't say".to_owned(), None);
    };
    let (changed, untracked, commits) = (*changed, *untracked, *commits);
    let files = match (changed, untracked) {
        (0, 0) => None,
        (changed, 0) => Some(counted(changed, "changed file")),
        (0, untracked) => Some(counted(untracked, "untracked file")),
        (changed, untracked) => Some(format!(
            "{changed} changed and {}",
            counted(untracked, "untracked file")
        )),
    };
    let (lost, keeps) = match head {
        Some(WorktreeHead::Branch { name }) => {
            let only = match commits {
                0 => String::new(),
                commits => format!(", with {} found nowhere else", counted(commits, "commit")),
            };
            (None, Some(format!("keeps branch {}{only}", shown(name))))
        }
        // On no branch, or on something this rho does not know keeps them.
        _ if commits > 0 => {
            let are = if commits == 1 { "is" } else { "are" };
            let commits = counted(commits, "commit");
            (Some(format!("{commits} that {are} on no branch")), None)
        }
        _ => (None, None),
    };
    let lost: Vec<String> = files.into_iter().chain(lost).collect();
    let loses = match lost.is_empty() {
        true => "has no uncommitted changes".to_owned(),
        false => format!("loses {}", lost.join(" and ")),
    };
    (loses, keeps)
}

/// `count` of `what`, in the plural unless it is one.
pub(super) fn counted(count: u64, what: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {what}{plural}")
}

fn used(at: u64, now: u64) -> String {
    let past = now.saturating_sub(at);
    let (count, unit) = match past {
        0..60 => return "used just now".to_owned(),
        60..3600 => (past / 60, "minute"),
        3600..86_400 => (past / 3600, "hour"),
        _ => (past / 86_400, "day"),
    };
    format!("used {} ago", counted(count, unit))
}

/// Why a folder can't be deleted.
fn refusal(why: &WorktreeRefusal) -> String {
    match why {
        WorktreeRefusal::InUse => "its session is open, running or opening".to_owned(),
        WorktreeRefusal::Occupied => "a process works in it".to_owned(),
        WorktreeRefusal::Locked => "locked with `git worktree lock`".to_owned(),
        WorktreeRefusal::HoldsRepository { path } => format!(
            "it holds another git repository, whose commits would go too: {}",
            shown(&path.display().to_string())
        ),
        WorktreeRefusal::NotOurs => "it is not a folder in rho's worktree directory".to_owned(),
        WorktreeRefusal::Unreadable { error } => {
            format!("rho can't tell what would be lost: {}", shown(error))
        }
        WorktreeRefusal::InWorktree { path, why } => {
            format!(
                "{}: {}",
                shown(&path.display().to_string()),
                refusal(&why.clone().into())
            )
        }
        _ => "the daemon gave a reason this rho does not know".to_owned(),
    }
}

/// `text` on one line, with nothing a terminal would act on: file and
/// branch names and titles are whatever someone chose.
pub(super) fn shown(text: &str) -> String {
    text.chars()
        .map(|char| if char.is_control() { ' ' } else { char })
        .collect()
}

fn confirmed(count: usize) -> anyhow::Result<bool> {
    eprint!("Delete {}? [y/N] ", counted(count as u64, "worktree"));
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    let answer = line.trim();
    Ok(answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes"))
}

#[cfg(test)]
#[path = "delete_tests.rs"]
mod tests;
