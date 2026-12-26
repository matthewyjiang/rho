// Match the startup type-layout recursion limit in `lib.rs`.
#![recursion_limit = "256"]

use std::process::ExitCode;

use clap::Parser;
use rho_coding_agent::{run, runtime, AutomationExit, AutomationInterrupted, Cli};

fn main() -> ExitCode {
    rho_providers::set_rho_version(env!("CARGO_PKG_VERSION"))
        .expect("provider version must be configured before provider initialization");
    rho_providers::ensure_rustls_ring_provider();

    let cli = Cli::parse();
    let runtime = runtime(&cli).expect("the async runtime starts");
    let result = runtime.block_on(run(cli));
    if result
        .as_ref()
        .is_err_and(|error| error.is::<tokio::time::error::Elapsed>())
    {
        runtime.shutdown_background();
    }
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
