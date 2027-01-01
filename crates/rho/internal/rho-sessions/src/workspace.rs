use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use rho_protocol::ClientEnvironment;

use crate::worktree::{project_files_of, ProjectFiles};
use rho_other_agents::client_variables::{self, ClientVariables};

/// Environment variable that grants a workspace's project hooks.
pub const TRUST_PROJECT_HOOKS_ENV: &str = "RHO_TRUST_PROJECT_HOOKS";
/// Environment variable that grants a workspace's project agent definitions.
pub const TRUST_PROJECT_AGENTS_ENV: &str = "RHO_TRUST_PROJECT_AGENTS";
/// Environment variable that grants a workspace's project Agent Plugins.
pub const TRUST_PROJECT_PLUGINS_ENV: &str = "RHO_TRUST_PROJECT_PLUGINS";
/// Environment variable that grants a workspace's project extensions.
pub const TRUST_PROJECT_EXTENSIONS_ENV: &str = "RHO_TRUST_PROJECT_EXTENSIONS";
/// Environment variable that grants a workspace's project OpenAPI sources.
pub const TRUST_PROJECT_OPENAPI_ENV: &str = "RHO_TRUST_PROJECT_OPENAPI";

/// Whether a workspace's project-supplied files may activate.
///
/// Shared by project hooks, agents, Agent Plugins, extensions, and OpenAPI sources.
/// Each feature has its own env var; only the exact value `1` grants trust.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectTrust {
    Trusted,
    #[default]
    Untrusted,
}

impl ProjectTrust {
    /// The word of the setting on projects' hooks, for a session whose
    /// client says nothing of them ([`HooksSaid`]).
    pub fn of_hooks_setting(trust_project_hooks: Option<bool>) -> Self {
        match trust_project_hooks {
            Some(true) => Self::Trusted,
            Some(false) | None => Self::Untrusted,
        }
    }

    fn from_env(value: Option<&str>) -> Self {
        if value == Some("1") {
            Self::Trusted
        } else {
            Self::Untrusted
        }
    }

    pub const fn is_trusted(self) -> bool {
        matches!(self, Self::Trusted)
    }
}

/// What whoever opens or prompts a session, or lists the hooks one would
/// load, says of its project's hooks. [`Self::decide`] is the one rule for
/// whether they are trusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HooksSaid {
    /// Whether it trusts them: what its `RHO_TRUST_PROJECT_HOOKS` says, or
    /// no when it sends none and may not know Rho's setting, as its own
    /// switch may be off.
    Trust(ProjectTrust),
    /// Nothing, knowing that Rho's setting then decides.
    Nothing,
    /// No, by Rho itself: it opened the session with no client and withheld
    /// the trust the session had, as its setting is off or was never set.
    Withheld,
}

impl HooksSaid {
    pub fn of(environment: &ClientEnvironment) -> Self {
        let sent = client_variables::find(environment.iter(), TRUST_PROJECT_HOOKS_ENV)
            .filter(|value| !value.is_empty());
        match sent {
            None if environment.knows_hooks_setting() => Self::Nothing,
            sent => Self::Trust(ProjectTrust::from_env(sent)),
        }
    }

    /// Whether the hooks are trusted: as said, or `otherwise`, which is the
    /// setting's word ([`ProjectTrust::of_hooks_setting`]) where a
    /// session opens, and an open session's own trust where it is prompted.
    pub fn decide(self, otherwise: ProjectTrust) -> ProjectTrust {
        match self {
            Self::Trust(trust) => trust,
            Self::Nothing => otherwise,
            Self::Withheld => ProjectTrust::Untrusted,
        }
    }
}

/// A workspace's [`ProjectTrust`] for each feature that asks for it, as one
/// environment grants them.
///
/// Read once from the environment of whoever opens a session or starts a
/// workflow run, and kept for as long as that runs: a local `rho`'s own
/// environment, or, in the daemon, the client's (#1779). Nothing reads the
/// variables later, so what a session loaded when it opened and what it
/// loads afterwards agree.
///
/// Saved with a daemon session's job (see `sessions/unattended.rs`). A
/// feature it does not know is refused there, never dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectTrusts {
    pub hooks: ProjectTrust,
    pub agents: ProjectTrust,
    pub plugins: ProjectTrust,
    // Older saved openings granted no extension trust.
    #[serde(default)]
    pub extensions: ProjectTrust,
    pub openapi: ProjectTrust,
}

