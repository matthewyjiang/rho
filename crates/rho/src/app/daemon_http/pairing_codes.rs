//! One-time pairing codes (`rho/device/pair`, `rho/mesh/link_code`), kept
//! in rho's credential store under an account of their own, apart from the
//! bridge's tokens ([`super::tokens`]).
//!
//! Each code records what it was minted for: pairing a device, or linking
//! another machine. Presented for the other, it is refused, and dies all
//! the same, so a link code never becomes a device's full-access token. A
//! link code minted for a machine a linked machine vouched for
//! (`rho/mesh/link/mint`) links only a machine of that daemon id, and a
//! device's code a linked machine vouched for says so, so it pairs only
//! as long as its vouch is kept (`device_origins`), never as a device a
//! person paired here.
//!
//! A code is 128 random bits, kept only as its SHA-256, good once and for
//! [`PAIRING_CODE_TTL_SECS`]. Being that long, it needs no limit on
//! attempts. The set is pruned of expired codes whenever it changes, so it
//! holds at most the codes of the last few minutes.
//!
//! The time is always passed in, as Unix seconds, so tests run on a clock
//! of their own.

use anyhow::Context as _;
use rho_protocol::{DaemonId, PairingCode, PAIRING_CODE_TTL_SECS};
use serde::{Deserialize, Serialize};

use crate::app::{
    http_guard::{position_by_secret, sha256_hex, validate_name},
    mcp_server::token_store::StoredSet,
};

/// Credential-store account for pairing codes.
const ACCOUNT: &str = "daemon-pairing-codes";

/// Cross-process lock file for pairing code updates. Its own, not the
/// tokens': a redeem takes the code, which dies whatever follows, before
/// it gives the device a token.
const LOCK_FILE: &str = ".rho-daemon-pairing-codes.lock";

/// Random bytes in a code: 128 bits.
const CODE_BYTES: usize = 16;

/// Every pairing code not yet redeemed or pruned.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PairingCodeSet {
    codes: Vec<PairingCodeRecord>,
}

/// One pairing code: the hex SHA-256 of its secret, the name it gives the
/// device's token if one was chosen, what it is for, and when it expires.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct PairingCodeRecord {
    sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    /// A device's code, as every code an earlier rho minted was, saves none.
    #[serde(default, skip_serializing_if = "CodeIntent::is_device")]
    intent: CodeIntent,
    /// The only machine a link code links, when a linked machine vouched
    /// for it; any machine when absent.
    //
    // Beside the intent rather than in it, so an earlier rho still reads
    // the file after a downgrade; that one links whichever machine brings
    // the code, which only the machine vouched for was handed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    for_machine: Option<DaemonId>,
    /// Whether a linked machine vouched for the device it pairs; a code
    /// that was not saves none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    vouched: bool,
    /// Unix seconds; the code is good while the time is before it.
    expires_at: u64,
}

/// What a code is minted to pair, which its record keeps in the fields an
/// earlier rho reads.
enum Pairs {
    /// A device a person pairs here, named as the name says, or as it
    /// names itself.
    Device(Option<String>),
    /// A device a linked machine vouched for, which names itself.
    VouchedDevice,
    /// Another machine, to link with: only the one of the daemon id,
    /// when a linked machine vouched for it.
    Link(Option<DaemonId>),
}

/// What a code was minted for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CodeIntent {
    #[default]
    Device,
    Link,
}

impl CodeIntent {
    fn is_device(&self) -> bool {
        *self == Self::Device
    }
}

impl StoredSet for PairingCodeSet {
    const ACCOUNT: &'static str = ACCOUNT;
    const WHAT: &'static str = "daemon pairing codes";
    const LOCK_FILE: &'static str = LOCK_FILE;
    const GUARDED: &'static str = "daemon pairing codes";
}

/// What the token of the device a code pairs is named.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DeviceName {
    /// The name the pairing chose ([`Self::chosen`]): a token of that name
    /// is replaced once the code is redeemed, as `rho daemon bridge pair`
    /// replaces one, never before.
    Chosen(String),
    /// The device names itself when it redeems the code, and a name
    /// another device holds gets a suffix: it never replaces a token.
    FromDevice,
}

impl DeviceName {
    /// `name`, chosen at pairing, once it is one `rho daemon token` takes.
    pub(crate) fn chosen(name: String) -> anyhow::Result<Self> {
        validate_name("device", &name)?;
        Ok(Self::Chosen(name))
    }
}

/// What a device's code, taken, pairs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TakenCode {
    /// A device a person paired here, named as it says.
    Direct(DeviceName),
    /// A device a linked machine vouched for, which names itself: only
    /// while its vouch is kept, as [`super::device_origins`] says.
    Vouched,
}

/// A code just minted, shown once.
#[derive(Debug)]
pub(crate) struct MintedCode {
    pub(crate) code: PairingCode,
    /// Unix seconds after which the code is no longer good.
    pub(crate) expires_at: u64,
    /// How many expired codes the mint pruned.
    pub(crate) pruned: usize,
}

/// Why a presented code pairs nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum CodeRefused {
    /// No code has that secret: it was never minted, was already
    /// redeemed, or expired and was pruned.
    #[error("the pairing code is not one this machine issued, or it was already used")]
    Unknown,
    /// The code expired before it was presented.
    #[error("the pairing code expired; pair the device again")]
    Expired,
    /// A link code presented to pair a device.
    #[error("the code links a machine, not a device; redeem it with `rho/mesh/link` on the other machine")]
    ForLink,
    /// A device's code presented to link a machine.
    #[error("the code pairs a device, not a machine; mint a link code with `rho/mesh/link_code`")]
    ForDevice,
    /// A link code minted for another machine, which a linked machine
    /// vouched for.
    #[error("the link code was minted for another machine, which a linked machine vouched for; ask for one for this machine")]
    ForAnotherMachine,
}

