//! `rho/forge/act` and `rho/forge/pull_request/act`: commenting on, marking ready or draft, or
//! merging a pull request with `gh pr`, the first with the `gh` that serves
//! its host and the second with the one it names, by its repository and in no
//! checkout, ported from rho-ui's `forge/gh_actions.rs` (its
//! `ACTION_SCRIPT` and `action_here`).

use std::path::Path;

use rho_protocol::{
    methods::{
        ForgeActParams, ForgeActResponse, ForgePullRequestActParams, ForgePullRequestActResponse,
        ForgePullRequestAction, HostPath, PullRequestId, PullRequestMergeMethod, FORGE_ACT,
        FORGE_PULL_REQUEST_ACT,
    },
    Caller, ClientEnvironment, ErrorCode, RpcError,
};

use super::{
    absolute, failed, gh_command, log_call, status::find, supervised_output,
    supervised_output_with_input, within_deadline, Machine,
};
#[cfg(doc)]
use crate::app::pull_requests::ForgeRegistry;
use crate::{
    app::pull_requests::{gh_failure, holds_sign_in, no_forge, PrId, RepoId, Runs},
    config::ForgeProgram,
};

/// Answers `rho/forge/act`: does the action through the forge that serves
/// the pull request's host ([`ForgeRegistry::serving`]). Refuses what
/// [`act`] does before anything runs, and fails when no forge serves the
/// host or its program is missing. An adapter does it as
/// `ExternalForge::act` says.
pub(super) async fn act_by_host(
    machine: &Machine,
    caller: Caller,
    params: ForgeActParams,
) -> Result<ForgeActResponse, RpcError> {
    let ForgeActParams {
        mut pull_request,
        action,
        ..
    } = params;
    pull_request.host.make_ascii_lowercase();
    log_act(&caller, FORGE_ACT, &pull_request, &action, None);
    // Only an adapter offers custom actions, which `gh` is refused below.
    let pr = match &action {
        ForgePullRequestAction::Custom { .. } => None,
        _ => Some(pr(action.clone())?),
    };
    within_deadline(async {
        let host = pull_request.host.as_str();
        let (environment, origin) = machine.login_environment_and_origin().await;
        let locate = |program: ForgeProgram| async {
            let shown = program.to_string();
            let found = find(program, &environment, origin).await?;
            found.map(|(gh, _)| gh).ok_or_else(|| {
                failed(format!(
                    "There's no {shown} on this machine to run for {host}."
                ))
            })
        };
        let signed_in = || async {
            let gh = locate(ForgeProgram::gh()).await?;
            let held = holds_sign_in(gh_command(&gh, &environment), host).await;
            held.map_err(|error| failed(error.to_string()))
        };
        let served = machine.forges().serving(host, signed_in).await?;
        let program = match served.ok_or_else(|| failed(no_forge(host)))?.runs {
            Runs::Gh(program) => program,
            Runs::Adapter(adapter) => {
                let PullRequestId { owner, name, .. } = &pull_request;
                let id = PrId {
                    repo: RepoId {
                        host: host.to_owned(),
                        owner: owner.clone(),
                        name: name.clone(),
                    },
                    number: pull_request.number,
                };
                let acted = adapter.act(&id, action).await;
                return acted.map_err(|error| failed(error.message));
            }
        };
        let pr = pr.ok_or_else(|| {
            RpcError::new(
                ErrorCode::InvalidParams,
                format!("The forge for {host} offers no custom actions."),
            )
        })?;
        let gh = locate(program).await?;
        run(&gh, &environment, &pull_request, pr).await
    })
    .await?;
    Ok(ForgeActResponse::default())
}

/// Answers `rho/forge/pull_request/act`, through the `gh` it names. Refuses
/// an action or merge method this daemon doesn't know, or a head that isn't
/// a whole commit id, before `gh` runs.
pub(super) async fn act(
    machine: &Machine,
    caller: Caller,
    params: ForgePullRequestActParams,
) -> Result<ForgePullRequestActResponse, RpcError> {
    let ForgePullRequestActParams {
        gh,
        pull_request,
        action,
        ..
    } = params;
    log_act(
        &caller,
        FORGE_PULL_REQUEST_ACT,
        &pull_request,
        &action,
        Some(&gh),
    );
    let pr = pr(action)?;
    let gh = absolute(&gh)?;
    within_deadline(async {
        let environment = machine.login_environment().await;
        run(gh, &environment, &pull_request, pr).await
    })
    .await?;
    Ok(ForgePullRequestActResponse::default())
}

/// Logs a call of `method`: the pull request and what is done to it, never
/// a comment's text, and the `gh` it names, if any.
fn log_act(
    caller: &Caller,
    method: &str,
    pull_request: &PullRequestId,
    action: &ForgePullRequestAction,
    gh: Option<&HostPath>,
) {
    let shown = format!("{}/{pull_request}", pull_request.host);
    tracing::info_span!("forge_act", pull_request = %shown, action = kind(action))
        .in_scope(|| log_call(caller, method, gh));
}

/// Runs `gh pr` on the pull request with `--repo`, so it reads no checkout.
/// When `gh` fails, so does this, with the first line it said.
async fn run(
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
    let output =
        output.map_err(|error| failed(format!("Couldn't run {}: {error}", gh.display())))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(failed(gh_failure(&output.stderr, output.status)))
    }
}

/// What `action` is, for the log.
fn kind(action: &ForgePullRequestAction) -> &'static str {
    match action {
        ForgePullRequestAction::Comment { .. } => "comment",
        ForgePullRequestAction::Ready => "ready",
        ForgePullRequestAction::Draft => "draft",
        ForgePullRequestAction::Merge { .. } => "merge",
        ForgePullRequestAction::Custom { .. } => "custom",
        _ => "unknown",
    }
}

/// The `gh pr` command that does an action.
struct Pr {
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
fn pr(action: ForgePullRequestAction) -> Result<Pr, RpcError> {
    let (verb, options, input) = match action {
        ForgePullRequestAction::Comment { body } => (
            "comment",
            vec!["--body-file=-".to_owned()],
            Some(body.into_bytes()),
        ),
        ForgePullRequestAction::Ready => ("ready", Vec::new(), None),
        ForgePullRequestAction::Draft => ("ready", vec!["--undo".to_owned()], None),
        // A pull request on GitHub changes one repository, so it has no
        // `seen`.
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
