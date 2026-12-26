// Match the startup type-layout recursion limit in `lib.rs`.
#![recursion_limit = "256"]

use std::process::ExitCode;

use clap::Parser;
use rho_coding_agent::{run, AutomationExit, AutomationInterrupted, Cli};

fn main() -> ExitCode {
    // Before the runtime starts its threads.
    rho_coding_agent::take_service_variable();
    run_to_exit()
}

#[tokio::main]
async fn run_to_exit() -> ExitCode {
    rho_providers::set_rho_version(env!("CARGO_PKG_VERSION"))
        .expect("provider version must be configured before provider initialization");
    rho_providers::ensure_rustls_ring_provider();

    match run(Cli::parse()).await {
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
