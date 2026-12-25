//! The bridge's side of `rho/device/pair` and `rho/mesh/link_code`: where
//! a new device or another machine reaches the bridge, and minting the
//! one-time code it redeems there ([`PairingCodeSet`]).

use rho_protocol::{BridgeUrl, CodePairing, DaemonId, DaemonIdentity};
use rho_providers::credentials::CredentialStore;

use super::{
    device_origins::{DeviceOrigins, Vouch},
    pairing_codes::{DeviceName, PairingCodeSet},
};
use crate::app::{mcp_server::token_store, mesh::identity};

/// What a code is minted for.
#[derive(Debug)]
pub(crate) enum Minting {
    /// Pairing a device, whose token is named as it says.
    Device(DeviceName),
    /// Linking another machine with this daemon, which the string names.
    Link(DaemonIdentity),
    /// Linking with this daemon, which the string names, the machine of
    /// daemon id `machine` alone, which a linked machine vouched for.
    VouchedLink {
        this: DaemonIdentity,
        machine: DaemonId,
    },
    /// Pairing a device a linked machine vouched for, which names itself.
    Vouched(Vouch),
}

/// A pairing, minted.
#[derive(Debug)]
pub(crate) struct Paired {
    /// The version-2 pairing string's contents, code included.
    pub(crate) pairing: CodePairing,
    /// Unix seconds after which the code is no longer good.
    pub(crate) expires_at: u64,
    /// How many expired codes the mint pruned.
    pub(crate) pruned: usize,
}

/// Why no device was paired.
#[derive(Debug)]
pub(crate) enum PairRefused {
    /// No bridge a device can be paired with: why, and what to run.
    NoBridge(String),
    /// Reading the bridge's record or the credential store failed.
    Failed(anyhow::Error),
}

/// Mints a code, good from `now`, for what `minting` says, with the bridge
/// at `url` ([`bridge_url`]), in `store`, where that bridge redeems it. A
/// device's string names the machine by its [`machine_name`], a link
/// string by its daemon's identity, the same name.
pub(crate) fn pair(
    store: &dyn CredentialStore,
    url: BridgeUrl,
    minting: Minting,
    now: u64,
) -> Result<Paired, PairRefused> {
    let minted = token_store::update_in(store, |codes: &mut PairingCodeSet| match &minting {
        Minting::Device(name) => codes.mint(name.clone(), now),
        Minting::Vouched(_) => codes.mint_vouched(now),
        Minting::Link(_) => codes.mint_link(now),
        Minting::VouchedLink { machine, .. } => codes.mint_link_for(machine.clone(), now),
    })
    .map_err(PairRefused::Failed)?;
    if let Minting::Vouched(vouch) = &minting {
        // After the code: one whose vouch could not be kept is never handed
        // out, and dies unredeemed.
        token_store::update_in(store, |origins: &mut DeviceOrigins| {
            origins.vouched(&minted.code, vouch.clone(), minted.expires_at, now);
            Ok(())
        })
        .map_err(PairRefused::Failed)?;
    }
    let pairing = match minting {
        Minting::Device(_) | Minting::Vouched(_) => {
            CodePairing::new(url, minted.code, machine_name())
        }
        Minting::Link(this) | Minting::VouchedLink { this, .. } => {
            CodePairing::new(url, minted.code, this.name).for_link(this.id)
        }
    };
    Ok(Paired {
        pairing,
        expires_at: minted.expires_at,
        pruned: minted.pruned,
    })
}

/// Where devices and other machines reach this machine's bridge: the one
/// with a service of its own, as its setup recorded it, or else the one that
/// listens now ([`super::reached`]).
pub(crate) fn bridge_url() -> Result<BridgeUrl, PairRefused> {
    use super::{
        reached::{self, Reached},
        setup,
        setup_service::NoPairWith,
    };

    if let Some(set_up) = setup::set_up().map_err(PairRefused::Failed)? {
        return match set_up.installed.pair_with() {
            Ok(target) => Ok(target.url),
            Err(NoPairWith::Unpairable(why)) => Err(PairRefused::NoBridge(why.to_string())),
            Err(NoPairWith::Unreadable(error)) => Err(PairRefused::Failed(error)),
        };
    }
    let paths = crate::daemon::DaemonPaths::of_this_process().map_err(PairRefused::Failed)?;
    match reached::reached(&paths.home).map_err(PairRefused::Failed)? {
        Reached::At(target) => Ok(target.url),
        Reached::NotNow(address) => Err(PairRefused::NoBridge(reached::not_now(
            &machine_name(),
            address,
        ))),
        Reached::Nowhere => Err(PairRefused::NoBridge(reached::NOT_SET.to_owned())),
    }
}

/// This machine's name, as every pairing string names it and a push's
/// clear alert shows it: the one a person gave it (`rho machines rename`),
/// as its daemon's identity keeps it, or else its [`host_name`].
/// `rho daemon bridge pair` takes it from here too.
pub(crate) fn machine_name() -> String {
    crate::daemon::DaemonPaths::of_this_process()
        .ok()
        .and_then(|paths| identity::load(&paths.state_dir, host_name).ok().flatten())
        .map_or_else(host_name, |identity| identity.name)
}

/// This machine's host name, up to its first dot: what it goes by until a
/// person names it.
pub(crate) fn host_name() -> String {
    let name = gethostname::gethostname().to_string_lossy().into_owned();
    name.split('.').next().unwrap_or_default().to_owned()
}
