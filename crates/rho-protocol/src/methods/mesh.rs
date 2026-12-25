//! Machines: a person's rho daemons, which each name themselves to their
//! clients with a [`DaemonIdentity`] and may be linked to one another
//! (see [`super::DaemonFeature::Mesh`]): `rho/mesh/*`.
//!
//! A link joins two machines both ways, and a person makes it once. On one
//! machine, [`MESH_LINK_CODE`] mints a one-time code, answered as a
//! version-2 pairing string for linking ([`crate::PairingIntent::Link`]).
//! On the other, [`MESH_LINK`] redeems it: that daemon checks the far side
//! answers as the daemon the string names, and the two hand each other a
//! token to reach the other's bridge with and what each lets the other do.
//! Each then keeps a record of the other, which [`MESH_LIST`] lists and
//! [`MESH_UNLINK`] removes.
//!
//! What a linked machine may do on this one is a [`LinkGrant`], kept and
//! enforced by this machine: [`MESH_GRANT_GET`] reads it and
//! [`MESH_GRANT_SET`] changes it whole, [`super::MESH_GRANT_UPDATE`] only
//! the parts it names. The other machine shows it as it was last reported.
//!
//! Linking, unlinking and changing a grant each act for a person, so each
//! needs [`super::ClientCapability::Answer`]; listing and reading a grant
//! do not. Answers that carry a secret are never compressed with other
//! messages.

use std::{fmt, path::PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::PermissionMode;

/// A daemon's stable id: a UUID the daemon makes once for its rho home and
/// keeps, in the lowercase hyphenated form. It names the daemon for as long
/// as that home lasts, across restarts, upgrades and renames.
///
/// It is parsed, not trusted: [`DaemonId::new`] and decoding accept any
/// UUID in its hyphenated form, either case, and keep it lowercase, so two
/// ids of one daemon compare equal.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(try_from = "String", into = "String")]
#[schemars(with = "String")]
pub struct DaemonId(String);

impl DaemonId {
    /// `id`, a UUID such as `67e55044-10b1-426f-9247-bb680e5fe0c8`.
    pub fn new(id: impl Into<String>) -> Result<Self, InvalidDaemonId> {
        let id = id.into();
        let hyphens = [8, 13, 18, 23];
        let valid = id.len() == 36
            && id.bytes().enumerate().all(|(at, byte)| {
                if hyphens.contains(&at) {
                    byte == b'-'
                } else {
                    byte.is_ascii_hexdigit()
                }
            });
        if valid {
            Ok(Self(id.to_ascii_lowercase()))
        } else {
            Err(InvalidDaemonId(id))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for DaemonId {
    type Error = InvalidDaemonId;
    fn try_from(id: String) -> Result<Self, Self::Error> {
        Self::new(id)
    }
}

impl From<DaemonId> for String {
    fn from(id: DaemonId) -> Self {
        id.0
    }
}

impl fmt::Display for DaemonId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// An id [`DaemonId::new`] refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid daemon id {0:?}: expected a hyphenated UUID")]
pub struct InvalidDaemonId(String);

/// Which daemon a client reached: its stable id, which stays as long as
/// its rho home, and the name a person knows its machine by. Protocol
/// minors may add fields.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonIdentity {
    pub id: DaemonId,
    /// The machine's name: the one a person gave it, or else its host name
    /// up to the first dot, such as `workstation`. It may change; `id`
    /// does not.
    pub name: String,
}

impl DaemonIdentity {
    /// The daemon `id`, whose machine is named `name`.
    pub fn new(id: DaemonId, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
        }
    }
}

/// Mint a one-time code that links another machine with this one.
pub const MESH_LINK_CODE: &str = "rho/mesh/link_code";

/// Link this machine with the one whose link code a pairing string holds.
pub const MESH_LINK: &str = "rho/mesh/link";

/// List this machine and the machines linked with it.
pub const MESH_LIST: &str = "rho/mesh/list";

/// Unlink a machine: forget it, and revoke the token it reaches this one
/// with.
pub const MESH_UNLINK: &str = "rho/mesh/unlink";

/// Read what a linked machine may do on this one.
pub const MESH_GRANT_GET: &str = "rho/mesh/grant/get";

/// Change what a linked machine may do on this one: set its whole grant.
/// A client that may not know every part of the grant changes only what it
/// names with [`super::MESH_GRANT_UPDATE`] instead.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): remove rho/mesh/grant/set; rho/mesh/grant/update naming every part sets a whole grant without dropping a part the client does not know.
///
/// A daemon of an earlier minor serves only this, so it stays until then.
pub const MESH_GRANT_SET: &str = "rho/mesh/grant/set";

/// Have this machine listen for the machines linked with it: turn its
/// bridge on, as `rho daemon bridge setup` does, unless it listens already.
pub const MESH_LISTEN: &str = "rho/mesh/listen";

/// Rename this machine.
pub const MESH_RENAME: &str = "rho/mesh/rename";

/// Params of [`MESH_LINK_CODE`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshLinkCodeParams {}

/// Result of [`MESH_LINK_CODE`]. Protocol minors may add optional fields.
/// `Debug` leaves the pairing string out, as it carries the code.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshLinkCodeResponse {
    /// The version-2 pairing string, `rho_pair_2_…`, for linking
    /// ([`crate::PairingIntent::Link`], naming this daemon): the bridge's
    /// address, the one-time code and the machine's name. Show it only to
    /// the person linking: it is a secret until redeemed, which
    /// [`MESH_LINK`] on the other machine does.
    pub pairing: String,
    /// Unix time, in seconds, after which the code is no longer good,
    /// [`super::PAIRING_CODE_TTL_SECS`] after it was minted.
    pub expires_at: u64,
}

impl MeshLinkCodeResponse {
    /// The link code `pairing`, good until `expires_at`.
    pub fn new(pairing: impl Into<String>, expires_at: u64) -> Self {
        Self {
            pairing: pairing.into(),
            expires_at,
        }
    }
}

impl fmt::Debug for MeshLinkCodeResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MeshLinkCodeResponse")
            .field("pairing", &"..")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// Params of [`MESH_LINK`]. `Debug` leaves the pairing string out.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshLinkParams {
    /// The pairing string [`MESH_LINK_CODE`] answered on the other
    /// machine. A device's pairing string is refused as
    /// [`crate::ErrorCode::InvalidParams`].
    pub pairing: String,
}

