//! `rho worktrees`: asks the daemon, which knows which sessions are loaded
//! or running, about the worktrees in its worktree directory (#1673).
//! `prune` removes those that are clean and merged and prints what it did
//! with each, or with `--dry-run` what it would do; `status` lists each
//! with the space it takes and what pruning would free, and the other
//! folders left there; `delete` deletes the ones named ([`delete`]).

use std::{io::IsTerminal as _, path::PathBuf};

use rho_protocol::{
    methods, Client, DaemonFeature, WorktreeContents, WorktreeFolder, WorktreeHead,
    WorktreeInFolder, WorktreeListParams, WorktreePruneParams, WorktreeReport, WorktreeVerdict,
};

use crate::cli::WorktreesCommand;
use rho_daemon_link::daemon::ConnectAs;
use rho_daemon_link::daemon_connect::{self, Reach};

mod delete;

pub(super) async fn run(command: &WorktreesCommand) -> anyhow::Result<()> {
    match command {
        WorktreesCommand::Prune { dry_run } => {
            let client = connect(*dry_run, ConnectAs::Command).await?;
            let reports = ask(&client, *dry_run, /*measure*/ false).await?;
            print!("{}", prune_text(&reports, *dry_run));
        }
        WorktreesCommand::Status => {
            // A frontend's connection, which alone may list the folders.
            let client = connect(/*dry_run*/ true, ConnectAs::Frontend).await?;
            print!("{}", status_text(rows(&client).await?));
        }
        WorktreesCommand::Delete { worktrees, yes } => delete::run(worktrees, *yes).await?,
    }
    Ok(())
}

async fn connect(dry_run: bool, connect_as: ConnectAs) -> anyhow::Result<Client> {
    // A dry run must change nothing, so it only asks a daemon already
    // running: one started here would run its own pass a minute later.
    let reach = match dry_run {
        true => Reach::Running,
        false => Reach::StartIfNeeded,
    };
    Ok(daemon_connect::connect_with(reach, connect_as)
        .await?
        .client)
}

/// The daemon's report of a prune, removing nothing when `dry_run`, and
/// with each worktree's size when it does and `measure`.
async fn ask(client: &Client, dry_run: bool, measure: bool) -> anyhow::Result<Vec<WorktreeReport>> {
    note_checking();
    let pruned = client
        .request::<methods::WorktreePrune>(&WorktreePruneParams { dry_run, measure })
        .await?;
    Ok(pruned.worktrees)
}

/// Says that the daemon is at it: it answers once it has checked them all,
/// which takes seconds when git's files are not in the disk cache.
fn note_checking() {
    if std::io::stderr().is_terminal() {
        eprintln!("checking worktrees...");
    }
}

/// A line of `rho worktrees status`.
struct Row {
    bytes: Option<u64>,
    removable: bool,
    /// What it has checked out, if it is a worktree git can read.
    head: Option<String>,
    path: PathBuf,
    reason: String,
    /// A line for each worktree in it, for a folder that holds several.
    within: Vec<String>,
}

/// Every folder in the worktree directory, or from a daemon that can't list
/// them every worktree a prune checks.
async fn rows(client: &Client) -> anyhow::Result<Vec<Row>> {
    if !client
        .daemon_features()
        .contains(&DaemonFeature::WorktreeDelete)
    {
        let reports = ask(client, /*dry_run*/ true, /*measure*/ true).await?;
        return Ok(reports.iter().map(Row::of_report).collect());
    }
    note_checking();
    let listed = client
        .request::<methods::WorktreeList>(&WorktreeListParams::new(/*measure*/ true))
        .await?;
    Ok(listed.folders.iter().map(Row::of_folder).collect())
}

impl Row {
    fn of_report(report: &WorktreeReport) -> Self {
        Self {
            bytes: report.bytes,
            removable: report.verdict.removes(),
            head: Some(report.worktree.branch.clone()),
            path: report.worktree.path.clone(),
            reason: reason(
                &report.verdict,
                report.detached,
                report.stale,
                report.job.is_some(),
            ),
            within: Vec::new(),
        }
    }

    fn of_folder(folder: &WorktreeFolder) -> Self {
        let row = |head, removable, reason| Self {
            bytes: folder.bytes,
            removable,
            head,
            path: folder.path.clone(),
            reason,
            within: Vec::new(),
        };
        let kept_by = delete::kept_by(&folder.deletion);
        match &folder.contents {
            WorktreeContents::Worktree {
                head,
                verdict,
                stale,
                ..
            } => {
                let owned = folder.session.is_some();
                // A session keeps the branch made for it.
                let detached = !owned && matches!(head, WorktreeHead::Detached { .. });
                let reason = reason(verdict, detached, *stale, owned);
                row(Some(head_name(head)), verdict.removes(), reason)
            }
            WorktreeContents::Worktrees {
                worktrees,
                verdict,
                stale,
            } => Self {
                within: worktrees.iter().map(within).collect(),
                ..row(
                    None,
                    verdict.removes(),
                    reason(
                        verdict,
                        // Else a branch of one of them stays.
                        worktrees
                            .iter()
                            .all(|one| matches!(one.head, WorktreeHead::Detached { .. })),
                        *stale,
                        folder.session.is_some(),
                    ),
                )
            },
            WorktreeContents::Leftover => {
                let more =
                    kept_by.unwrap_or_else(|| "`rho worktrees delete` deletes it".to_owned());
                let reason = format!("left over, no longer a git worktree; {more}");
                row(None, /*removable*/ false, reason)
            }
            _ => row(None, /*removable*/ false, kept_by.unwrap_or_default()),
        }
    }
}

