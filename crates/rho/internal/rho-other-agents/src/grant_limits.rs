use std::path::PathBuf;

use crate::permission::PermissionMode;
use serde::{Deserialize, Serialize};

/// The workspaces a grant reaches.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Workspaces {
    Any,
    /// These directories and everything under them, as canonical paths,
    /// or, for a linked machine's, as named for it (`rho mcp token rotate
    /// --machine NAME:PATH`), which that machine holds its resolved
    /// workspaces to.
    Only(Vec<PathBuf>),
}

impl Workspaces {
    /// Whether `workspace`, a canonical path, is one the grant reaches,
    /// however each is written: a Windows root and workspace, here or on a
    /// linked machine, may differ by the verbatim prefix or by separators.
    pub fn allows(&self, workspace: &std::path::Path) -> bool {
        match self {
            Self::Any => true,
            Self::Only(allowed) => allowed
                .iter()
                .any(|root| crate::paths::is_within(workspace, root)),
        }
    }

    /// The workspaces either reaches.
    pub fn union(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Any, _) | (_, Self::Any) => Self::Any,
            (Self::Only(left), Self::Only(right)) => {
                let mut either: Vec<PathBuf> = left.iter().chain(right).cloned().collect();
                either.sort();
                either.dedup();
                Self::Only(either)
            }
        }
    }
}

/// The most permissive permission mode a scope lets the sessions it starts
/// or prompts run in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ModeCap(pub PermissionMode);

impl ModeCap {
    /// What stands in for a mode nobody knows.
    pub const STRICTEST: Self = Self(PermissionMode::Plan);

    /// Whether a session in `mode` runs within the cap.
    pub fn allows(self, mode: PermissionMode) -> bool {
        mode.restrictiveness_rank() <= self.0.restrictiveness_rank()
    }

    /// The cap a wire grant names, `mode`: one this rho does not know is
    /// read as the most restrictive, never as no cap.
    pub fn from_wire(mode: rho_protocol::PermissionMode) -> Self {
        PermissionMode::try_from(mode).map_or(Self::STRICTEST, Self)
    }

    /// The more restrictive of two caps.
    pub fn lower(self, other: Self) -> Self {
        if other.0.restrictiveness_rank() < self.0.restrictiveness_rank() {
            other
        } else {
            self
        }
    }
}

impl TryFrom<String> for ModeCap {
    type Error = String;

    fn try_from(mode: String) -> Result<Self, String> {
        mode.parse()
            .map(Self)
            .map_err(|_| format!("{mode:?} is not a permission mode"))
    }
}

impl From<ModeCap> for String {
    fn from(cap: ModeCap) -> Self {
        cap.0.as_str().to_owned()
    }
}

impl Workspaces {
    /// The workspaces both reach: of two nested roots, the deeper one.
    pub fn intersect(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Any, reached) | (reached, Self::Any) => reached.clone(),
            (Self::Only(left), Self::Only(right)) => {
                let mut both: Vec<PathBuf> = left
                    .iter()
                    .filter(|root| other.allows(root))
                    .chain(right.iter().filter(|root| self.allows(root)))
                    .cloned()
                    .collect();
                both.sort();
                both.dedup();
                Self::Only(both)
            }
        }
    }
}

impl From<rho_protocol::GrantWorkspaces> for Workspaces {
    fn from(workspaces: rho_protocol::GrantWorkspaces) -> Self {
        match workspaces {
            rho_protocol::GrantWorkspaces::Any => Self::Any,
            rho_protocol::GrantWorkspaces::Only(roots) => Self::Only(roots),
        }
    }
}

impl From<Workspaces> for rho_protocol::GrantWorkspaces {
    fn from(workspaces: Workspaces) -> Self {
        match workspaces {
            Workspaces::Any => Self::Any,
            Workspaces::Only(roots) => Self::Only(roots),
        }
    }
}
