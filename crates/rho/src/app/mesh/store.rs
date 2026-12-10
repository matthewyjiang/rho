//! The machines linked with this one (`rho/mesh/*`), kept in rho's
//! credential store under the account `mesh-links`, in the store the
//! bridge reads its tokens from, so the bridge can tell a linked machine's
//! token from a device's.
//!
//! Each link is one [`LinkRecord`]: who the other machine is, what this one
//! calls it, where its bridge is, the token this machine reaches it with,
//! the hash of the token it reaches this machine with, what it may do here
//! and what it said this machine may do there. The token a linked machine
//! reaches this one with lives only here, never among the devices'
//! ([`crate::app::daemon_http`]'s `daemon-http-tokens`), so no device
//! tooling can widen or keep it, and removing the record revokes it.
//!
//! Linking takes two steps on the machine whose code is redeemed
//! ([`LinkSet::redeemed`], then [`LinkSet::finished`]) and one on the
//! machine that redeems it ([`LinkSet::linked`]). Neither side replaces a
//! finished link: a person unlinks it first.

use std::fmt;

use rho_protocol::{
    BridgeToken, DaemonId, DaemonIdentity, LinkGrant, LinkedMachine, PermissionMode,
    PAIRING_CODE_TTL_SECS,
};
use serde::{Deserialize, Serialize};

use crate::app::{
    daemon_http::redeem::{token_name, unclaimed},
    http_guard::{position_by_secret, sha256_hex},
    mcp_server::token_store::StoredSet,
};

/// Which side unlinked two machines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Unlinker {
    /// This machine unlinked the other.
    ThisMachine,
    /// The other machine unlinked this one.
    Peer,
}

/// Credential-store account for the links.
const ACCOUNT: &str = "mesh-links";

/// What a machine whose name keeps nothing is called here.
const FALLBACK_NAME: &str = "machine";

/// Cross-process lock file for link updates: its own, as a link's two
/// steps each read and write only the links.
const LOCK_FILE: &str = ".rho-mesh-links.lock";

/// Every machine linked with this one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LinkSet {
    links: Vec<LinkRecord>,
}

impl StoredSet for LinkSet {
    const ACCOUNT: &'static str = ACCOUNT;
    const WHAT: &'static str = "machine links";
    const LOCK_FILE: &'static str = LOCK_FILE;
    const GUARDED: &'static str = "machine links";
}

/// One machine linked with this one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LinkRecord {
    /// Its daemon's id, and the name it gave itself when it linked.
    pub(crate) peer: DaemonIdentity,
    /// What this machine calls it: unique among the links, and never a
    /// daemon's id, so a machine given by id is never another's name.
    pub(crate) name: String,
    /// Where its bridge is, as a [`rho_protocol::BridgeUrl`]; absent while
    /// it has none this machine knows of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) url: Option<String>,
    /// How far the link got.
    #[serde(flatten)]
    stage: LinkStage,
    /// The hex SHA-256 of the token it reaches this machine's bridge with.
    token_sha256: String,
    /// What it may do here, read as strictly as a grant is set: one with a
    /// field this rho does not know, as a newer one's narrowing field,
    /// reads as allowing nothing ([`narrowest`]) rather than as the wider
    /// grant without it, and the other links still load.
    #[serde(deserialize_with = "kept_grant")]
    pub(crate) may_here: LinkGrant,
    /// What this machine may do there, as it last reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) may_there: Option<LinkGrant>,
    /// Unix seconds when it last reported `may_there`: at the link, or
    /// over the live link since; absent for a link kept before rho kept
    /// links up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    may_there_at: Option<u64>,
    /// Whether it accepts a device this machine vouches for, as it last
    /// reported with `may_there`; absent until it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    vouch_accepted: Option<bool>,
    /// Unix seconds when the two were linked.
    pub(crate) linked_at: u64,
}

/// What came of [`LinkSet::unlink_unless`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unlink {
    /// The link was removed.
    Removed,
    /// The link stays, as the caller said to keep it.
    Kept,
    /// No link, finished or not, to that machine.
    NotLinked,
}

/// What names one link apart from any other with the same machine
/// ([`LinkRecord::link_id`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct LinkId(String);

