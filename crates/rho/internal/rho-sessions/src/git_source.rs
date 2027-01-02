//! Temporary, hook-free checkouts for package installation.

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use rho_host_process::supervised_command::supervised_status;

use crate::git::{forbid_prompt_env, SshCommand};

/// How long one git command that reaches a remote may take.
pub(crate) const CHECKOUT_TIMEOUT: Duration = Duration::from_secs(60);

/// Whether `git` may ask the user for credentials or to trust a host key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitPrompts {
    /// Through the terminal, as `rho plugins` in a shell lets it.
    Terminal,
    /// Never: git and the ssh it runs fail instead of asking, on a terminal or
    /// through an askpass program or credential manager window
    /// ([`forbid_prompt_env`]). The daemon fetches this way, so a login prompt
    /// can neither stop git on the terminal that started the daemon nor wait
    /// on a dialog nobody is watching.
    Never,
}

/// A shallow checkout of one commit in a temporary directory.
///
/// The `.git` directory is removed after checkout so package copies never
/// carry repository metadata. Everything is deleted on drop.
pub(crate) struct Checkout {
    /// Owns `repo` and the empty hooks directory beside it.
    _dir: tempfile::TempDir,
    pub(crate) repo: PathBuf,
    pub(crate) commit: String,
}

/// Shallow-fetch the validated repository URL and check out its commit.
///
/// Git runs with an empty template and hooks directory, so user-level
/// `post-checkout` hooks (which can act on repository config such as
/// `.pre-commit-config.yaml`) never run against fetched content.
pub(crate) fn fetch(
    url: &str,
    git_ref: Option<&str>,
    prompts: GitPrompts,
) -> anyhow::Result<Checkout> {
    let dir = tempfile::Builder::new().prefix("rho-checkout-").tempdir()?;
    let no_hooks = dir.path().join("no-hooks");
    let repo = dir.path().join("repo");
    std::fs::create_dir(&no_hooks)?;
    std::fs::create_dir(&repo)?;
    let mut git = Git {
        repo: &repo,
        no_hooks: &no_hooks,
        prompts: None,
    };
    let template = format!("--template={}", no_hooks.display());
    git.run(&["init", "--quiet", &template])?;
    git.prompts = match prompts {
        GitPrompts::Terminal => None,
        GitPrompts::Never => Some(git.ssh_command()?),
    };
    let target = git_ref.unwrap_or("HEAD");
    git.transfer(&["fetch", "--quiet", "--depth", "1", "--", url, target])?;
    git.transfer(&["checkout", "--quiet", "FETCH_HEAD"])?;
    let commit = git.run(&["rev-parse", "HEAD"])?;
    std::fs::remove_dir_all(repo.join(".git"))?;
    Ok(Checkout {
        _dir: dir,
        repo,
        commit,
    })
}

/// `git` confined to one temporary repository with hooks disabled.
struct Git<'a> {
    repo: &'a Path,
    no_hooks: &'a Path,
    /// Set to forbid prompts ([`GitPrompts::Never`]), with whose ssh
    /// command runs.
    prompts: Option<SshCommand>,
}

impl Git<'_> {
    /// `git -C <repo> <args>`, as [`Git::run`] runs it.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new("git");
        if let Some(ssh) = self.prompts {
            forbid_prompt_env(&mut command, ssh);
        }
        confine(&mut command, self.no_hooks);
        command.arg("-C").arg(self.repo).args(args);
        command
    }

    /// Whose ssh command git would run: the user's when their environment
    /// or git configuration sets one.
    fn ssh_command(&self) -> anyhow::Result<SshCommand> {
        if crate::git::SSH_COMMAND_ENV
            .iter()
            .any(|name| std::env::var_os(name).is_some())
        {
            return Ok(SshCommand::UserConfigured);
        }
        let output = self
            .command(&crate::git::SSH_COMMAND_CONFIG)
            .output()
            .map_err(spawn_error)?;
        SshCommand::from_config_exit(output.status.code()).ok_or_else(|| {
            anyhow::anyhow!(
                "git config failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )
        })
    }

    /// [`transfer`] with nobody at a terminal, else [`Git::run`].
    fn transfer(&self, args: &[&str]) -> anyhow::Result<()> {
        if self.prompts.is_none() {
            return self.run(args).map(drop);
        }
        let mut command = tokio::process::Command::from(self.command(args));
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(transfer(&mut command, args[0]))
    }

    /// Run `git -C <repo> <args>` and return trimmed stdout.
    fn run(&self, args: &[&str]) -> anyhow::Result<String> {
        let output = self.command(args).output().map_err(spawn_error)?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            anyhow::bail!(
                "git {} failed: {}",
                args.first().copied().unwrap_or_default(),
                stderr.trim()
            );
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
}

/// Makes `command`, a git command line before its subcommand, leave alone
/// what a repository someone else wrote must not reach: it runs no hook of
/// the person's, as `no_hooks` has none or doesn't exist, is not pointed at
/// another repository by the environment, and on Windows makes no links,
/// whatever the person's Git settings say.
pub(crate) fn confine(command: &mut Command, no_hooks: &Path) {
    for name in crate::git::LOCATION_ENV {
        command.env_remove(name);
    }
    command
        .arg("-c")
        .arg(format!("core.hooksPath={}", no_hooks.display()));
    if cfg!(windows) {
        command.args(["-c", "core.symlinks=false"]);
    }
}

/// Runs `command`, the git subcommand `action`, with nobody to ask. A remote
/// or a checkout filter can hang or print secrets, so its output is
/// discarded and everything it started ends with it, at the latest after
/// [`CHECKOUT_TIMEOUT`].
pub(crate) async fn transfer(
    command: &mut tokio::process::Command,
    action: &str,
) -> anyhow::Result<()> {
    command.stdin(Stdio::null()).kill_on_drop(true);
    let status = tokio::time::timeout(CHECKOUT_TIMEOUT, supervised_status(command))
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "git {action} did not finish within {} seconds",
                CHECKOUT_TIMEOUT.as_secs()
            )
        })?
        .map_err(spawn_error)?;
    anyhow::ensure!(
        status.success(),
        "git {action} failed; check the repository URL, ref and access"
    );
    Ok(())
}

fn spawn_error(error: std::io::Error) -> anyhow::Error {
    match error.kind() {
        std::io::ErrorKind::NotFound => {
            anyhow::anyhow!("git is not installed; install git to use repository sources")
        }
        _ => anyhow::anyhow!("could not run git: {error}"),
    }
}

#[cfg(test)]
#[path = "git_source_tests.rs"]
mod tests;
