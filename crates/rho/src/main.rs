// Match the startup type-layout recursion limit in `lib.rs`.
#![recursion_limit = "256"]

use std::process::ExitCode;

use clap::Parser;
use rho_coding_agent::{run, runtime, AutomationExit, AutomationInterrupted, Cli};

fn main() -> ExitCode {
    // Before the runtime, whose threads would count in the command's limits.
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    use rho_coding_agent::tools_lib::sandbox;
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    if std::env::args_os().nth(1).as_deref() == Some(sandbox::HELPER.as_ref()) {
        return sandbox::helper().into();
    }
    #[cfg(unix)]
    if std::env::args_os().next().as_deref() == Some("rho-process-v1".as_ref()) {
        return rho_coding_agent::process_helper();
    }
    rho_providers::set_rho_version(env!("CARGO_PKG_VERSION"))
        .expect("provider version must be configured before provider initialization");
    rho_providers::ensure_rustls_ring_provider();

    let cli = Cli::parse();
    let runtime = runtime(&cli).expect("the async runtime starts");
    let result = runtime.block_on(run(cli));
    rho_coding_agent::shutdown_runtime(runtime);
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let exit_code = error
                .downcast_ref::<AutomationExit>()
                .map(AutomationExit::exit_code)
                .or_else(|| {
                    error
                        .downcast_ref::<AutomationInterrupted>()
                        .map(AutomationInterrupted::exit_code)
                })
                .unwrap_or(1);
            eprintln!("Error: {error:#}");
            ExitCode::from(exit_code)
        }
    }
}