impl MeshLinkParams {
    /// Linking with the machine whose link code `pairing` holds.
    pub fn new(pairing: impl Into<String>) -> Self {
        Self {
            pairing: pairing.into(),
        }
    }
}

impl fmt::Debug for MeshLinkParams {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MeshLinkParams")
            .field("pairing", &"..")
            .finish()
    }
}

/// Result of [`MESH_LINK`]. Protocol minors may add optional fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshLinkResponse {
    /// The machine now linked, as [`MESH_LIST`] lists it.
    pub machine: LinkedMachine,
}

impl MeshLinkResponse {
    /// Linked with `machine`.
    pub fn new(machine: LinkedMachine) -> Self {
        Self { machine }
    }
}

/// Params of [`MESH_LIST`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshListParams {}

/// Result of [`MESH_LIST`]. Protocol minors may add optional fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshListResponse {
    /// This machine, as every hello names it.
    pub this_machine: DaemonIdentity,
    /// Where other machines reach this one's bridge, as its setup recorded
    /// it, whether or not the bridge runs now. Absent while none is set up
    /// ([`MESH_LISTEN`] sets one up).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Every machine linked with this one, by [`LinkedMachine::name`].
    pub machines: Vec<LinkedMachine>,
    /// Whether this machine accepts devices vouched for by the machines
    /// linked with it ([`super::MESH_ACCEPT_VOUCHED`]). Absent from a
    /// daemon that does not take vouches
    /// ([`super::DaemonFeature::JoinOnce`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vouch_accepted: Option<bool>,
    /// Each machine this one removed from every machine
    /// ([`super::MESH_REMOVE_EVERYWHERE`]) that some linked machines have
    /// yet to unlink. Absent when none waits.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removals: Vec<super::PendingRemoval>,
}

impl MeshListResponse {
    /// This machine, `this_machine`, linked with `machines`, listening at
    /// no address known.
    pub fn new(this_machine: DaemonIdentity, machines: Vec<LinkedMachine>) -> Self {
        Self {
            this_machine,
            url: None,
            machines,
            vouch_accepted: None,
            removals: Vec::new(),
        }
    }

    /// The list, whose machine listens at `url`, if it does.
    pub fn with_url(self, url: Option<String>) -> Self {
        Self { url, ..self }
    }

