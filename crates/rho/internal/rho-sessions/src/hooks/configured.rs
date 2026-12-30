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
    catalog::{spawn_contract, HooksFileOutcome, HooksFileRead},
    config::ParsedHooks,
    diagnostics::{contract, missing_hook},
    HookConfigError,
};
use crate::workspace::ProjectTrust;
use rho_other_agents::paths::without_verbatim_prefix;

/// The user's hooks file under `rho_home`, then, given `project_root`, the
/// project's, loaded only under `trust` as a session loads it, which it is
/// listed with. Each is listed whether or not it exists, by the path people
/// write: a project root comes from a canonical workspace, so verbatim
/// (`\\?\C:\…`) on Windows.
pub(crate) fn configured_files(
    rho_home: Option<&Path>,
    project_root: Option<&Path>,
    trust: ProjectTrust,
) -> Vec<HooksFile> {
    // The user's file always loads, so only the project's carries a trust.
    let listed_trust = match trust {
        ProjectTrust::Trusted => HooksProjectTrust::Trusted,
        ProjectTrust::Untrusted => HooksProjectTrust::Untrusted,
    };
    let user = rho_home.map(|home| (HooksFileScope::User, None, HooksFileRead::user(home)));
    let project = project_root.map(|root| {
        (
            HooksFileScope::Project,
            Some(listed_trust),
            HooksFileRead::project(root, trust),
        )
    });
    user.into_iter()
        .chain(project)
        .map(|(scope, trust, mut file)| {
            file.path = without_verbatim_prefix(file.path);
            (scope, trust, file)
        })
        .map(|(scope, trust, file)| {
            let listed = listed(scope, file);
            match trust {
                Some(trust) => listed.with_trust(trust),
                None => listed,
            }
        })
        .collect()
}

/// `file` as `rho/hooks/list` lists it. An error leaves out the path, which
/// the listing gives on its own, as the session hooks report does.
fn listed(scope: HooksFileScope, file: HooksFileRead) -> HooksFile {
    let (status, hooks, wrong) = match file.outcome {
        HooksFileOutcome::Absent => (HooksFileStatus::Absent, Vec::new(), Vec::new()),
        HooksFileOutcome::Loaded(ParsedHooks { hooks, wrong }) => {
            let hooks = hooks
                .iter()
                .map(|hook| {
                    let status = match hook.enabled {
                        true => HookStatus::Active,
                        false => HookStatus::Off,
                    };
                    contract(&spawn_contract(hook), status)
                })
                .collect();
            (HooksFileStatus::Loaded, hooks, wrong)
        }
        // Untrusted wins over a hook's own `enabled`.
        HooksFileOutcome::Untrusted { definitions, error } => (
            HooksFileStatus::Untrusted {
                error: error.as_ref().map(HookConfigError::detail),
            },
            definitions
                .iter()
                .map(|hook| contract(&spawn_contract(hook), HookStatus::Untrusted))
                .collect(),
            Vec::new(),
        ),
        HooksFileOutcome::Invalid(error) => (
            HooksFileStatus::Invalid {
                error: error.detail(),
            },
            Vec::new(),
            Vec::new(),
        ),
    };
    HooksFile::new(file.path, scope, status, hooks)
        .with_missing(wrong.iter().map(missing_hook).collect())
}

#[cfg(test)]
#[path = "configured_tests.rs"]
mod tests;
