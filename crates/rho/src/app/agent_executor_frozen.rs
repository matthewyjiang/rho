//! A workflow node's CLI agent launched from the executable its plan froze,
//! verified at plan time and again just before spawn.

pub(super) struct FrozenCliLaunch {
    /// Frozen image, wrapped in its interpreter when the binary is a script.
    executable: crate::cli_runtime::CliExecutable,
    executable_identity: crate::workflow::ExecutableIdentity,
    // Keep descriptor-backed paths alive until the child has exited.
    _verified_executable: crate::workflow::VerifiedExecutable,
}

/// `agent`'s frozen executable, verified with interpreters found on
/// `search_path`.
pub(super) fn frozen_cli_launch(
    agent: crate::workflow::ResolvedAgent,
    search_path: Option<&std::ffi::OsStr>,
) -> anyhow::Result<FrozenCliLaunch> {
    crate::workflow::HandleLaunch::CURRENT.ensure()?;
    let identity = agent
        .executable_identity
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("frozen CLI launch has no executable identity"))?;
    let verified_executable = crate::workflow::verify_executable_identity(identity, |name| {
        crate::executable::find_on(name, search_path)
    })?;
    let script_path = crate::workflow::verified_handle_path(
        &verified_executable.executable.file,
        std::path::Path::new(&identity.file.canonical_path),
    )?;
    let executable = if let Some(interpreter) = &verified_executable.interpreter {
        let interpreter_path = crate::workflow::verified_handle_path(
            &interpreter.file,
            std::path::Path::new(&interpreter.identity.canonical_path),
        )?;
        let leading_args = verified_executable
            .interpreter_arguments
            .iter()
            .map(std::ffi::OsString::from)
            .chain([script_path.into_os_string()])
            .collect();
        crate::cli_runtime::CliExecutable::interpreted(interpreter_path, leading_args)
    } else {
        crate::cli_runtime::CliExecutable::from_path(script_path)
    };
    Ok(FrozenCliLaunch {
        executable,
        executable_identity: identity.clone(),
        _verified_executable: verified_executable,
    })
}

/// Launches `frozen` in place of the runtime's own executable, verifying
/// it just before spawn with any `#!/usr/bin/env` interpreter found on
/// `search_path`, the `PATH` of the environment the agent runs in (#1659).
pub(super) fn apply_frozen(
    overrides: &mut crate::cli_runtime::CliSessionOverrides,
    frozen: FrozenCliLaunch,
    search_path: Option<std::ffi::OsString>,
) {
    let expected_identity = frozen.executable_identity;
    let verified_executable = frozen._verified_executable;
    overrides.executable = Some(frozen.executable);
    overrides.before_spawn = Some(Box::new(move |command| {
        crate::workflow::verify_executable_identity(&expected_identity, |name| {
            crate::executable::find_on(name, search_path.as_deref())
        })
        .map_err(std::io::Error::other)?;
        let mut files = vec![&verified_executable.executable.file];
        if let Some(interpreter) = &verified_executable.interpreter {
            files.push(&interpreter.file);
        }
        crate::workflow::configure_handle_inheritance(command, &files)
            .map_err(std::io::Error::other)
    }));
}
