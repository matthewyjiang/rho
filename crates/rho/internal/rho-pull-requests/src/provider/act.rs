use super::gh_command;
use crate::gh_failure;
use rho_host_process::supervised_command::{supervised_output, supervised_output_with_input};
use rho_protocol::{
    methods::{ForgePullRequestAction, PullRequestId, PullRequestMergeMethod},
    ClientEnvironment, ErrorCode, RpcError,
};
use std::path::Path;

/// Runs `gh pr` on the pull request with `--repo`, so it reads no checkout.
/// When `gh` fails, so does this, with the first line it said.
pub async fn run(
    gh: &Path,
    environment: &ClientEnvironment,
    pull_request: &PullRequestId,
    Pr {
        verb,
        options,
        input,
    }: Pr,
) -> Result<(), RpcError> {
    let PullRequestId {
        host, owner, name, ..
    } = pull_request;
    let mut command = gh_command(gh, environment);
    command
        .args(["pr", verb])
        .arg(pull_request.number.to_string())
        .arg(format!("--repo={host}/{owner}/{name}"))
        .args(options);
    let output = match input {
        Some(input) => supervised_output_with_input(&mut command, input).await,
        None => supervised_output(&mut command).await,
    };
    let output = output.map_err(|error| {
        RpcError::new(
            ErrorCode::HostCallFailed,
            format!("Couldn't run {}: {error}", gh.display()),
        )
    })?;
    if output.status.success() {
        Ok(())
    } else {
        Err(RpcError::new(
            ErrorCode::HostCallFailed,
            gh_failure(&output.stderr, output.status),
        ))
    }
}

/// The `gh pr` command that does an action.
pub struct Pr {
    verb: &'static str,
    /// After the pull request and its repository. Each value is given after
    /// `=`, so one that starts with `-` is never read as an option.
    options: Vec<String>,
    /// What `gh` reads on its standard input, which is otherwise empty.
    input: Option<Vec<u8>>,
}

/// The `gh pr` command that does `action`. A comment's text goes on `gh`'s
/// standard input (`--body-file=-`), never in an argument: Linux refuses
/// one over 128 KiB (`MAX_ARG_STRLEN`, execve(2)), and GitHub takes
/// comments of up to 65,536 characters, up to 256 KiB of UTF-8. A merge
/// passes `--match-head-commit`, so a head the person hasn't seen is never
/// merged, and never `--delete-branch`: a session may still work on the
/// branch.
pub fn pr(action: ForgePullRequestAction) -> Result<Pr, RpcError> {
    let (verb, options, input) = match action {
        ForgePullRequestAction::Comment { body } => (
            "comment",
            vec!["--body-file=-".to_owned()],
            Some(body.into_bytes()),
        ),
        ForgePullRequestAction::Ready => ("ready", Vec::new(), None),
        ForgePullRequestAction::Draft => ("ready", vec!["--undo".to_owned()], None),
        ForgePullRequestAction::Merge {
            method, head_oid, ..
        } => {
            let method = match method {
                PullRequestMergeMethod::Merge => "--merge",
                PullRequestMergeMethod::Squash => "--squash",
                PullRequestMergeMethod::Rebase => "--rebase",
                _ => return Err(unknown("merge method")),
            };
            whole_commit(&head_oid)?;
            let options = vec![method.to_owned(), format!("--match-head-commit={head_oid}")];
            ("merge", options, None)
        }
        ForgePullRequestAction::Custom { .. } => {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "gh offers no custom actions.",
            ))
        }
        _ => return Err(unknown("action")),
    };
    Ok(Pr {
        verb,
        options,
        input,
    })
}

/// Reject malformed requests before even probing a host for a sign-in.
pub fn validate(action: &ForgePullRequestAction) -> Result<(), RpcError> {
    match action {
        ForgePullRequestAction::Merge {
            head_oid, method, ..
        } => match method {
            PullRequestMergeMethod::Merge
            | PullRequestMergeMethod::Squash
            | PullRequestMergeMethod::Rebase => whole_commit(head_oid),
            _ => Err(unknown("merge method")),
        },
        ForgePullRequestAction::Comment { .. }
        | ForgePullRequestAction::Ready
        | ForgePullRequestAction::Draft
        | ForgePullRequestAction::Custom { .. } => Ok(()),
        _ => Err(unknown("action")),
    }
}

/// Refuses a `head_oid` that isn't a whole commit id: 40 hex digits in a
/// SHA-1 repository or 64 in a SHA-256 one, git's two object formats.
fn whole_commit(head_oid: &str) -> Result<(), RpcError> {
    let hex = head_oid.bytes().all(|byte| byte.is_ascii_hexdigit());
    if hex && matches!(head_oid.len(), 40 | 64) {
        return Ok(());
    }
    let digits = if hex {
        "hex digits"
    } else {
        "characters, not all hex"
    };
    Err(RpcError::new(
        ErrorCode::InvalidParams,
        format!(
            "head_oid isn't a whole commit id, 40 hex digits (SHA-1) or 64 (SHA-256): it has {} {digits}.",
            head_oid.chars().count()
        ),
    ))
}

/// Refuses a `what` this daemon doesn't know, as one a newer client names.
fn unknown(what: &str) -> RpcError {
    RpcError::new(
        ErrorCode::InvalidParams,
        format!("This daemon doesn't know that {what}."),
    )
}
