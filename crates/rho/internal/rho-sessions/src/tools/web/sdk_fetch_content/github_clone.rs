use std::path::PathBuf;

use rho_sdk::{
    tool::{ToolContext, ToolError, ToolErrorKind},
    CapabilityRequest, ExecutableSelection, NetworkTarget, ProcessEnvironment, ProcessExecution,
    ProcessInvocation, ProcessOutputLimits,
};

use super::{authorize, capability_source, map_app_tool_error};
use crate::{
    git::{forbid_prompt_env, SshCommand},
    git_source,
    tools::web::{fetch::github, storage::WebAccessStore},
};

pub(super) struct GitHubClonePlan {
    requested: String,
    target: github::GitHubTarget,
    network_url: String,
    local_path: PathBuf,
    processes: Vec<ProcessExecution>,
    store: WebAccessStore,
}

pub(super) struct GitHubCloneConfig {
    pub(super) response_id: String,
    pub(super) target_index: usize,
    pub(super) working_directory: PathBuf,
    pub(super) max_output_bytes: usize,
    pub(super) process_environment: ProcessEnvironment,
    pub(super) store: WebAccessStore,
}

impl GitHubClonePlan {
    pub(super) fn new(
        requested: String,
        target: github::GitHubTarget,
        config: GitHubCloneConfig,
    ) -> Result<Self, ToolError> {
        let network_url = github::clone_url(&target);
        // Keep each force-cloned target under its own directory so multi-URL
        // fetches with a shared response id cannot collide.
        let local_path = std::path::absolute(config.store.root())
            // Git runs in another folder, where a relative path isn't this one.
            .map_err(|error| ToolError::new(ToolErrorKind::Execution, error.to_string()))?
            .join(std::process::id().to_string())
            .join("github")
            .join(&config.response_id)
            .join(config.target_index.to_string());
        let processes = process_plan(
            &config.working_directory,
            &network_url,
            &local_path,
            target.ref_name.as_deref(),
            config.max_output_bytes,
            config.process_environment.clone(),
        );
        Ok(Self {
            requested,
            target,
            network_url,
            local_path,
            processes,
            store: config.store,
        })
    }

    pub(super) fn requested(&self) -> &str {
        &self.requested
    }

    pub(super) async fn authorize(&self, context: &ToolContext) -> Result<(), ToolError> {
        authorize(
            context,
            CapabilityRequest::network(
                NetworkTarget::Url(self.network_url.clone()),
                capability_source(),
            ),
        )
        .await?;
        for process in &self.processes {
            authorize(
                context,
                CapabilityRequest::process(process.clone(), capability_source()),
            )
            .await?;
        }
        Ok(())
    }

    /// Clones the repository, signed in with `github_token` when given.
    pub(super) async fn execute(
        self,
        github_token: Option<&str>,
    ) -> Result<super::FetchedTarget, ToolError> {
        if let Some(parent) = self.local_path.parent() {
            self.store
                .create_private_dir_all(parent)
                .map_err(map_app_tool_error)?;
        }
        // The authorized command line stays token-free; private repositories are
        // authenticated through git configuration passed in the environment so the
        // token never reaches the process table or the clone's remote URL.
        let credentials = github::clone_credential_environment(github_token);
        // Nothing is ever put there.
        let no_hooks = self.local_path.with_extension("no-hooks");
        for process in &self.processes {
            run_process(process, &no_hooks, &credentials).await?;
        }
        github::read_clone(&self.target, &self.local_path)
            .await
            .map_err(map_app_tool_error)
    }
}

fn process_plan(
    working_directory: &std::path::Path,
    clone_url: &str,
    local_path: &std::path::Path,
    ref_name: Option<&str>,
    max_output_bytes: usize,
    process_environment: ProcessEnvironment,
) -> Vec<ProcessExecution> {
    let mut commands = vec![vec![
        "clone".into(),
        "--depth".into(),
        "1".into(),
        clone_url.to_owned(),
        local_path.to_string_lossy().into_owned(),
    ]];
    if let Some(ref_name) = ref_name {
        commands.push(vec![
            "-C".into(),
            local_path.to_string_lossy().into_owned(),
            "fetch".into(),
            "--depth".into(),
            "1".into(),
            "origin".into(),
            ref_name.to_owned(),
        ]);
        commands.push(vec![
            "-C".into(),
            local_path.to_string_lossy().into_owned(),
            "checkout".into(),
            "--detach".into(),
            "FETCH_HEAD".into(),
        ]);
    }
    commands
        .into_iter()
        .map(|arguments| {
            ProcessExecution::new(
                working_directory,
                ProcessInvocation::executable_from_path("git", arguments),
                process_environment.clone(),
                ProcessOutputLimits::new(max_output_bytes, Some(git_source::CHECKOUT_TIMEOUT)),
            )
        })
        .collect()
}

/// Runs the authorized git command `execution`, confined further by options
/// and variables that only take something away from it.
async fn run_process(
    execution: &ProcessExecution,
    no_hooks: &std::path::Path,
    credentials: &[(String, String)],
) -> Result<(), ToolError> {
    let ProcessInvocation::Executable {
        executable,
        selection: ExecutableSelection::SearchPath,
        arguments,
    } = execution.invocation()
    else {
        return Err(ToolError::new(
            ToolErrorKind::Execution,
            "fetch_content received an unsupported process plan",
        ));
    };
    let mut command = rho_tools::program_command(executable, execution);
    rho_tools::apply_process_environment(&mut command, execution.environment())
        .map_err(|error| ToolError::new(ToolErrorKind::Execution, error))?;
    // The clone is over HTTPS, so which ssh Git would run doesn't matter.
    forbid_prompt_env(command.as_std_mut(), SshCommand::UserConfigured);
    git_source::confine(command.as_std_mut(), no_hooks);
    command
        .args(arguments)
        .current_dir(execution.working_directory());
    for (name, value) in credentials {
        command.env(name, value);
    }
    git_source::transfer(&mut command, "clone")
        .await
        .map_err(|error| ToolError::new(ToolErrorKind::Execution, format!("{error:#}")))
}

#[cfg(test)]
#[path = "github_clone_tests.rs"]
mod tests;
