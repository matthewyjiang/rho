//! CLI handler for `rho doctor`.
//!
//! Runs the same checks as the interactive `/doctor` overlay without a TUI.
//! Root `--provider`/`--model`/`--auth`/`--reasoning` apply in memory so the
//! report matches `rho --provider X run`. Probes run concurrently under one
//! deadline so a hung endpoint cannot stall the report. The daemon probe asks
//! the running daemon, never one this starts.

use std::{sync::Arc, time::Duration};

use rho_providers::credentials::{available_auth_modes, CredentialStore};
use serde::Serialize;

use crate::{
    cli::Cli,
    doctor::{
        build_report, plan_probes, probe_checks, run_probe, text_report, DoctorInputs, DoctorMcp,
        DoctorProbeGate, DoctorProbeId, DoctorProbeOutcome, DoctorReport, DoctorSection,
        DoctorSummary, HerdrProbe,
    },
};
use rho_herdr::HerdrReporter;
use rho_sessions::app::config_repository::ConfigRepository;
use rho_sessions::{
    credential_store::AppCredentialStore,
    plugins,
    tools::mcp::{McpLoadMode, McpSessionReport},
};

/// Wall-clock budget for every probe together. Longer than the Claude probe
/// timeout so a slow binary reports its own error instead of `timed out`.
const PROBE_DEADLINE: Duration = Duration::from_secs(20);

pub(super) async fn run(json: bool, cli: &Cli) -> anyhow::Result<()> {
    let config_repository = ConfigRepository::new(cli.config.clone());
    let mut config = config_repository.load()?;
    // Register every [providers.custom.*] name before the checks read the
    // provider list. Early dispatch runs before `prepare_startup` does it.
    config.providers.activate()?;
    let config_path = config_repository.absolute_path()?;
    // The store defaults to the OS backend when unset. A store that cannot be
    // opened is reported by the authentication rows instead of aborting.
    if let Err(error) =
        rho_sessions::credential_store::initialize_from_config(&mut config, &config_path)
    {
        eprintln!("warning: credential store not initialized: {error:#}");
    }
    let store: Arc<dyn CredentialStore> = Arc::new(AppCredentialStore);
    // Best-effort, matching `prepare_startup`. A down host must not abort the
    // report; `selected_model_check` already surfaces an empty cache as Fail.
    if let Err(error) = super::cli_config::refresh_model_cache(cli, &config, store.as_ref()).await {
        eprintln!("warning: could not refresh model list: {error:#}");
    }
    let without_model = apply_doctor_overrides(&mut config, cli, store.as_ref())?;
    // Doctor reports on the provider the flags named even when they set up
    // no model; with neither, it names none.
    let (provider, model, auth) = match (&config.conversation_model, &without_model) {
        (Some(chosen), _) => (
            chosen.provider.as_str(),
            chosen.model.as_str(),
            chosen.auth.as_str(),
        ),
        (None, Some(named)) => (named.provider.as_str(), "", named.auth.as_str()),
        (None, None) => ("", "", ""),
    };

    let cwd = std::env::current_dir()?;
    let home = rho_other_agents::paths::home_dir();
    let rho_home = rho_other_agents::paths::rho_dir()?;
    // One discovery feeds both the MCP inventory and the plugin row so the
    // report matches what a session would load.
    let discovery = plugins::discover_with_trust(
        &cwd,
        home.as_deref(),
        Some(&rho_home),
        rho_sessions::workspace::ProjectTrusts::of_this_process().plugins,
    );
    plugins::log(&discovery.report);
    let mut mcp_config = config.mcp.clone();
    mcp_config.merge(discovery.mcp);
    let mcp_report = McpSessionReport::from_config_unloaded(&mcp_config, McpLoadMode::Native);

    let available_auths = available_auth_modes(store.as_ref());
    let clipboard = crate::clipboard::doctor_report();
    let probes = plan_probes(&config, provider, DoctorProbeGate::Live);
    let mut report = build_report(DoctorInputs {
        provider,
        model,
        auth,
        available_auths: &available_auths,
        credential_store: store.as_ref(),
        config_path: &config_path,
        home: home.as_deref(),
        session_root: &rho_home.join("sessions"),
        herdr: HerdrProbe::from_reporter(&HerdrReporter::from_env()),
        clipboard: &clipboard,
        mcp: DoctorMcp::Summary(mcp_report.summary()),
        plugins_report: &discovery.report,
        permission_classifier: config
            .internal_agent_model(rho_sessions::config::agent_keys::PERMISSION_CLASSIFIER_AGENT_ID)
            .and_then(rho_sessions::config::InternalAgentModelConfig::rho),
        permission_screen: config
            .internal_agent_model(rho_sessions::config::agent_keys::DECISION_SCREEN_ID),
        rtk_enabled: config.rtk,
        probes: &probes,
    });
    let handles = probes
        .into_iter()
        .map(|id| (id.clone(), tokio::spawn(run_probe(id, store.clone()))))
        .collect();
    for outcome in collect_probes(handles, PROBE_DEADLINE).await {
        report.replace_checks(probe_checks(&outcome, provider));
    }
    if config.conversation_model.is_none() {
        report.replace_checks(vec![crate::doctor::model_not_set_up_check()]);
    }

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&DoctorDocument::new(&report))?
        );
    } else {
        print!("{}", text_report::render(&report));
    }
    let failing = report.summary().fail;
    if failing > 0 {
        anyhow::bail!(
            "{failing} check{} failing",
            if failing == 1 { "" } else { "s" }
        );
    }
    Ok(())
}

/// Honor root `--provider`/`--model`/`--auth`/`--reasoning` without aborting
/// when the target host has no cached models. Persistence stays with `--save`
/// in `prepare_startup`; doctor never writes.
fn apply_doctor_overrides(
    config: &mut rho_sessions::config::Config,
    cli: &Cli,
    store: &dyn CredentialStore,
) -> anyhow::Result<Option<super::cli_config::ProviderWithoutModel>> {
    let without_model =
        super::cli_config::apply_overrides_allowing_empty_cache(config, cli, store)?;
    rho_sessions::app::agent_binding::settlement::normalize_reasoning(
        config,
        if cli.reasoning.is_some() {
            rho_providers::model::ReasoningRequestSource::Explicit
        } else {
            rho_providers::model::ReasoningRequestSource::PersistedOrDefault
        },
    )?;
    Ok(without_model)
}

/// Collect every spawned probe under one shared deadline. A probe that
/// outlives it is aborted and reported as timed out.
async fn collect_probes(
    handles: Vec<(DoctorProbeId, tokio::task::JoinHandle<DoctorProbeOutcome>)>,
    deadline: Duration,
) -> Vec<DoctorProbeOutcome> {
    let deadline = tokio::time::Instant::now() + deadline;
    let mut outcomes = Vec::with_capacity(handles.len());
    for (id, mut handle) in handles {
        outcomes.push(match tokio::time::timeout_at(deadline, &mut handle).await {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(_)) => DoctorProbeOutcome::Failed(id),
            Err(_) => {
                handle.abort();
                DoctorProbeOutcome::TimedOut(id)
            }
        });
    }
    outcomes
}

#[derive(Serialize)]
struct DoctorDocument<'a> {
    summary: DoctorSummary,
    sections: &'a [DoctorSection],
}

impl<'a> DoctorDocument<'a> {
    fn new(report: &'a DoctorReport) -> Self {
        Self {
            summary: report.summary(),
            sections: &report.sections,
        }
    }
}

#[cfg(test)]
#[path = "doctor_cli_tests.rs"]
mod tests;
