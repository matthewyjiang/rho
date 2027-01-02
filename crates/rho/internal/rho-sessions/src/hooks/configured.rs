//! The hooks files a session would load, each read on its own, for
//! `rho/hooks/list`: a settings view of what is configured, with no
//! session, runtime, or activity.
//!
//! Each file is read as [`HookCatalog::discover`](super::HookCatalog::discover)
//! reads it ([`HooksFileRead`]), with its wrong entries beside the hooks that
//! load.

use std::path::Path;

use rho_protocol::{HookStatus, HooksFile, HooksFileScope, HooksFileStatus, HooksProjectTrust};

use super::{
    catalog::{spawn_contract, HooksFileContents, HooksFileRead},
    config::ParsedHooks,
    diagnostics::{contract, missing_hook},
    HookConfigError,
};
use crate::workspace::ProjectTrust;
use rho_other_agents::paths::without_verbatim_prefix;

/// The user's hooks file under `rho_home`, then, given `project_root`, the
/// project's, which a session loads only under `trust`, which it is listed
/// with. Each is listed whether or not it exists, by the path people
/// write: a project root comes from a canonical workspace, so verbatim
/// (`\\?\C:\…`) on Windows.
pub(crate) fn configured_files(
    rho_home: Option<&Path>,
    project_root: Option<&Path>,
    trust: ProjectTrust,
) -> Vec<HooksFile> {
    let trusted = match trust {
        ProjectTrust::Trusted => HooksProjectTrust::Trusted,
        ProjectTrust::Untrusted => HooksProjectTrust::Untrusted,
    };
    let user = rho_home.map(|home| (HooksFileScope::User, HooksFileRead::user(home)));
    let project = project_root.map(|root| {
        (
            HooksFileScope::Project { trust: trusted },
            HooksFileRead::project(root, trust),
        )
    });
    user.into_iter()
        .chain(project)
        .map(|(scope, file)| listed(scope, file))
        .collect()
}

/// `file` as `rho/hooks/list` lists it. An error leaves out the path, which
/// the listing gives on its own, as the session hooks report does.
fn listed(scope: HooksFileScope, file: HooksFileRead) -> HooksFile {
    let (status, hooks, wrong) = match file.contents {
        HooksFileContents::Absent => (HooksFileStatus::Absent, Vec::new(), Vec::new()),
        HooksFileContents::Hooks(ParsedHooks { hooks, wrong }) => {
            let status = |enabled| match (file.trust, enabled) {
                // Untrusted wins over a hook's own `enabled`.
                (ProjectTrust::Untrusted, _) => HookStatus::Untrusted,
                (ProjectTrust::Trusted, true) => HookStatus::Active,
                (ProjectTrust::Trusted, false) => HookStatus::Off,
            };
            let hooks = hooks
                .iter()
                .map(|hook| contract(&spawn_contract(hook), status(hook.enabled)))
                .collect();
            (HooksFileStatus::Valid, hooks, wrong)
        }
        HooksFileContents::Invalid(error) => (
            HooksFileStatus::Invalid {
                error: error.detail(),
            },
            Vec::new(),
            Vec::new(),
        ),
    };
    HooksFile::new(without_verbatim_prefix(file.path), scope, status, hooks)
        .with_missing(wrong.iter().map(missing_hook).collect())
}

#[cfg(test)]
#[path = "configured_tests.rs"]
mod tests;
