use std::{fmt, str::FromStr};

use rho_sdk::{CapabilityKind, PolicyDecision};
use serde::{Deserialize, Serialize};

/// Lightweight permission mode that gates the model's most sensitive actions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PermissionMode {
    /// Current behavior: no policy checks; all capabilities are allowed.
    #[default]
    Bypass,
    /// Same capability gate as [`Self::AllowEdits`]; remaining writes, process
    /// execution, reads outside configured workspace roots, and unrecognized
    /// capability classes require classifier approval. In-workspace writes to
    /// git-tracked files and later writes to a path already allowed this
    /// session skip the classifier.
    Auto,
    /// Known workspace-scoped reads, the user's global instruction surfaces,
    /// network access, skills, instruction discovery, and in-workspace writes
    /// to git-tracked files are free. Later writes to a path already allowed
    /// this session are also free. Other writes, process execution, reads
    /// outside configured workspace roots, and unrecognized capability classes
    /// require interactive approval.
    AllowEdits,
    /// Model may investigate the workspace and the user's global instruction
    /// surfaces, but cannot change state. Those reads, network, skill, and
    /// instruction-discovery capabilities are allowed; writes, process
    /// execution, other reads outside configured workspace roots, and
    /// unrecognized capability classes are denied.
    Plan,
    /// Known workspace-scoped reads, the user's global instruction surfaces,
    /// network access, skills, and instruction discovery are free; writes,
    /// process execution, other reads outside configured workspace roots, and
    /// unrecognized capability classes require interactive approval.
    Supervised,
}

/// A wire permission mode this rho does not know, such as one a newer
/// daemon or client sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnknownMode;

impl TryFrom<rho_protocol::PermissionMode> for PermissionMode {
    type Error = UnknownMode;

    fn try_from(mode: rho_protocol::PermissionMode) -> Result<Self, UnknownMode> {
        match mode {
            rho_protocol::PermissionMode::Bypass => Ok(Self::Bypass),
            rho_protocol::PermissionMode::Auto => Ok(Self::Auto),
            rho_protocol::PermissionMode::AllowEdits => Ok(Self::AllowEdits),
            rho_protocol::PermissionMode::Plan => Ok(Self::Plan),
            rho_protocol::PermissionMode::Supervised => Ok(Self::Supervised),
            // `rho_protocol::PermissionMode` is non-exhaustive.
            _ => Err(UnknownMode),
        }
    }
}

impl From<PermissionMode> for rho_protocol::PermissionMode {
    fn from(mode: PermissionMode) -> Self {
        match mode {
            PermissionMode::Bypass => Self::Bypass,
            PermissionMode::Auto => Self::Auto,
            PermissionMode::AllowEdits => Self::AllowEdits,
            PermissionMode::Plan => Self::Plan,
            PermissionMode::Supervised => Self::Supervised,
        }
    }
}

