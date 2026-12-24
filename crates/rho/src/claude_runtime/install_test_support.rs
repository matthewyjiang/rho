//! A machine for the tests of installing the adapter: a rho home, and a
//! login whose `PATH` has a stand-in `npm`.

use std::path::{Path, PathBuf};

use super::super::executable::ADAPTER_PROGRAM;
use crate::{executable::write_program, session_environment::Ambient};

/// An adapter that runs, and one that does not start, as without the Node.js
/// it needs.
pub(crate) const RUNS: &str = "exit 0";
pub(crate) const BROKEN: &str = "echo 'node: bad option' >&2; exit 9";

pub(crate) struct Login {
    dir: tempfile::TempDir,
}

impl Login {
    /// A login whose `PATH` has only `node`.
    pub(crate) fn new() -> Self {
        let login = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir(login.bin()).unwrap();
        login.program("node", "exit 0");
        login
    }

    /// Puts an `npm` on the login's `PATH` that installs an adapter doing
    /// `adapter`, then does `after`.
    pub(crate) fn with_npm(self, adapter: &str, after: &str) -> Self {
        self.program(
            "npm",
            &format!(
                r#"echo "$1 $2 $3 $5" >> '{calls}'
/bin/mkdir -p "$4/bin"
printf '%s\n' '#!/bin/sh' '[ "$1 $2" = "--cli --version" ] || exit 1' "{adapter}" > "$4/bin/{ADAPTER_PROGRAM}"
/bin/chmod +x "$4/bin/{ADAPTER_PROGRAM}"
{after}"#,
                calls = self.calls_file().display(),
            ),
        );
        self
    }

    /// Puts a shell script on the login's `PATH`.
    pub(crate) fn program(&self, name: &str, script: &str) {
        write_program(&self.bin().join(name), &format!("#!/bin/sh\n{script}\n"));
    }

    /// Puts an adapter doing `script` where rho's own copy goes.
    pub(crate) fn own_copy_that(&self, script: &str) {
        std::fs::create_dir_all(self.own_copy().parent().unwrap()).unwrap();
        write_program(&self.own_copy(), &format!("#!/bin/sh\n{script}\n"));
    }

    /// Folder of its own in the machine.
    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    pub(crate) fn rho_home(&self) -> PathBuf {
        self.path("rho-home")
    }

    pub(crate) fn bin(&self) -> PathBuf {
        self.path("bin")
    }

    /// The program of rho's own copy, as npm lays a prefix out.
    pub(crate) fn own_copy(&self) -> PathBuf {
        self.runtimes()
            .join("claude-agent-acp/bin/claude-agent-acp")
    }

    fn runtimes(&self) -> PathBuf {
        self.rho_home().join("runtimes")
    }

    fn calls_file(&self) -> PathBuf {
        self.path("npm-calls")
    }

    /// The arguments of each `npm` that ran, but for its prefix.
    pub(crate) fn npm_calls(&self) -> Vec<String> {
        lines(&self.calls_file())
    }

    /// What is in the folder rho installs runtimes into.
    pub(crate) fn installed(&self) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(self.runtimes())
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    pub(crate) fn environment(&self) -> Ambient {
        Ambient::client(&[("PATH", self.bin().to_str().unwrap())])
    }
}

fn lines(file: &Path) -> Vec<String> {
    std::fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}
