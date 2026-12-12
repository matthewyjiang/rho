// Match the startup type-layout recursion limit in `lib.rs`.
#![recursion_limit = "256"]

use std::process::ExitCode;

use clap::Parser;
use rho_coding_agent::{run, AutomationExit, AutomationInterrupted, Cli};

#[tokio::main]
async fn main() -> ExitCode {
    rho_providers::set_rho_version(env!("CARGO_PKG_VERSION"))
        .expect("provider version must be configured before provider initialization");
    rho_providers::ensure_rustls_ring_provider();

    let result = run(Cli::parse()).await;
    #[cfg(all(target_os = "macos", target_arch = "aarch64", debug_assertions))]
    if let Some(owner) = std::env::var_os("RHO_TEST_OWNER_LOCK") {
        use std::io::Write;
        let profile = std::path::PathBuf::from(owner).with_file_name("mcp-shutdown-profile");
        if let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(profile) {
            let _ = writeln!(file, "pid={} async-run-returned", std::process::id());
        }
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