    /// The list, whose machine accepts vouched devices, or not.
    pub fn with_vouch_accepted(self, accepted: bool) -> Self {
        Self {
            vouch_accepted: Some(accepted),
            ..self
        }
    }

    /// The list, with the removals linked machines have yet to take.
    pub fn with_removals(self, removals: Vec<super::PendingRemoval>) -> Self {
        Self { removals, ..self }
    }
}

/// A machine linked with this one, as this one knows it. Protocol minors
/// may add optional fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct LinkedMachine {
    /// Its daemon's id, and the name it gave itself when it linked.
    pub identity: DaemonIdentity,
    /// What this machine calls it, which the other `rho/mesh/*` methods
    /// take: its own name, or, when another linked machine holds that,
    /// the name with `-2`, `-3`, … added.
    pub name: String,
    /// Where this machine reaches its bridge. Absent while it has none
    /// this machine knows of; it can still reach this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Whether the two are connected now.
    pub state: LinkState,
    /// What it may do on this machine, which this machine enforces.
    pub may_here: LinkGrant,
    /// What this machine may do on it, as it last reported; absent until
    /// it has. Only it can change that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub may_there: Option<LinkGrant>,
    /// Unix time, in seconds, when it last reported `may_there`: when the
    /// two linked, or when it last told this machine over their link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub may_there_reported_at: Option<u64>,
    /// Unix time, in seconds, when the two were linked.
    pub linked_at: u64,
    /// Which of the two opened the connection they keep, while `state` is
    /// [`LinkState::Online`]. This machine dials it only when it knows
    /// where its bridge is (`url`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened_by: Option<LinkOpener>,
    /// Unix time, in seconds, when this machine last heard from it over
    /// their link; absent when it has not since this machine's daemon
    /// started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<u64>,
    /// How their connection last crossed the network, as Tailscale or
    /// NetBird reported it; absent while neither said, as for a bridge
    /// address on neither, or before they connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<LinkPath>,
    /// Whether it accepts a device this machine vouches for
    /// ([`super::DEVICE_VOUCH`]), as it last reported: its setting is on and
    /// it lets this machine do all a new link may. Absent until it has
    /// reported, as a machine whose rho does not take vouches never does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vouch_accepted: Option<bool>,
}

impl LinkedMachine {
    /// The machine `identity`, called `name` here, linked at `linked_at`,
    /// which may do `may_here` on this machine; connecting, its bridge and
    /// what this machine may do on it not known.
    pub fn new(
        identity: DaemonIdentity,
        name: impl Into<String>,
        may_here: LinkGrant,
        linked_at: u64,
    ) -> Self {
        Self {
            identity,
            name: name.into(),
            url: None,
            state: LinkState::Connecting,
            may_here,
            may_there: None,
            may_there_reported_at: None,
            linked_at,
            opened_by: None,
            last_seen: None,
            path: None,
            vouch_accepted: None,
        }
    }

    /// The machine, which last reported whether it accepts a device this
    /// one vouches for, if it has.
    pub fn with_vouch_accepted(self, accepted: Option<bool>) -> Self {
        Self {
            vouch_accepted: accepted,
            ..self
        }
    }

    /// The machine, whose bridge this one reaches at `url`, if known.
    pub fn with_url(self, url: Option<String>) -> Self {
        Self { url, ..self }
    }

    /// The machine, in `state`.
    pub fn with_state(self, state: LinkState) -> Self {
        Self { state, ..self }
    }

    /// The machine, which last reported that this one may do `may_there`
    /// on it, if it has.
    pub fn with_may_there(self, may_there: Option<LinkGrant>) -> Self {
        Self { may_there, ..self }
    }

    /// The machine, which last reported `may_there` at `reported_at`.
    pub fn with_may_there_reported_at(self, reported_at: Option<u64>) -> Self {
        Self {
            may_there_reported_at: reported_at,
            ..self
        }
    }

    /// The machine, whose live connection with this one `opened_by`
    /// opened, if they keep one.
    pub fn with_opened_by(self, opened_by: Option<LinkOpener>) -> Self {
        Self { opened_by, ..self }
    }

    /// The machine, last heard from at `last_seen`, if since this daemon
    /// started.
    pub fn with_last_seen(self, last_seen: Option<u64>) -> Self {
        Self { last_seen, ..self }
    }

