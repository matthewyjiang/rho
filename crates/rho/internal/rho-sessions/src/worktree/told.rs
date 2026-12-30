//! git about a folder that it is told the repository of, rather than finding
//! it from there: a worktree set aside reads as it did in its place.

use std::{ffi::OsString, path::Path, process::Stdio};

use tokio::io::AsyncWriteExt as _;

use super::{programs::command, WorktreeError};

/// What `git args` prints about the folder now at `dir`, told that `git_dir`
/// is its Git directory, with the index there or `index`, reading `input`.
pub(super) async fn git_on(
    git_dir: &Path,
    dir: &Path,
    index: Option<&Path>,
    args: &[&str],
    input: Option<&[u8]>,
) -> Result<Vec<u8>, WorktreeError> {
    let action = args[0];
    let mut all: Vec<OsString> = vec!["--git-dir".into(), git_dir.into()];
    all.extend(["--work-tree".into(), dir.into()]);
    // Not the index's word for what changed, and every `skip-worktree` mark:
    // in a sparse checkout git otherwise leaves out that of a file on disk,
    // but trusts its records.
    for setting in [
        "core.ignoreStat=false",
        "sparse.expectFilesOutsideOfPatterns=true",
    ] {
        all.extend(["-c".into(), setting.into()]);
    }
    all.push("--no-optional-locks".into());
    all.extend(args.iter().map(OsString::from));
    let mut command = match action {
        // It reads files, those of submodules too, through filters.
        "status" => {
            let reader = crate::git::Reader::of_this_process(dir).told_git_dir(git_dir);
            let contents = reader
                .contents()
                .await
                .map_err(|detail| WorktreeError::Git {
                    action: action.to_owned(),
                    repository: dir.to_owned(),
                    detail,
                })?;
            let mut command = as_the_persons(dir);
            off(&mut command);
            for setting in contents.settings() {
                command.arg("-c").arg(setting);
            }
            command.env("GIT_ALLOW_PROTOCOL", "none").args(all);
            command
        }
        _ => command(dir, all).await?,
    };
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    command
        .stdin(match input {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(WorktreeError::NoGit)?;
    if let (Some(mut stdin), Some(input)) = (child.stdin.take(), input) {
        // Git closing it early fails the command, which says why.
        let _ = stdin.write_all(input).await;
    }
    let output = child
        .wait_with_output()
        .await
        .map_err(WorktreeError::NoGit)?;
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if output.status.success() {
        return Ok(output.stdout);
    }
    Err(WorktreeError::Git {
        action: action.to_owned(),
        repository: dir.to_owned(),
        detail: stderr,
    })
}

use rho_git::checkout::{as_the_persons, off};
