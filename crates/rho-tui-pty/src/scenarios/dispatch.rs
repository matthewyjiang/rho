//! Dispatch scenarios that need a custom multi-session runner.

use anyhow::Result;

use crate::scenario::{ScenarioOutcome, ScenarioRunner};

use super::{
    all_scenarios, calibrated_context, continue_latest, minimal_mode, resume_scrollback, workflow,
};

pub fn run_named(runner: &ScenarioRunner, name: &str) -> Result<ScenarioOutcome> {
    let scenario = all_scenarios()
        .iter()
        .find(|scenario| scenario.id == name)
        .ok_or_else(|| anyhow::anyhow!("unknown scenario '{name}'"))?;
    if calibrated_context::owns(name) {
        return calibrated_context::run(runner, scenario);
    }
    if name == super::child_sessions::SCENARIO.id {
        return super::child_sessions::run(runner);
    }
    if workflow::is_workflow_scenario(name) {
        return workflow::run(runner, name);
    }
    #[cfg(unix)]
    if name == super::daemon_handoff_gate::SCENARIO.id {
        return super::daemon_handoff_gate::run_handoff_gate(runner);
    }
    #[cfg(unix)]
    if name == super::daemon_handoff_confirm::LAUNCH_SCENARIO.id {
        return super::daemon_handoff_confirm::run_launch(runner);
    }
    if resume_scrollback::is_resume_scrollback_scenario(name) {
        return resume_scrollback::run_resume_scrollback(runner);
    }
    if minimal_mode::is_minimal_mode_scenario(name) {
        return minimal_mode::run_minimal_mode(runner);
    }
    if continue_latest::is_continue_latest_scenario(name) {
        return continue_latest::run_continue_latest(runner);
    }
    #[cfg(unix)]
    if super::daemon_resume::is_daemon_resume_scenario(name) {
        return super::daemon_resume::run_daemon_resume(runner);
    }
    #[cfg(unix)]
    if name == super::pre_tree_session::SCENARIO.id {
        return super::pre_tree_session::run(runner);
    }
    #[cfg(unix)]
    if name == super::daemon_login::SCENARIO.id {
        return super::daemon_login::run(runner);
    }
    #[cfg(unix)]
    if name == super::daemon_mcp_login::SCENARIO.id {
        return super::daemon_mcp_login::run(runner);
    }
    if name == super::daemon_mcp_marks::SCENARIO.id {
        return super::daemon_mcp_marks::run(runner);
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if name == super::daemon_workflow_hold::SCENARIO.id {
        return super::daemon_workflow_hold::run(runner);
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if name == super::daemon_workflow::SCENARIO.id {
        return super::daemon_workflow::run(runner);
    }
    #[cfg(unix)]
    if name == super::daemon_rewind::SCENARIO.id {
        return super::daemon_rewind::run(runner);
    }
    #[cfg(unix)]
    if name == super::daemon_tree::SCENARIO.id {
        return super::daemon_tree::run(runner);
    }
    #[cfg(unix)]
    if name == super::daemon_reports::SCENARIO.id {
        return super::daemon_reports::run(runner);
    }
    #[cfg(unix)]
    if name == super::hooks_trust::SCENARIO.id {
        return super::hooks_trust::run(runner);
    }
    #[cfg(unix)]
    if name == super::pull_request_status::AT_LAUNCH.id {
        return super::pull_request_status::run_at_launch(runner);
    }
    if name == super::remember::REFUSED_SCENARIO.id {
        return super::remember::run_refused(runner);
    }
    #[cfg(unix)]
    if name == super::daemon_context::SCENARIO.id {
        return super::daemon_context::run(runner);
    }
    #[cfg(unix)]
    if name == super::daemon_switch::SCENARIO.id {
        return super::daemon_switch::run(runner);
    }
    if name == super::daemon_queue::SCENARIO.id {
        return super::daemon_queue::run(runner);
    }
    #[cfg(unix)]
    if name == super::daemon_queue_stop::SCENARIO.id {
        return super::daemon_queue_stop::run(runner);
    }
    #[cfg(unix)]
    if name == super::surface_unsent::SCENARIO.id {
        return super::surface_unsent::run(runner);
    }
    #[cfg(unix)]
    if name == super::daemon_leave::SCENARIO.id {
        return super::daemon_leave::run(runner);
    }
    #[cfg(unix)]
    if name == super::daemon_lazy_session::SCENARIO.id {
        return super::daemon_lazy_session::run(runner);
    }
    if name == super::daemon_new_session_config::SCENARIO.id {
        return super::daemon_new_session_config::run(runner);
    }
    if name == super::turn_ends::SCENARIO.id {
        return super::turn_ends::run(runner);
    }
    if name == super::daemon_detach::SCENARIO.id {
        return super::daemon_detach::run(runner);
    }
    #[cfg(unix)]
    if name == super::daemon_restart_mcp::SCENARIO.id {
        return super::daemon_restart_mcp::run(runner);
    }
    #[cfg(unix)]
    if name == super::keep_warm::KEEP_WARM_DAEMON_GONE_SCENARIO.id {
        return super::keep_warm::run_daemon_gone(runner);
    }
    #[cfg(unix)]
    if name == super::daemon_restart::SCENARIO.id {
        return super::daemon_restart::run(runner);
    }
    if name == super::daemon_stop::SCENARIO.id {
        return super::daemon_stop::run(runner);
    }
    #[cfg(unix)]
    if name == super::message_origins::SCENARIO.id {
        return super::message_origins::run(runner);
    }
    #[cfg(unix)]
    if name == super::daemon_build_skew::SCENARIO.id {
        return super::daemon_build_skew::run(runner);
    }
    #[cfg(unix)]
    if name == super::daemon_sessions_list::SCENARIO.id {
        return super::daemon_sessions_list::run(runner);
    }
    #[cfg(unix)]
    if name == super::daemon_sessions_problems::STOPPED_SCENARIO.id {
        return super::daemon_sessions_problems::run_stopped(runner);
    }
    #[cfg(unix)]
    if name == super::daemon_mcp::SCENARIO.id {
        return super::daemon_mcp::run(runner);
    }
    #[cfg(unix)]
    if name == super::daemon_mcp_owner::SCENARIO.id {
        return super::daemon_mcp_owner::run(runner);
    }
    #[cfg(unix)]
    if name == super::daemon_doctor::SCENARIO.id {
        return super::daemon_doctor::run(runner);
    }
    runner.run(scenario)
}