/// What a worktree has checked out: its branch, or its commit in short.
fn head_name(head: &WorktreeHead) -> String {
    match head {
        WorktreeHead::Branch { name } => name.clone(),
        WorktreeHead::Detached { commit } => commit.chars().take(12).collect(),
        _ => "unknown".to_owned(),
    }
}

/// The line of one worktree in a folder that holds several.
fn within(worktree: &WorktreeInFolder) -> String {
    let detached = matches!(worktree.head, WorktreeHead::Detached { .. });
    let found = worktree.verdict.as_ref();
    let found = found.map(|verdict| {
        let verdict = WorktreeVerdict::from(verdict.clone());
        format!(": {}", verdict_text(&verdict, detached))
    });
    format!(
        "{} {} of {}{}",
        delete::shown(&worktree.path.display().to_string()),
        head_name(&worktree.head),
        delete::shown(&worktree.origin.display().to_string()),
        found.unwrap_or_default()
    )
}

/// Why a prune removes the worktree, or keeps it.
fn reason(verdict: &WorktreeVerdict, detached: bool, stale: bool, owned: bool) -> String {
    let reason = verdict_text(verdict, detached);
    let stale = if stale { "; stale" } else { "" };
    let unowned = if owned { "" } else { "; no session owns it" };
    format!("{reason}{stale}{unowned}")
}

fn verdict_text(verdict: &WorktreeVerdict, detached: bool) -> String {
    match verdict {
        WorktreeVerdict::Merged { base } if detached => {
            format!("clean and merged into {base}; detached, so no branch stays")
        }
        WorktreeVerdict::Merged { base } => {
            format!("clean and merged into {base}; the branch stays")
        }
        WorktreeVerdict::InUse => "its session is loaded or running".to_owned(),
        WorktreeVerdict::Occupied => "a process works in it".to_owned(),
        WorktreeVerdict::Recent => {
            "its checkout moved or a job in it changed within the last day".to_owned()
        }
        WorktreeVerdict::Locked => "locked with `git worktree lock`".to_owned(),
        WorktreeVerdict::Dirty => "uncommitted or untracked changes".to_owned(),
        WorktreeVerdict::Unmerged { base } => format!("not merged into {base}"),
        // It may name files, and quote what git printed on several lines.
        WorktreeVerdict::Failed { error } => delete::shown(error),
        WorktreeVerdict::InWorktree { path, why } => format!(
            "{}: {}",
            delete::shown(&path.display().to_string()),
            verdict_text(&why.clone().into(), /*detached*/ false)
        ),
        WorktreeVerdict::LooseFiles { files } => {
            format!("{} outside its worktrees", delete::counted(*files, "file"))
        }
        // `WorktreeVerdict` is non-exhaustive: a newer daemon's.
        _ => "the daemon gave a reason this rho does not know".to_owned(),
    }
}

/// One line per worktree: what happened to it, its branch and path, and why.
fn prune_text(reports: &[WorktreeReport], dry_run: bool) -> String {
    if reports.is_empty() {
        return "no worktrees\n".to_owned();
    }
    reports
        .iter()
        .map(|report| {
            let action = match (report.verdict.removes(), dry_run) {
                (true, true) => "would remove",
                (true, false) => "removed",
                (false, _) => "kept",
            };
            format!(
                "{action:<12} {} {}: {}\n",
                report.worktree.branch,
                report.worktree.path.display(),
                Row::of_report(report).reason
            )
        })
        .collect()
}

/// One line per folder, largest first: its size, whether `rho worktrees
/// prune` would remove it, what it has checked out, its path, and why, with
/// a line below it for each worktree of a folder that holds several; then
/// the totals.
fn status_text(mut rows: Vec<Row>) -> String {
    if rows.is_empty() {
        return "no worktrees\n".to_owned();
    }
    rows.sort_by_key(|row| std::cmp::Reverse(row.bytes));
    let mut text = String::new();
    let mut total = Bytes::default();
    let mut freed = Bytes::default();
    let mut removable = 0;
    for row in &rows {
        total.add(row.bytes);
        if row.removable {
            freed.add(row.bytes);
            removable += 1;
        }
        let size = row.bytes.map_or_else(|| "?".to_owned(), human_bytes);
        let action = if row.removable { "removable" } else { "kept" };
        let head = row
            .head
            .as_ref()
            .map_or_else(String::new, |head| format!("{head} "));
        text += &format!(
            "{size:>10}  {action:<9} {head}{}: {}\n",
            row.path.display(),
            row.reason
        );
        for within in &row.within {
            text += &format!("{:>10}  {within}\n", "");
        }
    }
    let count = rows.len();
    let worktrees = if count == 1 { "worktree" } else { "worktrees" };
    text += &format!(
        "\n{count} {worktrees}, {total}; {removable} removable, {freed} (run `rho worktrees prune`)\n"
    );
    text
}

/// A sum of sizes, some of which the daemon may not have measured, as a
/// daemon older than `rho worktrees status` does not.
#[derive(Default)]
struct Bytes {
    measured: u64,
    unmeasured: bool,
}

impl Bytes {
    fn add(&mut self, bytes: Option<u64>) {
        match bytes {
            Some(bytes) => self.measured += bytes,
            None => self.unmeasured = true,
        }
    }
}

impl std::fmt::Display for Bytes {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let bytes = human_bytes(self.measured);
        match self.unmeasured {
            true => write!(formatter, "at least {bytes}"),
            false => formatter.write_str(&bytes),
        }
    }
}

/// `bytes` in binary units, one decimal from KiB up.
fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut size = bytes as f64 / 1024.0;
    let mut unit = 0;
    while size >= 1024.0 && unit + 1 < UNITS.len() {
        size /= 1024.0;
        unit += 1;
    }
    format!("{size:.1} {}", UNITS[unit])
}
