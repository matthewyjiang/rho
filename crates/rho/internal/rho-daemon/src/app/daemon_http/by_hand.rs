//! A bridge without a service (`docs/bridge.md`, By hand), the only kind
//! there is where `rho daemon bridge setup` has no service manager, as on
//! the BSDs: where other machines reach it, as it
//! recorded itself ([`super::bridge_store`]), and what a person runs to
//! start one.

/// What a person on the machine `this` runs so other machines reach it,
/// where rho can't set a bridge up as a service.
pub(crate) fn guidance(this: &str) -> String {
    format!(
        "no bridge on {this} is reachable from other machines (a loopback bridge serves {this} alone), and rho can't install a service on this OS; on {this}, run `rho daemon bridge setup --no-service` and keep `rho daemon run` running; see https://matthewyjiang.github.io/rho/bridge#by-hand"
    )
}

/// Where other machines reach the running bridge on `rho_home`, as
/// [`super::bridge_store::Recorded::reachable`] says; `None` while no
/// running bridge recorded an address they reach.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(super) fn reachable(
    rho_home: &std::path::Path,
) -> anyhow::Result<Option<std::net::SocketAddr>> {
    Ok(super::bridge_store::running_on(rho_home)?.and_then(|running| running.reachable()))
}
