//! A bridge a person started by hand (`docs/bridge.md`, By hand), the only
//! bridge there is where `rho daemon bridge setup` has no service manager
//! to set one up, as on the BSDs: where other machines reach it, as it
//! recorded itself ([`super::bridge_store`]), and what a person runs to
//! start one.

/// What a person on the machine `this` runs so other machines reach it,
/// where rho can't set a bridge up as a service.
pub(crate) fn guidance(this: &str) -> String {
    format!(
        "no bridge on {this} serves other machines, and rho can't set one up as a service on its OS; on {this}, run `rho daemon serve --http <its Tailscale or NetBird address>:8766` and keep it running, as https://matthewyjiang.github.io/rho/bridge#by-hand says (a bridge on loopback serves {this} alone)"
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