impl PermissionMode {
    pub const ALL: [Self; 5] = [
        Self::Bypass,
        Self::Auto,
        Self::AllowEdits,
        Self::Plan,
        Self::Supervised,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bypass => "bypass",
            Self::Auto => "auto",
            Self::AllowEdits => "allow_edits",
            Self::Plan => "plan",
            Self::Supervised => "supervised",
        }
    }

    /// What it lets agents do, in a sentence for a person who picks one.
    pub fn description(self) -> &'static str {
        match self {
            Self::Bypass => "Agents run commands and edit files without asking.",
            Self::Auto => {
                "Classifier reviews new files, processes, and outside-workspace reads; tracked and already-approved workspace edits are free."
            }
            Self::AllowEdits => {
                "Tracked and already-approved workspace edits are free; ask before new files, processes, and outside-workspace reads."
            }
            Self::Plan => {
                "Investigate the workspace; writes, processes, and outside-workspace reads are denied."
            }
            Self::Supervised => {
                "Ask before writes, processes, and outside-workspace reads."
            }
        }
    }

    /// Human-facing label shown in settings and TUI pickers.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Bypass => "Bypass",
            Self::Auto => "Auto",
            Self::AllowEdits => "Allow edits",
            Self::Plan => "Plan",
            Self::Supervised => "Supervised",
        }
    }

    /// Lower is more restrictive. Used to compose a frozen ceiling with the
    /// current session mode.
    pub const fn restrictiveness_rank(self) -> u8 {
        match self {
            Self::Plan => 0,
            Self::Supervised => 1,
            Self::AllowEdits => 2,
            Self::Auto => 3,
            Self::Bypass => 4,
        }
    }

    /// `modes`, strictest first, as [`Self::restrictiveness_rank`] ranks
    /// them: the order the protocol lists a runtime's modes in.
    pub fn strictest_first(modes: impl IntoIterator<Item = Self>) -> Vec<Self> {
        let mut modes: Vec<_> = modes.into_iter().collect();
        modes.sort_by_key(|mode| mode.restrictiveness_rank());
        modes
    }

    /// The mode of `admitted` closest to this one that is at least as
    /// strict: this one when admitted, else the least restrictive of the
    /// stricter ones; `None` when `admitted` holds none at least as strict,
    /// so nothing stricter can stand in for it.
    pub fn closest_at_least_as_strict(
        self,
        admitted: impl IntoIterator<Item = Self>,
    ) -> Option<Self> {
        admitted
            .into_iter()
            .filter(|mode| mode.restrictiveness_rank() <= self.restrictiveness_rank())
            .max_by_key(|mode| mode.restrictiveness_rank())
    }

    /// Remaining gate for a read that resolved outside configured workspace
    /// roots. Bypass is unused here because it never installs a workspace policy.
    pub fn outside_workspace_read_decision(self) -> PolicyDecision {
        match self {
            Self::Bypass => PolicyDecision::Allow,
            Self::Plan => PolicyDecision::Deny {
                reason: "read outside the workspace is not allowed in plan mode".into(),
            },
            Self::Auto | Self::AllowEdits | Self::Supervised => PolicyDecision::RequireApproval {
                reason: String::new(),
            },
        }
    }

    /// Pure kind mapping: the default decision when request details do not
    /// refine it. This is **not** authorization for [`CapabilityKind::Read`].
    /// Read and instruction-discovery requests are location-sensitive and must
    /// go through `ModePolicy::evaluate`. Callers that treat
    /// `decision_for(Read) == Allow` as "no remaining gate" will miss the
    /// outside-workspace read check.
    ///
    /// `ModePolicy::evaluate` may allow in-workspace writes to git-tracked
    /// files, and later writes to a path already allowed this session, for
    /// [`Self::Auto`] and [`Self::AllowEdits`].
    ///
    /// The wildcard arms intentionally fail closed if the non-exhaustive SDK
    /// enum gains a capability this application has not classified yet.
    pub fn decision_for(self, kind: CapabilityKind) -> PolicyDecision {
        match self {
            Self::Bypass => PolicyDecision::Allow,
            Self::Plan => match kind {
                CapabilityKind::Write | CapabilityKind::Process => PolicyDecision::Deny {
                    reason: "capability is not allowed in plan mode".into(),
                },
                // Starting or driving another session is acting, not
                // planning.
                CapabilityKind::SessionControl => PolicyDecision::Deny {
                    reason: "session control is not allowed in plan mode".into(),
                },
                CapabilityKind::Tool => PolicyDecision::Deny {
                    reason: "this tool can make changes, which is not allowed in plan mode".into(),
                },
                CapabilityKind::Read
                | CapabilityKind::Network
                | CapabilityKind::Skill
                | CapabilityKind::InstructionDiscovery => PolicyDecision::Allow,
                _ => PolicyDecision::Deny {
                    reason: "unknown capability is not allowed in plan mode".into(),
                },
            },
            Self::Auto | Self::AllowEdits | Self::Supervised => match kind {
                // Empty reason: the approval prompt itself is the signal. Keep a
                // specific reason only when it adds information the chrome lacks.
                CapabilityKind::Write
                | CapabilityKind::Process
                | CapabilityKind::SessionControl
                | CapabilityKind::Tool => PolicyDecision::RequireApproval {
                    reason: String::new(),
                },
                CapabilityKind::Read
                | CapabilityKind::Network
                | CapabilityKind::Skill
                | CapabilityKind::InstructionDiscovery => PolicyDecision::Allow,
                _ => PolicyDecision::RequireApproval {
                    reason: "unknown capability requires host approval".into(),
                },
            },
        }
    }

    /// The decision for acting on a web page, such as a browser click or a
    /// form submit: denied in [`Self::Plan`], which only reads, and decided
    /// as any network access otherwise.
    pub fn page_action_decision(self) -> PolicyDecision {
        match self {
            Self::Plan => PolicyDecision::Deny {
                reason: "acting on a page is not allowed in plan mode".into(),
            },
            Self::Bypass | Self::Auto | Self::AllowEdits | Self::Supervised => {
                self.decision_for(CapabilityKind::Network)
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionModeParseError {
    value: String,
}

impl fmt::Display for PermissionModeParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "unknown permission mode {:?}; expected bypass, auto, allow_edits, plan, or supervised",
            self.value
        )
    }
}

impl std::error::Error for PermissionModeParseError {}

impl FromStr for PermissionMode {
    type Err = PermissionModeParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "bypass" => Ok(Self::Bypass),
            "auto" => Ok(Self::Auto),
            "allow_edits" | "allow-edits" => Ok(Self::AllowEdits),
            "plan" => Ok(Self::Plan),
            "supervised" => Ok(Self::Supervised),
            _ => Err(PermissionModeParseError {
                value: value.to_string(),
            }),
        }
    }
}

impl Serialize for PermissionMode {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for PermissionMode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        value.parse().map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for PermissionMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg(test)]
#[path = "permission_tests.rs"]
mod tests;
