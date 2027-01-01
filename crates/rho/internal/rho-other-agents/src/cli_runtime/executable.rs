//! Resolve external CLI programs and build structured process commands.
//!
//! Windows may install external tools as native `.exe` binaries or as `.cmd` /
//! `.ps1` shims (via npm, scoop, pip, etc.). Bare `Command::new("tool")` misses
//! those shims, and joining arguments through a shell invites command injection.
//!
//! Invocation rules:
//! - **Direct** (Unix binary / Windows `.exe`): structured `Command::new(path)`
//!   plus args.
//! - **`.cmd` / `.bat`**: `Command::new(script).args(args)` so Rust `std` applies
//!   its bat-safe `make_bat_command_line` encoding at spawn (BatBadBut /
//!   CVE-2024-24576). Do **not** pass separate argv tokens through
//!   `cmd.exe /C` — `cmd` reparses that line. See [`super::windows_shim_args`].
//! - **`.ps1`**: `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy
//!   Bypass -File <script> <args...>` with structured argv.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use tokio::process::Command;

use super::windows_shim_args::{bat_command_line, validate_powershell_args, WindowsShimArgError};

/// How to invoke a resolved external CLI binary or shim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CliInvocationKind {
    /// Direct executable (Unix binary or Windows `.exe`).
    Direct,
    /// Windows `cmd` script shim (`.cmd` / `.bat`).
    CmdScript,
    /// Windows PowerShell script shim (`.ps1`).
    PowerShellScript,
}

/// Resolved path and invocation strategy for an external CLI program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliExecutable {
    program: PathBuf,
    kind: CliInvocationKind,
    child_path: Option<OsString>,
    /// Arguments placed before the CLI's own argv. Only [`Self::interpreted`]
    /// sets these (interpreter flags plus the script path).
    leading_args: Vec<OsString>,
}

/// Pre-spawn failures when args cannot be represented safely for a shim.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CliExecutableError {
    #[error(transparent)]
    WindowsShim(#[from] WindowsShimArgError),
}

// One target account per daemon. Never put a client path or a resolved
// executable here: additions and removals must be visible on the next read.
static MACHINE_PATH: std::sync::RwLock<Option<OsString>> = std::sync::RwLock::new(None);

/// Remember only the filtered PATH read from the target account.
pub fn remember_machine_path(path: OsString) {
    *MACHINE_PATH.write().expect("machine path") = Some(path);
}

impl CliExecutable {
    /// Agent programs prefer the supplied PATH, then the last successful
    /// machine read. Explicit paths, installers and frozen pins stay strict.
    pub fn resolve_agent(program: &str, path: Option<&OsStr>) -> Option<Self> {
        Self::resolve_in(program, path).or_else(|| {
            if path?.is_empty() || !crate::executable::is_bare(program) {
                return None;
            }
            let machine = MACHINE_PATH.read().expect("machine path").clone()?;
            let mut found = Self::resolve_in(program, Some(&machine))?;
            found.child_path = Some(machine);
            Some(found)
        })
    }

    /// Locate `program` for spawning. Explicit paths must exist as files; bare
    /// names are looked up on `path`, the `PATH` of the environment the
    /// program will run in (a daemon session's client's, #1659; no `PATH`
    /// finds nothing), and on Windows the `.cmd` / `.ps1` shims that Rust's
    /// bare-name lookup will not find are tried next.
    pub fn resolve_in(program: &str, path: Option<&OsStr>) -> Option<Self> {
        if program.contains('/') || program.contains('\\') {
            let path = PathBuf::from(program);
            return path.is_file().then(|| Self::from_path(path));
        }
        if let Some(found) = crate::executable::find_on(program, path) {
            return Some(Self::from_path(found));
        }

        #[cfg(windows)]
        {
            for candidate in [format!("{program}.cmd"), format!("{program}.ps1")] {
                if let Some(found) = crate::executable::find_on(&candidate, path) {
                    return Some(Self::from_path(found));
                }
            }
        }

        None
    }

    /// Build from an already-resolved path. Classifies by extension.
    pub fn from_path(path: impl Into<PathBuf>) -> Self {
        let program = path.into();
        let kind = classify_program(&program);
        Self {
            program,
            kind,
            child_path: None,
            leading_args: Vec::new(),
        }
    }

