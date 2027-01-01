//! Rho's terminal UI, and what the commands that talk to a terminal share with
//! it: reading keys, the clipboard, the person's editor, the setup report, the
//! changelog and transcript files.

// Nested startup futures have exceeded rustc's default 128-query layout limit.
#![recursion_limit = "256"]

mod changelog;
mod clipboard;
mod doctor;
mod export;
mod external_editor;
mod terminal_input;
mod tui;

pub use clipboard::doctor_report as clipboard_doctor_report;
pub use doctor::{
    build_report, model_not_set_up_check, plan_probes, probe_checks, run_probe, text_report,
    DoctorInputs, DoctorMcp, DoctorProbeGate, DoctorProbeId, DoctorProbeOutcome, DoctorReport,
    DoctorSection, DoctorSummary, HerdrProbe,
};
#[cfg(any(test, feature = "test-support"))]
pub use doctor::{DoctorCheck, DoctorCheckId, DoctorStatus};
pub use export::{write_session_export, ExportFormat, ExportWriteOptions};
#[cfg(unix)]
pub use external_editor::unix_suspended_child_signals::SuspendedChildSignalGuard;
pub use external_editor::{editor_command, resolve_editor};
pub use terminal_input::inline_prompt_input::InlinePromptInput;
#[cfg(debug_assertions)]
pub use tui::seed_matrix_model_cache;
pub use tui::workflow::RunnerTuiAdapter;
#[cfg(debug_assertions)]
pub use tui::workflow::{show_workflow_matrix, MatrixWorkflowStart};
pub use tui::{
    model_prompt_picker, pick_config, print_exit_report, run, spawn_syntax_warmup,
    ApplicationServices, ConfigChoice, DaemonLaunch, DaemonSession, IconScreen, InitialSettings,
    LaunchChange, ResumeLaunchOptions, RuntimeModelView, SessionBootstrap, SetupEntry,
    TerminalScreen, TuiBootstrap, TuiSettings,
};
#[cfg(any(test, feature = "test-support"))]
pub use tui::{resume_argv, ResumeSelection};