#[cfg(test)]
impl LinkId {
    pub(crate) fn new(id: &str) -> Self {
        Self(id.to_owned())
    }
}

/// How far a link got.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
enum LinkStage {
    /// The machine redeemed this one's code but has not finished the link
    /// ([`LinkSet::finished`]), as when it refused the answer or went
    /// away. Only unlinking or linking again acts on it, and linking again
    /// replaces it, keeping nothing of it; it is pruned once
    /// [`PAIRING_CODE_TTL_SECS`] old, as its code would have expired.
    Redeemed,
    /// Both sides have the link, and this machine reaches the other with
    /// `dial_token`.
    Finished { dial_token: DialToken },
}

/// A linked machine's token, which this machine reaches it with. `Debug`
/// leaves it out.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct DialToken(String);

impl From<&BridgeToken> for DialToken {
    fn from(token: &BridgeToken) -> Self {
        Self(token.secret().to_owned())
    }
}

impl DialToken {
    /// The token, as a bearer carries it.
    pub(crate) fn secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for DialToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DialToken(..)")
    }
}

/// What the machine that redeemed a code says, finishing the link: the
/// token this machine reaches it with, where its bridge is, if it has one,
/// and what it lets this machine do there, if this rho reads it.
#[derive(Debug)]
pub(crate) struct Finish {
    pub(crate) dial_token: DialToken,
    pub(crate) url: Option<String>,
    pub(crate) may_there: Option<LinkGrant>,
}

/// What a machine that redeemed another's code keeps of it.
#[derive(Debug)]
pub(crate) struct Linked {
    pub(crate) peer: DaemonIdentity,
    /// Where its bridge is: where the code was redeemed.
    pub(crate) url: String,
    /// The token it handed this machine to reach it with.
    pub(crate) dial_token: DialToken,
    /// The token this machine hands it, whose hash is kept.
    pub(crate) its_token: BridgeToken,
    pub(crate) may_there: Option<LinkGrant>,
}

/// No machine linked with this one goes by a name or daemon id.
#[derive(Debug, thiserror::Error)]
#[error("no machine linked with this one is called {0:?}")]
pub(crate) struct NotLinked(pub(crate) String);

/// The machine is linked already, as `name` here. A link is replaced only
/// once a person unlinked it: a daemon's id is no secret, so a code's
/// holder claiming a linked machine's id must not take over its link.
#[derive(Debug)]
pub(crate) struct AlreadyLinked {
    pub(crate) name: String,
}

impl LinkSet {
    /// The finished link to `machine`: by its daemon's id when `machine` is
    /// one, else by what this machine calls it.
    pub(crate) fn find(&self, machine: &str) -> Result<&LinkRecord, NotLinked> {
        self.finished_position(machine)
            .map(|index| &self.links[index])
    }

    /// The finished link whose machine reaches this one with `presented`,
    /// found in constant time as a device's token is: the bridge's check
    /// of a linked machine's WebSocket. A link it did not finish opens
    /// none.
    pub(crate) fn authenticate(&self, presented: &str) -> Option<&LinkRecord> {
        let index = position_by_secret(&self.links, presented, |link| &link.token_sha256)?;
        let link = &self.links[index];
        link.is_finished().then_some(link)
    }

    /// Whether this machine may link with `peer`: not while the two are
    /// linked ([`AlreadyLinked`]).
    pub(crate) fn linking(&self, peer: &DaemonId) -> Result<(), AlreadyLinked> {
        match self
            .links
            .iter()
            .find(|link| link.peer.id == *peer && link.is_finished())
        {
            Some(link) => Err(AlreadyLinked {
                name: link.name.clone(),
            }),
            None => Ok(()),
        }
    }

    /// Records, on the machine whose link code `peer` redeemed at `now`,
    /// that `peer` reaches it with `token` and may do what a new link may;
    /// what the rest of the link says waits for [`Self::finished`].
    pub(crate) fn redeemed(
        &mut self,
        peer: DaemonIdentity,
        token: &BridgeToken,
        now: u64,
    ) -> Result<LinkRecord, AlreadyLinked> {
        self.prune_unfinished(now);
        let token_sha256 = sha256_hex(token.secret());
        self.upsert(peer, now, |record| LinkRecord {
            stage: LinkStage::Redeemed,
            token_sha256,
            ..record
        })
    }

