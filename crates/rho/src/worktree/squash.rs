//! Telling a squash merge `base` moved on from: once `base` edits the lines
//! a squashed branch changed, merging the branch into it conflicts, and its
//! commits match no single patch there, so only the squash commit itself
//! shows the branch's changes landed.

use std::{path::Path, process::Stdio};

use tokio::io::AsyncWriteExt as _;

use super::{command, WorktreeError};

/// What every patch here is printed with, whatever the person's config
/// sets: color, external diffs, text conversion, rename detection, a
/// submodule shown as a log, which no ID covers, or left out would change the
/// patch IDs, or which changes they cover, as would a diff relative to a
/// subdirectory ([`NOT_RELATIVE`]). Pathspecs are taken literally. One line of
/// context:
/// a squash commit made after `base` changed a line two or more away from
/// the branch's still has the branch's patch ID, while an unrelated commit
/// making the same one-line change elsewhere in a file, as deleting a blank
/// line does, has other context and does not match. An ID ignores line
/// numbers, so the context is all that places a change.
const PLAIN: [&str; 7] = [
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--no-renames",
    "--unified=1",
    "--submodule=short",
    "--ignore-submodules=none",
];

/// Overrides the person's `diff.relative`, which git has from 2.28 on, as it
/// has `--no-relative`. An older one ignores the setting, but not the option.
const NOT_RELATIVE: &str = "diff.relative=false";

/// Whether a commit on `base` since it and `commit` parted, at `fork`,
/// makes exactly the changes `commit` has since then, in the files it
/// changed, as the squash commit a forge makes of a pull request does, all
/// in the repository at `dir`. Patch IDs ignore line numbers, so the squash commit
/// matches however far `base` moved on before or after.
pub(super) async fn squashed_into(
    dir: &Path,
    fork: &str,
    base: &str,
    commit: &str,
) -> Result<bool, WorktreeError> {
    let Some(wanted) = patch_ids(dir, "diff", &[fork, commit], None)
        .await?
        .into_iter()
        .next()
    else {
        // No net change, which the tree check before this one reads.
        return Ok(false);
    };
    // Only the commits touching those files: on rho's history, 500 commits
    // took 1.4 s to print whole and 0.2 s limited to a branch's 20 files.
    // A commit touching more matches when, in those files, it makes the
    // branch's changes, which `base` then has. The files go on stdin, which
    // no command-line limit bounds, one a line, so a name with a newline
    // in it leaves the commits unlimited. `-z` keeps names unquoted, and
    // they stay bytes, untrimmed, as git wrote them.
    let names = [
        "-c",
        NOT_RELATIVE,
        "diff",
        "--name-only",
        "-z",
        "--no-renames",
        "--ignore-submodules=none",
    ];
    let names = command(dir, [&names[..], &[fork, commit]].concat())
        .await?
        .output()
        .await
        .map_err(WorktreeError::NoGit)?;
    if !names.status.success() {
        return Err(failed(dir, "diff", &names));
    }
    let mut stdin = format!("{fork}..{base}\n").into_bytes();
    let names: Vec<&[u8]> = names
        .stdout
        .split(|&byte| byte == 0)
        .filter(|name| !name.is_empty())
        .collect();
    if !names.iter().any(|name| name.contains(&b'\n')) {
        stdin.extend_from_slice(b"--\n");
        for name in names {
            stdin.extend_from_slice(name);
            stdin.push(b'\n');
        }
    }
    let log = ["--stdin", "--no-merges", "--patch", "--format=commit %H"];
    let found = patch_ids(dir, "log", &log, Some(stdin))
        .await?
        .contains(&wanted);
    if found {
        tracing::debug!(%fork, %commit, %base, "found the squash commit of a worktree's branch");
    }
    Ok(found)
}

/// `action`, a git command in `dir` that failed as `output` says.
fn failed(dir: &Path, action: &str, output: &std::process::Output) -> WorktreeError {
    WorktreeError::Git {
        action: action.to_owned(),
        repository: dir.to_path_buf(),
        detail: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    }
}

/// The stable patch ID of each patch `git <subcommand> PLAIN args`
/// prints in `dir`, given `stdin`. The patches stream from that git
/// process into `git patch-id`, so a long history never sits in memory.
async fn patch_ids(
    dir: &Path,
    subcommand: &str,
    args: &[&str],
    stdin: Option<Vec<u8>>,
) -> Result<Vec<String>, WorktreeError> {
    let (reader, writer) = std::io::pipe().map_err(WorktreeError::NoGit)?;
    let own = ["--literal-pathspecs", "-c", NOT_RELATIVE, subcommand];
    let full = [&own[..], &PLAIN, args].concat();
    // Each builder drops once its child spawns, closing its copy of its
    // pipe end, so neither side waits on a reader or writer that is gone.
    let mut patches = command(dir, full)
        .await?
        .stdin(match stdin {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        })
        .stdout(writer)
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(WorktreeError::NoGit)?;
    let ids = command(dir, ["patch-id", "--stable"])
        .await?
        .stdin(reader)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(WorktreeError::NoGit)?;
    if let (Some(input), Some(mut pipe)) = (stdin, patches.stdin.take()) {
        // `--stdin` reads it all before printing, so this never waits on
        // the patches. Closed after, which ends git's input; a short write
        // shows as git's own failure below.
        let _ = pipe.write_all(&input).await;
    }
    let (ids, patched) = tokio::join!(ids.wait_with_output(), patches.wait_with_output());
    let (ids, patched) = (
        ids.map_err(WorktreeError::NoGit)?,
        patched.map_err(WorktreeError::NoGit)?,
    );
    // First: when `patch-id` dies, the patches fail on the closed pipe.
    if !ids.status.success() {
        return Err(failed(dir, "patch-id", &ids));
    }
    if !patched.status.success() {
        return Err(failed(dir, subcommand, &patched));
    }
    // `<patch id> <commit>`, one line per patch.
    Ok(String::from_utf8_lossy(&ids.stdout)
        .lines()
        .filter_map(|line| line.split_whitespace().next().map(str::to_owned))
        .collect())
}