    /// The machine, its connection last crossing the network by `path`,
    /// if known.
    pub fn with_path(self, path: Option<LinkPath>) -> Self {
        Self { path, ..self }
    }
}

/// Whether a linked machine and this one are connected, as this one sees
/// it. Protocol minors may add states.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum LinkState {
    /// Connected since `since`, in Unix seconds, `rtt_ms` milliseconds
    /// apart when last measured.
    Online {
        since: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rtt_ms: Option<u64>,
    },
    /// The two have not connected since this machine's daemon started or
    /// the link's bridge changed, and no try has failed since: a connection
    /// is being made, or, where this machine knows no bridge of it
    /// ([`LinkedMachine::url`]), waited for from the other side.
    Connecting,
    /// It said at `since`, in Unix seconds, that it was going away, as
    /// `reason` says ([`super::MESH_AWAY`]), and has been quiet since.
    Asleep { since: u64, reason: AwayReason },
    /// Quiet since `since`, in Unix seconds, without saying why.
    Unreachable { since: u64 },
    /// Its rho, of `version`, cannot keep a link with this one.
    NeedsUpdate { version: String },
    /// It unlinked this machine while the two were apart: its bridge
    /// refused this machine's token at `since`, in Unix seconds. Unlink it
    /// here too; the two can then link again.
    Unlinked { since: u64 },
    /// A state a newer daemon names.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Why a linked machine said it was going away ([`super::MESH_AWAY`]).
/// Protocol minors may add values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AwayReason {
    /// Its machine is going to sleep.
    Sleep,
    /// Its daemon is stopping.
    Stopping,
    /// A value a newer daemon names.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// How the connection two linked machines keep crosses their network, as
/// the overlay network between them reports it. Protocol minors may add
/// values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LinkPath {
    /// Straight between the two machines.
    Direct,
    /// Through one of the overlay's relays, so a round trip takes longer.
    Relayed,
    /// A value a newer daemon names.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Which of two linked machines opened the connection they keep: either may
/// dial the other, and when both do at once, the one opened by the machine
/// whose daemon id is lower is kept. Protocol minors may add values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LinkOpener {
    /// The machine answering dialed the other.
    ThisMachine,
    /// The other machine dialed the one answering.
    Peer,
    /// A value a newer daemon names.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// What a linked machine may do on the machine that keeps the grant, which
/// enforces it. A new link may start sessions, up to
/// [`PermissionMode::Bypass`], in any folder ([`Self::default`]); the
/// machine that keeps it may lower it ([`super::MESH_GRANT_UPDATE`]). Protocol minors
/// may add fields, which a reader that does not know them ignores where it
/// only shows a grant. Where a grant is set or reported, a field it does
/// not know is refused instead ([`Self::from_value_strictly`]), and a kept
/// grant it cannot read allows nothing, as a newer rho's narrowing field
/// must never be dropped and leave a wider grant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct LinkGrant {
    /// Whether it may start, prompt, steer, cancel and answer sessions
    /// here. Without it, it may only list, read and wait for them.
    pub sessions: bool,
    /// The most permissive mode a session it starts or prompts here runs
    /// in. From least to most permissive, the modes are
    /// [`PermissionMode::Plan`], [`PermissionMode::Supervised`],
    /// [`PermissionMode::AllowEdits`], [`PermissionMode::Auto`] and
    /// [`PermissionMode::Bypass`]; a session it starts opens in the lower
    /// of the mode it would have and this.
    pub max_permission_mode: PermissionMode,
    /// The folders, canonical on this machine, a session it starts here may
    /// work in, each with everything under it; absent for any folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folders: Option<Vec<PathBuf>>,
}

impl Default for LinkGrant {
    /// What a new link may do: start sessions, up to
    /// [`PermissionMode::Bypass`], in any folder.
    fn default() -> Self {
        Self {
            sessions: true,
            max_permission_mode: PermissionMode::Bypass,
            folders: None,
        }
    }
}

impl LinkGrant {
    /// The grant, whose sessions run at most in `mode`.
    pub fn up_to(self, mode: PermissionMode) -> Self {
        Self {
            max_permission_mode: mode,
            ..self
        }
    }

    /// The grant, limited to sessions in `folders`.
    pub fn in_folders(self, folders: Vec<PathBuf>) -> Self {
        Self {
            folders: Some(folders),
            ..self
        }
    }