impl PairingCodeSet {
    /// Mints a code that pairs the device as `name` says until
    /// [`PAIRING_CODE_TTL_SECS`] after `now`, pruning the expired ones.
    pub(crate) fn mint(&mut self, name: DeviceName, now: u64) -> anyhow::Result<MintedCode> {
        let name = match name {
            DeviceName::Chosen(name) => Some(name),
            DeviceName::FromDevice => None,
        };
        self.mint_for(Pairs::Device(name), now)
    }

    /// Mints a code that pairs a device a linked machine vouched for,
    /// which names itself, good as any device's is.
    pub(crate) fn mint_vouched(&mut self, now: u64) -> anyhow::Result<MintedCode> {
        self.mint_for(Pairs::VouchedDevice, now)
    }

    /// Mints a code that links another machine with this one, good as a
    /// device's is.
    pub(crate) fn mint_link(&mut self, now: u64) -> anyhow::Result<MintedCode> {
        self.mint_for(Pairs::Link(/*for_machine*/ None), now)
    }

    /// Mints a link code, as [`Self::mint_link`] does, that links only the
    /// machine of daemon id `machine`.
    pub(crate) fn mint_link_for(
        &mut self,
        machine: DaemonId,
        now: u64,
    ) -> anyhow::Result<MintedCode> {
        self.mint_for(Pairs::Link(Some(machine)), now)
    }

    fn mint_for(&mut self, pairs: Pairs, now: u64) -> anyhow::Result<MintedCode> {
        let (intent, name, vouched, for_machine) = match pairs {
            Pairs::Device(name) => (CodeIntent::Device, name, false, None),
            Pairs::VouchedDevice => (CodeIntent::Device, None, true, None),
            Pairs::Link(for_machine) => (CodeIntent::Link, None, false, for_machine),
        };
        let pruned = self.prune(now);
        let code: PairingCode = format!(
            "{}{}",
            PairingCode::PREFIX,
            crate::secrets::random_hex::<CODE_BYTES>()
        )
        .parse()
        .context("minted a pairing code clients would refuse")?;
        let expires_at = now + PAIRING_CODE_TTL_SECS;
        self.codes.push(PairingCodeRecord {
            sha256: sha256_hex(code.secret()),
            name,
            intent,
            for_machine,
            vouched,
            expires_at,
        });
        Ok(MintedCode {
            code,
            expires_at,
            pruned,
        })
    }

    /// Takes code `presented`, at `now`: the seam `POST /pair` redeems
    /// through. The code is gone afterwards, whether it was good or
    /// expired, and so are the other expired ones; a code that matched
    /// nothing, with nothing expired, leaves the set as it was, so the
    /// store is not written. The secret is found as [`position_by_secret`]
    /// finds one, in constant time.
    pub(crate) fn take(
        &mut self,
        presented: &PairingCode,
        now: u64,
    ) -> Result<TakenCode, CodeRefused> {
        let taken = self.take_for(CodeIntent::Device, presented, now)?;
        if taken.vouched {
            return Ok(TakenCode::Vouched);
        }
        Ok(TakenCode::Direct(
            taken
                .name
                .map_or(DeviceName::FromDevice, DeviceName::Chosen),
        ))
    }

    /// Takes link code `presented`, which the machine of daemon id
    /// `redeemer` presents, at `now`, as [`Self::take`] takes a device's:
    /// the seam `POST /link` redeems through.
    pub(crate) fn take_link(
        &mut self,
        presented: &PairingCode,
        redeemer: &DaemonId,
        now: u64,
    ) -> Result<(), CodeRefused> {
        let taken = self.take_for(CodeIntent::Link, presented, now)?;
        match taken.for_machine {
            Some(machine) if machine != *redeemer => Err(CodeRefused::ForAnotherMachine),
            _ => Ok(()),
        }
    }

    /// Takes `presented`, refusing it unless it was minted for `intent`.
    fn take_for(
        &mut self,
        intent: CodeIntent,
        presented: &PairingCode,
        now: u64,
    ) -> Result<PairingCodeRecord, CodeRefused> {
        let found = position_by_secret(&self.codes, presented.secret(), |code| &code.sha256);
        let taken = found.map(|index| self.codes.remove(index));
        self.prune(now);
        let taken = taken.ok_or(CodeRefused::Unknown)?;
        if now >= taken.expires_at {
            return Err(CodeRefused::Expired);
        }
        if taken.intent != intent {
            return Err(match taken.intent {
                CodeIntent::Device => CodeRefused::ForDevice,
                CodeIntent::Link => CodeRefused::ForLink,
            });
        }
        Ok(taken)
    }

    /// Removes the codes whose secret's hex SHA-256 is one of `sha256s`,
    /// so none redeems.
    pub(crate) fn forget(&mut self, sha256s: &[String]) {
        self.codes.retain(|code| !sha256s.contains(&code.sha256));
    }

    /// Removes the codes expired at `now`; returns how many.
    fn prune(&mut self, now: u64) -> usize {
        let before = self.codes.len();
        self.codes.retain(|code| now < code.expires_at);
        before - self.codes.len()
    }
}

#[cfg(test)]
#[path = "pairing_codes_tests.rs"]
mod tests;