impl ProjectTrusts {
    /// No trust: what an environment that sets none of the variables grants.
    pub const UNTRUSTED: Self = Self {
        hooks: ProjectTrust::Untrusted,
        agents: ProjectTrust::Untrusted,
        plugins: ProjectTrust::Untrusted,
        extensions: ProjectTrust::Untrusted,
        openapi: ProjectTrust::Untrusted,
    };

    /// The project trust this environment's `RHO_TRUST_PROJECT_*` variables
    /// grant.
    pub fn from_ambient(ambient: &rho_other_agents::ambient::Ambient) -> Self {
        Self::read(|name| ambient.read(name))
    }

    /// The trust the variables `read` reads grant. Whether a session's hooks
    /// are trusted without one is [`HooksSaid::decide`]'s to say.
    pub fn read(read: impl Fn(&str) -> Option<String>) -> Self {
        let trust = |name| ProjectTrust::from_env(read(name).as_deref());
        Self {
            hooks: trust(TRUST_PROJECT_HOOKS_ENV),
            agents: trust(TRUST_PROJECT_AGENTS_ENV),
            plugins: trust(TRUST_PROJECT_PLUGINS_ENV),
            extensions: trust(TRUST_PROJECT_EXTENSIONS_ENV),
            openapi: trust(TRUST_PROJECT_OPENAPI_ENV),
        }
    }

    /// The variables that grant what `self` trusts and `other` does not, in
    /// the order the struct lists the features.
    pub fn variables_beyond(self, other: Self) -> Vec<&'static str> {
        self.by_variable()
            .into_iter()
            .zip(other.by_variable())
            .filter(|((_, own), (_, others))| own.is_trusted() && !others.is_trusted())
            .map(|((variable, _), _)| variable)
            .collect()
    }

    /// Makes `variables` grant exactly this trust, whatever they granted,
    /// but for hooks: these may be trusted by Rho's setting, which the
    /// variable would outlive in the session's children. So it only loses a
    /// value that grants them, and [`HooksSaid`] says whether they are
    /// trusted.
    pub fn set_in(self, variables: &mut ClientVariables) {
        for (variable, trust) in self.by_variable() {
            match trust {
                _ if variable == TRUST_PROJECT_HOOKS_ENV => {
                    if ProjectTrust::from_env(variables.get(variable)).is_trusted() {
                        variables.remove(variable);
                    }
                }
                ProjectTrust::Trusted => variables.insert(variable.to_owned(), "1".to_owned()),
                ProjectTrust::Untrusted => variables.remove(variable),
            }
        }
    }

    /// The variables that grant any trust, in the order the struct lists the
    /// features.
    pub fn variables() -> [&'static str; 5] {
        Self::UNTRUSTED.by_variable().map(|(variable, _)| variable)
    }

    /// Each feature's trust beside the variable that grants it, in the
    /// order the struct lists them.
    fn by_variable(self) -> [(&'static str, ProjectTrust); 5] {
        // Destructured so that a new feature cannot be left out.
        let Self {
            hooks,
            agents,
            plugins,
            extensions,
            openapi,
        } = self;
        [
            (TRUST_PROJECT_HOOKS_ENV, hooks),
            (TRUST_PROJECT_AGENTS_ENV, agents),
            (TRUST_PROJECT_PLUGINS_ENV, plugins),
            (TRUST_PROJECT_EXTENSIONS_ENV, extensions),
            (TRUST_PROJECT_OPENAPI_ENV, openapi),
        ]
    }

    /// The trust this process's environment grants, for a command that acts
    /// for the terminal it runs in. A daemon session takes its client's
    /// instead (see [`crate::session_environment::SessionEnvironment`]).
    pub fn of_this_process() -> Self {
        Self::read(|name| std::env::var(name).ok())
    }
}

/// The folders whose project files (`AGENTS.md`, agents, skills, hooks,
/// prompt templates, plugins, extensions) apply to work in `cwd`, outermost
/// first: from its repository's root down to it, or `cwd` alone in no repository.
///
/// In a folder of worktrees rho made, they are those of the folder it was
/// asked for ([`ProjectFiles`]), so a session there finds what one in that
/// folder does, and nothing an agent wrote in the new one.
///
/// Where rho does not know whose files apply they are those there, which an
/// agent may have written: what runs a command from them asks
/// [`known_project_root`].
pub fn project_ancestor_dirs(cwd: &Path) -> Vec<PathBuf> {
    match project_place(cwd) {
        Place::Known(place) | Place::Unknown(place) => own_ancestor_dirs(&place),
    }
}