    /// The grant, which may not start or drive sessions, only read them.
    pub fn without_sessions(self) -> Self {
        Self {
            sessions: false,
            ..self
        }
    }
    /// The grant `value` holds, refusing a field this rho does not know,
    /// as [`MESH_GRANT_SET`] takes a grant and a linked machine's report
    /// of one is read.
    pub fn from_value_strictly(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<StrictGrant>(value).map(Self::from)
    }
}

/// A [`LinkGrant`] as it is set or reported: every field known.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictGrant {
    sessions: bool,
    max_permission_mode: PermissionMode,
    #[serde(default)]
    folders: Option<Vec<PathBuf>>,
}

impl From<StrictGrant> for LinkGrant {
    fn from(grant: StrictGrant) -> Self {
        let StrictGrant {
            sessions,
            max_permission_mode,
            folders,
        } = grant;
        Self {
            sessions,
            max_permission_mode,
            folders,
        }
    }
}

/// [`MeshGrantSetParams::grant`], read as [`LinkGrant::from_value_strictly`]
/// reads one.
fn strict_grant<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<LinkGrant, D::Error> {
    StrictGrant::deserialize(deserializer).map(LinkGrant::from)
}

/// Params of [`MESH_UNLINK`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshUnlinkParams {
    /// The machine, by [`LinkedMachine::name`] or its daemon's id.
    pub machine: String,
}

impl MeshUnlinkParams {
    /// Unlinking `machine`.
    pub fn new(machine: impl Into<String>) -> Self {
        Self {
            machine: machine.into(),
        }
    }
}

/// Result of [`MESH_UNLINK`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshUnlinkResponse {
    /// A machine of that name was linked and is no longer. `false` when
    /// none was, which is no error, so an unlink may be sent again.
    pub unlinked: bool,
    /// The other machine heard of it over the two machines' live link and
    /// forgot this one too. `false` while they kept none: it learns the
    /// next time it reaches this one, as its token is refused, and shows
    /// the link as [`LinkState::Unlinked`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unlinked_there: bool,
}

impl MeshUnlinkResponse {
    /// The machine was linked, and is no longer.
    pub fn unlinked() -> Self {
        Self {
            unlinked: true,
            unlinked_there: false,
        }
    }

    /// No machine of that name was linked.
    pub fn was_not_linked() -> Self {
        Self {
            unlinked: false,
            unlinked_there: false,
        }
    }

    /// The answer, the other machine having forgotten this one too, or not.
    pub fn with_unlinked_there(self, unlinked_there: bool) -> Self {
        Self {
            unlinked_there,
            ..self
        }
    }
}

/// Params of [`MESH_GRANT_GET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshGrantGetParams {
    /// The machine, by [`LinkedMachine::name`] or its daemon's id. One not
    /// linked is [`crate::ErrorCode::MachineNotLinked`].
    pub machine: String,
}

impl MeshGrantGetParams {
    /// Reading what `machine` may do here.
    pub fn new(machine: impl Into<String>) -> Self {
        Self {
            machine: machine.into(),
        }
    }
}

/// Result of [`MESH_GRANT_GET`], [`MESH_GRANT_SET`] and
/// [`super::MESH_GRANT_UPDATE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshGrantResponse {
    /// What the machine may do here now.
    pub grant: LinkGrant,
}

impl MeshGrantResponse {
    /// The machine may do `grant` here.
    pub fn new(grant: LinkGrant) -> Self {
        Self { grant }
    }
}

/// Params of [`MESH_GRANT_SET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshGrantSetParams {
    /// The machine, as [`MeshGrantGetParams::machine`] names it.
    pub machine: String,
    /// What it may do here from now on. Each folder must be an existing
    /// directory on this machine, kept canonical; a mode this daemon does
    /// not know is [`crate::ErrorCode::InvalidParams`]. It holds for what
    /// the machine asks from now on. A field this daemon does not know is
    /// [`crate::ErrorCode::InvalidParams`], never dropped.
    #[serde(deserialize_with = "strict_grant")]
    #[schemars(with = "LinkGrant")]
    pub grant: LinkGrant,
}

impl MeshGrantSetParams {
    /// Letting `machine` do `grant` here.
    pub fn new(machine: impl Into<String>, grant: LinkGrant) -> Self {
        Self {
            machine: machine.into(),
            grant,
        }
    }
}

