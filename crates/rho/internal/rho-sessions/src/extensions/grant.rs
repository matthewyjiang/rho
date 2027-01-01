//! The reviewed digest authorizes execution. The permission lists are only
//! for showing what changed at the next review.
use super::{inventory::Scope, Definition};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(super) struct Grant {
    digest: [u8; 32],
    runs: Vec<String>,
    writes: Vec<String>,
}

pub enum Review {
    CodeChanged,
    PermissionsChanged {
        runs: Vec<String>,
        writes: Vec<String>,
    },
    Unpinned,
}

impl Grant {
    pub fn new(digest: [u8; 32], definition: Definition) -> Self {
        Self {
            digest,
            runs: definition.runs,
            writes: definition.writes,
        }
    }

    pub fn allows(scope: Scope, bytes: &[u8], digest: &[u8; 32]) -> bool {
        // Earlier project grants were the raw digest; user grants were not
        // bound to source and must never authorize a command.
        (matches!(scope, Scope::Project) && bytes == digest)
            || serde_json::from_slice::<Self>(bytes).is_ok_and(|grant| grant.digest == *digest)
    }

    pub fn review(bytes: &[u8], definition: &Definition) -> Review {
        let (runs, writes) = if let Ok(grant) = serde_json::from_slice::<Self>(bytes) {
            (grant.runs, grant.writes)
        } else if let Ok((_, runs, writes)) =
            serde_json::from_slice::<(String, Vec<String>, Vec<String>)>(bytes)
        {
            if runs == definition.runs && writes == definition.writes {
                return Review::Unpinned;
            }
            (runs, writes)
        } else {
            return Review::Unpinned;
        };
        if runs == definition.runs && writes == definition.writes {
            Review::CodeChanged
        } else {
            Review::PermissionsChanged { runs, writes }
        }
    }
}