/// The root of the project whose files apply in `cwd`: the first of
/// [`project_ancestor_dirs`]. `None` where rho does not know whose apply
/// ([`ProjectFiles::Unknown`]).
pub fn known_project_root(cwd: &Path) -> Option<PathBuf> {
    match project_place(cwd) {
        Place::Known(place) => own_ancestor_dirs(&place).into_iter().next(),
        Place::Unknown(_) => None,
    }
}

/// Where the project files that apply in a folder are looked for.
enum Place {
    /// Those of this one apply.
    Known(PathBuf),
    /// Those of another apply, which rho can't name; this one was made from
    /// it.
    Unknown(PathBuf),
}

fn project_place(cwd: &Path) -> Place {
    let mut place = cwd.to_path_buf();
    loop {
        match project_files_of(&place) {
            // It may be in such a folder itself.
            ProjectFiles::Of(original) => place = original,
            ProjectFiles::Own => return Place::Known(place),
            ProjectFiles::Unknown => return Place::Unknown(place),
        }
    }
}

/// [`project_ancestor_dirs`] as a program that knows nothing of rho's
/// worktrees, such as another agent's, finds them from `cwd`.
pub(crate) fn own_ancestor_dirs(cwd: &Path) -> Vec<PathBuf> {
    let root = rho_git::git_root(cwd).unwrap_or(cwd);
    let mut dirs: Vec<_> = cwd
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .map(Path::to_path_buf)
        .collect();
    dirs.reverse();
    dirs
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    // Covers: project ancestor dirs run from the git root down to cwd, and are
    // just cwd outside a repository.
    // Owner: workspace root detection
    #[test]
    fn ancestor_dirs_start_at_the_git_root_or_only_cwd_outside_a_repo() {
        let repo = TempDir::new().unwrap();
        std::fs::create_dir(repo.path().join(".git")).unwrap();
        let child = repo.path().join("src/nested");
        std::fs::create_dir_all(&child).unwrap();

        let dirs = project_ancestor_dirs(&child);

        assert_eq!(
            dirs,
            vec![repo.path().to_path_buf(), repo.path().join("src"), child]
        );

        let outside = TempDir::new().unwrap();
        let child = outside.path().join("src");
        std::fs::create_dir_all(&child).unwrap();
        assert_eq!(
            project_ancestor_dirs(&child),
            vec![child],
            "outside a git worktree only cwd is returned"
        );
    }

    // Covers: each `RHO_TRUST_PROJECT_*` variable grants its own feature and
    // no other, so trusting a project's agents never activates its hooks.
    // Owner: workspace trust policy.
    #[test]
    fn each_trust_variable_grants_only_its_feature() {
        use ProjectTrust::Trusted;
        const UNTRUSTED: ProjectTrusts = ProjectTrusts::UNTRUSTED;
        let cases = [
            (
                TRUST_PROJECT_HOOKS_ENV,
                ProjectTrusts {
                    hooks: Trusted,
                    ..UNTRUSTED
                },
            ),
            (
                TRUST_PROJECT_AGENTS_ENV,
                ProjectTrusts {
                    agents: Trusted,
                    ..UNTRUSTED
                },
            ),
            (
                TRUST_PROJECT_PLUGINS_ENV,
                ProjectTrusts {
                    plugins: Trusted,
                    ..UNTRUSTED
                },
            ),
            (
                TRUST_PROJECT_EXTENSIONS_ENV,
                ProjectTrusts {
                    extensions: Trusted,
                    ..UNTRUSTED
                },
            ),
            (
                TRUST_PROJECT_OPENAPI_ENV,
                ProjectTrusts {
                    openapi: Trusted,
                    ..UNTRUSTED
                },
            ),
        ];
        for (variable, expected) in cases {
            let granted = ProjectTrusts::read(|name| (name == variable).then(|| "1".to_owned()));
            assert_eq!(granted, expected, "{variable}");
        }
    }

    // Covers: only the exact value `1` grants trust, matching the
    // RHO_TRUST_PROJECT_* family contract used by hooks, agents, and plugins.
    // Owner: workspace trust policy.
    #[test]
    fn project_trust_requires_exact_opt_in() {
        assert_eq!(ProjectTrust::from_env(Some("1")), ProjectTrust::Trusted);
        for value in [Some("0"), Some("true"), Some("yes"), Some(""), None] {
            assert_eq!(
                ProjectTrust::from_env(value),
                ProjectTrust::Untrusted,
                "{value:?}"
            );
        }
    }
}