/// Params of [`MESH_LISTEN`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshListenParams {
    /// MCP clients are to connect, rather than other machines and devices.
    /// Each address that serves the bridge then serves them too, any address
    /// that does is enough, and a machine without a Tailscale or NetBird
    /// address listens on loopback alone. Without this, loopback alone is not
    /// enough, and such a machine refuses.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub for_mcp: bool,
}

impl MeshListenParams {
    /// Asking for MCP clients to connect ([`Self::for_mcp`]).
    pub fn for_mcp() -> Self {
        Self { for_mcp: true }
    }
}

/// Result of [`MESH_LISTEN`]: this machine listens. Protocol minors may add
/// optional fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshListenResponse {
    /// Where other machines reach this one's bridge, as
    /// [`MeshListResponse::url`] lists it.
    pub url: String,
    /// This call turned the bridge on. `false` when it listened already, so
    /// a client may ask every time it links.
    pub started: bool,
    /// What a person should know about how the bridge keeps running, such
    /// as that it stops at logout because systemd linger could not be
    /// turned on, for a client to show. Empty when there is nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl MeshListenResponse {
    /// The bridge listens at `url`, as it did before the call.
    pub fn already(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            started: false,
            notes: Vec::new(),
        }
    }

    /// The call turned the bridge on, at `url`.
    pub fn started(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            started: true,
            notes: Vec::new(),
        }
    }

    /// The answer, with `notes` for a person.
    pub fn with_notes(self, notes: Vec<String>) -> Self {
        Self { notes, ..self }
    }
}

/// Why [`MESH_LISTEN`] could not turn this machine's bridge on: the `data`
/// of [`crate::ErrorCode::CannotListen`], whose message says what a person
/// does about it. Each is something on this machine for a person to
/// enable, so a client shows it as one prompt. Protocol minors may add
/// reasons.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ListenRefusal {
    /// Neither Tailscale nor NetBird gave this machine an address for the
    /// bridge: `why` says what each answered. Connect one of them, or set
    /// the bridge up on an address of your choosing with
    /// `rho daemon bridge setup --http`.
    NoOverlayAddress { why: String },
    /// Another program listens on `address`, where the bridge would.
    PortTaken { address: String },
    /// The bridge's service file, at `path`, was saved by hand, so rho
    /// leaves it alone and cannot tell where it listens.
    SavedByHand { path: String },
    /// The bridge's service file, at `path`, was written by a
    /// `rho daemon bridge setup` that did not record where it listens, as
    /// before rho 3.12, or holds a record this rho cannot read. Running
    /// setup again, with the flags it was run with, records it; rho does
    /// not replace a bridge it cannot read.
    SetUpByEarlierRho { path: String },
    /// The bridge was set up on `address`, which this machine no longer
    /// has, as when its overlay is disconnected or gave it another address.
    AddressGone { address: String },
    /// An earlier daemon does not run the bridge as a service on this OS.
    // NEXT_MAJOR(rho-protocol): remove; the daemon listens itself on every OS.
    Unsupported,
    /// The service manager did not start the bridge, or it did not answer:
    /// `why`.
    NotStarted { why: String },
    /// A reason a newer daemon names.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl ListenRefusal {
    /// The reason `error` carries, when it is a
    /// [`crate::ErrorCode::CannotListen`] whose `data` this crate reads.
    pub fn of(error: &crate::RpcError) -> Option<Self> {
        if error.error_code() != Some(crate::ErrorCode::CannotListen) {
            return None;
        }
        serde_json::from_value(error.data.clone()?).ok()
    }
}

/// Params of [`MESH_RENAME`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshRenameParams {
    /// The machine's new name: 1 to 64 characters, no control characters,
    /// and not only spaces; leading and trailing spaces are dropped.
    /// Others is [`crate::ErrorCode::InvalidParams`].
    pub name: String,
}

impl MeshRenameParams {
    /// Renaming this machine `name`.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

/// Result of [`MESH_RENAME`]. Protocol minors may add optional fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshRenameResponse {
    /// This machine, as every hello names it from now on.
    pub this_machine: DaemonIdentity,
}

impl MeshRenameResponse {
    /// This machine is now `this_machine`.
    pub fn new(this_machine: DaemonIdentity) -> Self {
        Self { this_machine }
    }
}

#[cfg(test)]
#[path = "mesh_tests.rs"]
mod tests;
