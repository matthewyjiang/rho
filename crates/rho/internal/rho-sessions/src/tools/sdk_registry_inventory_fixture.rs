use super::{
    AdvisorSessionStore, AppToolSet, Config, DelegationConfig, RuntimeDiagnostics, ToolSetOptions,
};
use std::{future::Future, pin::Pin, sync::Arc};
struct RegistryWorkflowService;

impl super::super::workflow::WorkflowToolService for RegistryWorkflowService {
    fn execute<'a>(
        &'a self,
        _request: super::super::workflow::WorkflowToolRequest,
        _context: &'a rho_sdk::tool::ToolContext,
    ) -> Pin<
        Box<
            dyn Future<
                    Output = Result<
                        super::super::workflow::WorkflowToolResult,
                        rho_sdk::tool::ToolError,
                    >,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async {
            Ok(super::super::workflow::WorkflowToolResult::Validate {
                valid: true,
                diagnostics: Vec::new(),
            })
        })
    }
}

/// A tool set with every opt-in tool on, over the built-in agents, and the
/// config it was built from.
pub fn every_tool(
    host: super::SessionHost,
    root: &std::path::Path,
    edit_tool: crate::config::EditTool,
) -> (Config, AppToolSet) {
    let config = Config {
        edit_tool,
        // Every opt-in browser tool, so the registry holds them all.
        browser: crate::browser::config::BrowserConfig {
            javascript_exec: true,
            upload_dir: Some(root.to_owned()),
            ..Default::default()
        },
        ..Config::with_test_model()
    };
    let options = ToolSetOptions::default()
        .advisor(AdvisorSessionStore::new())
        .delegation(DelegationConfig::new(
            root.to_owned(),
            root.join("config.toml"),
            Some(Arc::new(
                crate::agent::AgentCatalog::from_sources(Default::default()).unwrap(),
            )),
            crate::app::subagent_pool::SubagentPool::Own,
        ))
        .workflow(Arc::new(RegistryWorkflowService))
        .triggers(Some(
            crate::app::triggers::test_support::triggers_in(root)
                .inbox(rho_protocol::SessionId::new("home")),
        ))
        // A daemon's browser, which starts nothing until a tool runs.
        .browser(crate::browser::Browsers::session(
            crate::browser::Browsers::for_daemon(
                root,
                Box::new(|| Box::pin(async { Default::default() })),
            )
            .as_ref(),
            &rho_sdk::SessionId::new(),
        ));
    let mut tools = AppToolSet::new(
        host,
        &config,
        RuntimeDiagnostics::new(&config, crate::usage::Ledger::Disabled),
        options,
    )
    .with_plan_exit_host(&config);
    tools.set_plan_exit_registered(rho_other_agents::permission::PermissionMode::Plan);
    // Advisor mode is off by default; the registry still owns the name.
    tools.set_advisor_registered(true);
    (config, tools)
}
