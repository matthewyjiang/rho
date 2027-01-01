//! Local setup diagnostics shared by `/doctor` and `rho doctor`.
//!
//! [`build_report`] runs the instant checks and inserts placeholder rows for
//! the probes a host plans to run. The host then spawns [`run_probe`] for each
//! id and feeds [`probe_checks`] back through [`DoctorReport::replace_checks`].

mod checks;
mod daemon;
mod daemon_observe;
mod daemon_store;
mod probes;
mod report;
pub mod text_report;

use std::path::Path;

use rho_providers::{auth::login_dispatch::ProviderAuthentication, credentials::CredentialStore};

pub(crate) use checks::mcp_check;
pub use checks::{model_not_set_up_check, HerdrProbe};
pub use probes::{
    plan_probes, probe_checks, run_probe, DoctorProbeGate, DoctorProbeId, DoctorProbeOutcome,
};
pub use report::{
    DoctorCheck, DoctorCheckId, DoctorReport, DoctorSection, DoctorStatus, DoctorSummary,
};

use rho_protocol::SessionMcpInventoryAnswer;

use crate::clipboard::ClipboardDoctorReport;
use rho_sessions::{
    config::{resolve_document, ConfigDocument, InternalAgentModelConfig, RhoInternalAgentModel},
    plugins::PluginLoadReport,
    prompt::model_prompts::{ModelPromptCatalog, NamedModel},
    tools::mcp::McpSessionSummary,
};

/// The session's MCP servers, as the MCP row reports them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DoctorMcp {
    Summary(McpSessionSummary),
    /// A daemon session's servers, still on their way. The host replaces
    /// the row with [`mcp_check`] through [`DoctorReport::replace_checks`]
    /// once they arrive.
    Reading,
    /// Why a daemon session's servers could not be read, as the whole
    /// hint: the host's error already names what failed.
    Unreadable(String),
}

impl DoctorMcp {
    /// The answer to a read of a daemon session's inventory.
    pub(crate) fn of_inventory(inventory: Result<&SessionMcpInventoryAnswer, &str>) -> Self {
        match inventory {
            Ok(inventory) => McpSessionSummary::of_inventory(inventory).map_or_else(
                || {
                    Self::Unreadable(
                        "the daemon reports an MCP mode this client does not know".into(),
                    )
                },
                Self::Summary,
            ),
            Err(error) => Self::Unreadable(error.to_owned()),
        }
    }
}

/// Everything the instant checks need, borrowed from the host.
pub struct DoctorInputs<'a> {
    pub provider: &'a str,
    pub model: &'a str,
    pub auth: &'a str,
    pub available_auths: &'a [String],
    pub credential_store: &'a dyn CredentialStore,
    pub config_path: &'a Path,
    /// The person's home, whose model prompt files are checked.
    pub home: Option<&'a Path>,
    pub session_root: &'a Path,
    pub herdr: HerdrProbe,
    pub clipboard: &'a ClipboardDoctorReport,
    pub mcp: DoctorMcp,
    pub plugins_report: &'a PluginLoadReport,
    /// The model Auto's classifier runs on, when one is chosen.
    pub permission_classifier: Option<&'a RhoInternalAgentModel>,
    /// The permission screen's configured model, when it is not the classifier's.
    pub permission_screen: Option<&'a InternalAgentModelConfig>,
    /// Probes the host will run, rendered as `Checking` rows until they finish.
    pub probes: &'a [DoctorProbeId],
}

pub fn build_report(inputs: DoctorInputs<'_>) -> DoctorReport {
    let document = ConfigDocument::read(inputs.config_path).ok();
    let providers = document
        .as_ref()
        .and_then(|doc| resolve_document(doc).ok())
        .map(|(config, _)| config.providers)
        .unwrap_or_default();
    let mut rows = checks::authentication_checks(
        inputs.credential_store,
        inputs.provider,
        inputs.auth,
        &ProviderAuthentication::has_environment_override,
        &|auth| providers.awaits_config_login(auth),
    );
    for probe in inputs.probes {
        rows.extend(probes::placeholder_checks(probe));
    }
    rows.extend(checks::cache_checks());
    rows.push(checks::selected_model_check(
        inputs.provider,
        inputs.model,
        inputs.auth,
        inputs.available_auths,
    ));
    rows.extend(inputs.permission_classifier.map(|model| {
        checks::permission_classifier_check(model, &providers, inputs.credential_store)
    }));
    rows.extend(
        inputs
            .permission_screen
            .map(checks::permission_screen_check),
    );
    rows.push(checks::herdr_check(inputs.herdr));
    rows.push(checks::path_check(
        DoctorCheckId::ConfigPath,
        "Configuration",
        inputs.config_path,
        checks::PathKind::File,
    ));
    rows.extend(inputs.home.map(|home| {
        checks::model_prompts_check(
            ModelPromptCatalog::read(home),
            &NamedModel {
                provider: inputs.provider.to_owned(),
                model: inputs.model.to_owned(),
            },
        )
    }));
    rows.push(checks::path_check(
        DoctorCheckId::SessionRoot,
        "Sessions",
        inputs.session_root,
        checks::PathKind::Directory,
    ));
    rows.extend(checks::clipboard_checks(inputs.clipboard));
    rows.push(checks::mcp_check(&inputs.mcp));
    rows.push(checks::plugins_check(inputs.plugins_report));
    if document.is_some_and(|doc| doc.get("behavior.rtk").is_some()) {
        rows.push(DoctorCheck::new(
            DoctorCheckId::Rtk,
            "RTK",
            DoctorStatus::Info,
            "now an extension; [behavior].rtk is ignored: https://matthewyjiang.github.io/rho/integrations/rtk",
        ));
    }
    DoctorReport::from_checks(rows)
}

fn plural_suffix(count: usize) -> &'static str {
    if count == 1 {
        ""
    } else {
        "s"
    }
}