    /// A script launched through an explicit interpreter, as frozen workflow
    /// launches do: `interpreter <leading_args...> <cli args...>`, where
    /// `leading_args` ends with the script path. Runtimes still generate and
    /// overlay only the CLI's own argv.
    /// The interpreter keeps its own shim classification (`.cmd` / `.ps1`).
    pub fn interpreted(interpreter: PathBuf, leading_args: Vec<OsString>) -> Self {
        Self {
            leading_args,
            ..Self::from_path(interpreter)
        }
    }

    pub(crate) fn display(&self) -> String {
        crate::paths::display(&self.program)
    }

    pub fn path(&self) -> &Path {
        &self.program
    }

    #[cfg(test)]
    pub(crate) fn kind(&self) -> CliInvocationKind {
        self.kind
    }

    /// Resolve the exact process plan for `args`.
    ///
    /// This is the only place invocation rules live. CR/LF/NUL (and other
    /// values a bat wrapper cannot represent) become
    /// [`CliExecutableError`] here, before `CreateProcess`, rather than a
    /// generic I/O failure at spawn.
    pub fn plan<I, S>(&self, args: I) -> Result<CliArgv, CliExecutableError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let args: Vec<OsString> = self
            .leading_args
            .iter()
            .cloned()
            .chain(args.into_iter().map(|arg| arg.as_ref().to_os_string()))
            .collect();
        match self.kind {
            CliInvocationKind::Direct => Ok(CliArgv {
                program: self.program.clone(),
                args,
            }),
            CliInvocationKind::CmdScript => {
                // Building the bat line is the same check std performs at spawn:
                // anything std refuses (CR/LF/NUL/...) fails here instead.
                let _ = bat_command_line(&self.program, &args)?;
                Ok(CliArgv {
                    // Spawn image is the script; std rewrites to cmd.exe.
                    program: self.program.clone(),
                    args,
                })
            }
            CliInvocationKind::PowerShellScript => {
                validate_powershell_args(&args)?;
                let mut argv = vec![
                    OsString::from("-NoProfile"),
                    OsString::from("-NonInteractive"),
                    OsString::from("-ExecutionPolicy"),
                    OsString::from("Bypass"),
                    OsString::from("-File"),
                    self.program.as_os_str().to_os_string(),
                ];
                argv.extend(args);
                Ok(CliArgv {
                    program: PathBuf::from("powershell.exe"),
                    args: argv,
                })
            }
        }
    }

    /// The override a restricted caller must apply after clearing the environment.
    pub fn child_path(&self) -> Option<&OsStr> {
        self.child_path.as_deref()
    }

    /// Run a managed script with the PATH that located its interpreter.
    pub(crate) fn script(&self, script: &Path) -> Self {
        Self {
            child_path: self.child_path.clone(),
            ..Self::from_path(script)
        }
    }

    /// Plan and build the process command in one step.
    pub fn try_command<I, S>(&self, args: I) -> Result<Command, CliExecutableError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.command_in(args, &crate::ambient::Ambient::ThisProcess)
    }

    pub fn command_in<I, S>(
        &self,
        args: I,
        environment: &crate::ambient::Ambient,
    ) -> Result<Command, CliExecutableError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut command = self.plan(args)?.command();
        environment.apply_full(&mut command);
        if let Some(path) = self.child_path() {
            command.env("PATH", path);
        }
        Ok(command)
    }
}

fn classify_program(path: &Path) -> CliInvocationKind {
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "cmd" | "bat" => CliInvocationKind::CmdScript,
        "ps1" => CliInvocationKind::PowerShellScript,
        _ => CliInvocationKind::Direct,
    }
}

/// A validated process plan: image and argv.
///
/// For `.cmd` / `.bat` shims, `plan` rejects values std cannot encode; spawn still
/// uses `Command::args` so Rust's bat quoting is the source of truth.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliArgv {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

impl CliArgv {
    /// Build the process command. Invocation rules are already resolved, so
    /// every kind spawns the same way: image plus argv.
    fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command.args(&self.args);
        command
    }
}

#[cfg(test)]
#[path = "executable_tests.rs"]
mod tests;