    /// Finishes the link of the machine that reaches this one with
    /// `presented`, as it says in `finish`, at `now`; the link, or `None`
    /// when no machine whose link is unfinished, and not yet pruned, holds
    /// that token, so a link is finished once.
    pub(crate) fn finished(
        &mut self,
        presented: &str,
        finish: Finish,
        now: u64,
    ) -> Option<LinkRecord> {
        self.prune_unfinished(now);
        // In constant time, as a device's token is found.
        let index = position_by_secret(&self.links, presented, |link| &link.token_sha256)?;
        let link = &mut self.links[index];
        if link.stage != LinkStage::Redeemed {
            return None;
        }
        link.stage = LinkStage::Finished {
            dial_token: finish.dial_token,
        };
        link.url = finish.url;
        link.may_there = finish.may_there;
        link.may_there_at = Some(now);
        Some(link.clone())
    }

    /// Records, on the machine that redeemed `linked.peer`'s link code at
    /// `now`, the whole link: where it reaches the peer and with what, and
    /// the token the peer reaches it with.
    pub(crate) fn linked(&mut self, linked: Linked, now: u64) -> Result<LinkRecord, AlreadyLinked> {
        let Linked {
            peer,
            url,
            dial_token,
            its_token,
            may_there,
        } = linked;
        let token_sha256 = sha256_hex(its_token.secret());
        self.upsert(peer, now, |record| LinkRecord {
            url: Some(url),
            stage: LinkStage::Finished { dial_token },
            token_sha256,
            may_there,
            may_there_at: Some(now),
            ..record
        })
    }

    /// Removes the link to `machine`, finished or not, revoking the token
    /// it reaches this one with; whether there was one.
    pub(crate) fn unlink(&mut self, machine: &str) -> bool {
        self.unlink_unless(machine, |_| false) == Unlink::Removed
    }

    /// [`Self::unlink`], unless `keep` says to keep the link.
    pub(crate) fn unlink_unless(
        &mut self,
        machine: &str,
        keep: impl FnOnce(&LinkRecord) -> bool,
    ) -> Unlink {
        let Ok(index) = self.position(machine) else {
            return Unlink::NotLinked;
        };
        if keep(&self.links[index]) {
            return Unlink::Kept;
        }
        self.links.remove(index);
        Unlink::Removed
    }

    /// The link to `machine`, by name or daemon id, finished or not.
    pub(crate) fn record(&self, machine: &str) -> Option<&LinkRecord> {
        self.position(machine).ok().map(|index| &self.links[index])
    }

    /// What finished link `machine` may do here, to change.
    pub(crate) fn grant_mut(&mut self, machine: &str) -> Result<&mut LinkGrant, NotLinked> {
        let index = self.finished_position(machine)?;
        Ok(&mut self.links[index].may_here)
    }

    /// Keeps what linked machine `peer` reported at `now` that this one may
    /// do there, `None` for a grant this rho cannot read, and whether it
    /// accepts this one's vouches, `None` when it did not say.
    pub(crate) fn reported(
        &mut self,
        peer: &DaemonId,
        may_there: Option<LinkGrant>,
        vouch_accepted: Option<bool>,
        now: u64,
    ) -> Result<(), NotLinked> {
        let index = self.finished_position(peer.as_str())?;
        let link = &mut self.links[index];
        link.may_there = may_there;
        link.may_there_at = Some(now);
        link.vouch_accepted = vouch_accepted;
        Ok(())
    }

    /// Every finished link, in no order.
    pub(crate) fn kept(&self) -> impl Iterator<Item = &LinkRecord> {
        self.links.iter().filter(|link| link.is_finished())
    }

    /// Every finished link, as `rho/mesh/list` shows it, by name.
    pub(crate) fn listed(&self) -> Vec<LinkedMachine> {
        let mut listed: Vec<LinkedMachine> = self
            .links
            .iter()
            .filter(|link| link.is_finished())
            .map(LinkRecord::listed)
            .collect();
        listed.sort_by(|left, right| left.name.cmp(&right.name));
        listed
    }

