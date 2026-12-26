use std::{path::PathBuf, process::Stdio, time::Duration};

use rho_sdk::{
    tool::{ToolContext, ToolError, ToolErrorKind},
    CapabilityRequest, ExecutableSelection, NetworkTarget, ProcessEnvironment, ProcessExecution,
    ProcessInvocation, ProcessOutputLimits,
};
use tokio::process::Command;

use super::{authorize, capability_source, map_app_tool_error};
use crate::tools::web::{fetch::github, storage::WebAccessStore};

const GIT_TIMEOUT: Duration = Duration::from_secs(60);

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
        for process in &self.processes {
            run_process(process, &credentials).await?;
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
        .map(|mut arguments| {
            // A cloned repository's links aren't created on Windows, whatever
            // the user's own Git settings say.
            if cfg!(windows) {
                arguments.splice(0..0, ["-c".into(), "core.symlinks=false".into()]);
            }
            ProcessExecution::new(
                working_directory,
                ProcessInvocation::executable_from_path("git", arguments),
                process_environment.clone(),
                ProcessOutputLimits::new(max_output_bytes, Some(GIT_TIMEOUT)),
            )
        })
        .collect()
}

async fn run_process(
    execution: &ProcessExecution,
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
    let mut command = Command::new(executable);
    command
        .args(arguments)
        .current_dir(execution.working_directory())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    rho_tools::apply_process_environment(&mut command, execution.environment())
        .map_err(|error| ToolError::new(ToolErrorKind::Execution, error))?;
    for (name, value) in credentials {
        command.env(name, value);
    }
    let timeout = execution.output_limits().timeout().unwrap_or(GIT_TIMEOUT);
    let status = tokio::time::timeout(timeout, command.status())
        .await
        .map_err(|_| ToolError::new(ToolErrorKind::Execution, "git operation timed out"))?
        .map_err(|error| ToolError::new(ToolErrorKind::Execution, error.to_string()))?;
    if status.success() {
        Ok(())
    } else {
        Err(ToolError::new(
            ToolErrorKind::Execution,
            format!("git operation failed with status {status}"),
        ))
    }
}

#[cfg(test)]
#[path = "github_clone_tests.rs"]
mod tests;
