//! The rows of `rho daemon status` on where the daemon listens itself.

use rho_protocol::{NetworkAddress, NetworkService, NetworkStatus};

/// The rows, each on a line of its own; empty for a daemon that was not set
/// to listen.
pub(crate) fn rows(network: Option<&NetworkStatus>) -> String {
    let Some(network) = network else {
        return String::new();
    };
    network
        .problem
        .iter()
        .map(|problem| format!("not listening: {problem}"))
        .chain(network.addresses.iter().map(address))
        .enumerate()
        .map(|(at, row)| {
            let label = if at == 0 { "network" } else { "" };
            format!("\n  {label:<12} {row}")
        })
        .collect()
}

fn address(address: &NetworkAddress) -> String {
    let serves: Vec<&str> = address
        .serves
        .iter()
        .map(|service| match service {
            NetworkService::Bridge => "bridge",
            NetworkService::Mcp => "mcp",
            _ => "something this rho does not know",
        })
        .collect();
    let listening = if address.listening {
        "listening"
    } else {
        "not listening"
    };
    let problem = match &address.problem {
        None => String::new(),
        Some(problem) if address.listening => format!(", but {problem}"),
        Some(problem) => format!(": {problem}"),
    };
    format!(
        "{} ({}) {listening}{problem}",
        address.address,
        serves.join(", ")
    )
}