    fn position(&self, machine: &str) -> Result<usize, NotLinked> {
        let found = match DaemonId::new(machine) {
            Ok(id) => self.links.iter().position(|link| link.peer.id == id),
            Err(_) => self.links.iter().position(|link| link.name == machine),
        };
        found.ok_or_else(|| NotLinked(machine.to_owned()))
    }

    /// Removes the links redeemed but not finished by `now` within
    /// [`PAIRING_CODE_TTL_SECS`] of their redeem, revoking their tokens.
    fn prune_unfinished(&mut self, now: u64) {
        self.links.retain(|link| {
            link.is_finished() || now < link.linked_at.saturating_add(PAIRING_CODE_TTL_SECS)
        });
    }

    fn finished_position(&self, machine: &str) -> Result<usize, NotLinked> {
        self.position(machine)
            .ok()
            .filter(|&index| self.links[index].is_finished())
            .ok_or_else(|| NotLinked(machine.to_owned()))
    }

    /// Adds the link to `peer` that `change` makes of a new one, named for
    /// `peer`, allowed what a new link is and linked at `now`, in place of
    /// one to `peer` it did not finish, whose claimed name and grant it
    /// keeps nothing of. [`AlreadyLinked`] while a finished link to `peer`
    /// is kept, which stays as it was.
    fn upsert(
        &mut self,
        peer: DaemonIdentity,
        now: u64,
        change: impl FnOnce(LinkRecord) -> LinkRecord,
    ) -> Result<LinkRecord, AlreadyLinked> {
        self.linking(&peer.id)?;
        self.links.retain(|link| link.peer.id != peer.id);
        let name = unclaimed(&token_name(&peer.name, FALLBACK_NAME), |name| {
            DaemonId::new(name).is_ok() || self.links.iter().any(|link| link.name == name)
        });
        let record = change(LinkRecord {
            peer,
            name,
            url: None,
            stage: LinkStage::Redeemed,
            token_sha256: String::new(),
            may_here: LinkGrant::default(),
            may_there: None,
            may_there_at: None,
            vouch_accepted: None,
            linked_at: now,
        });
        self.links.push(record.clone());
        Ok(record)
    }
}

impl LinkRecord {
    fn is_finished(&self) -> bool {
        match self.stage {
            LinkStage::Redeemed => false,
            LinkStage::Finished { .. } => true,
        }
    }

    /// What names this link apart from any other with the same machine, as
    /// one made after an unlink: a prefix of the hash of the token it
    /// reaches this machine with, which each link draws anew.
    //
    // 16 hex digits, 64 bits: links with one machine number a handful in a
    // machine's life, so two never collide, and the prefix keeps the
    // token's verifier itself out of files that keep the id.
    pub(crate) fn link_id(&self) -> LinkId {
        LinkId(self.token_sha256.chars().take(16).collect())
    }

    /// The token this machine reaches it with, once the link is finished.
    pub(crate) fn dial_token(&self) -> Option<&DialToken> {
        match &self.stage {
            LinkStage::Redeemed => None,
            LinkStage::Finished { dial_token } => Some(dial_token),
        }
    }

    /// The link, as `rho/mesh/list` shows it, but for whether the two are
    /// connected, which only the live link knows
    /// ([`super::supervisor::Links::view`]).
    pub(crate) fn listed(&self) -> LinkedMachine {
        LinkedMachine::new(
            self.peer.clone(),
            &self.name,
            self.may_here.clone(),
            self.linked_at,
        )
        .with_url(self.url.clone())
        .with_may_there(self.may_there.clone())
        .with_may_there_reported_at(self.may_there_at)
        .with_vouch_accepted(self.vouch_accepted)
    }
}

/// [`LinkRecord::may_here`], read as [`LinkGrant::from_value_strictly`]
/// reads one, or [`narrowest`] when this rho cannot.
fn kept_grant<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<LinkGrant, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(LinkGrant::from_value_strictly(value).unwrap_or_else(|error| {
        tracing::warn!(
            %error,
            "a linked machine's grant here is one this rho cannot read; it may do nothing here until a person sets it again"
        );
        narrowest()
    }))
}

/// A grant that allows nothing: no sessions started or driven, the least
/// permissive mode, no folder.
fn narrowest() -> LinkGrant {
    LinkGrant::default()
        .without_sessions()
        .up_to(PermissionMode::Plan)
        .in_folders(Vec::new())
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
