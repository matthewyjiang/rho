//! Removing a machine from every machine (`docs/mesh.md`, "Removing a
//! machine from every machine"), both sides of it.
//!
//! On the machine a person removes it on, `rho/mesh/remove_everywhere`
//! ([`Mesh::remove_from_all`]): a command for each other linked machine to
//! unlink it ([`PeerCommand::UnlinkPeer`]) is kept in the outbox first, so
//! nothing is unlinked here that the others are not told of, and then the
//! machine is unlinked here, as `rho/mesh/unlink` would. The outbox sends
//! each command once its machine is connected and its rho takes it, and
//! until that machine answers, `rho/mesh/list` lists the removal as pending
//! on it ([`Mesh::pending_removals`]).
//!
//! On each other machine, `rho/mesh/unlink_peer` ([`Mesh::unlink_for_peer`]):
//! any linked machine's own connection may ask, whatever its grant, as
//! taking access away only narrows what any machine may do. The machine is
//! unlinked as a person here would unlink it, and told so, unless the link
//! was made after the removal ([`reaches`]).
//!
//! A removal is taken back by linking the machine again: on the machine
//! that removed it, the outbox drops each command owed for it once the
//! links read show another link with it than the one removed
//! ([`crate::app::mesh::outbox::Outbox::drop_taken_back`]); a command
//! already sent finds the new link there, and leaves it.

use rho_protocol::{
    methods::MESH_UNLINK_PEER, Caller, DaemonIdentity, ErrorCode, MeshRemoveEverywhereParams,
    MeshRemoveEverywhereResponse, MeshUnlinkPeerParams, MeshUnlinkedResponse, PendingRemoval,
    RpcError,
};

use super::{load_links, not_linked, Mesh, UnlinkedHere};
use crate::app::{
    daemon_host::{auth::off_workers, bridge_calls::log_failure, jobs::unix_now},
    mesh::{peer_command::PeerCommand, store::Unlink},
};

impl Mesh {
    /// Answers `rho/mesh/remove_everywhere`.
    pub(super) async fn remove_from_all(
        &self,
        caller: Caller,
        params: MeshRemoveEverywhereParams,
    ) -> Result<MeshRemoveEverywhereResponse, RpcError> {
        let removed = log_failure(
            &caller,
            "remove a machine from every machine",
            self.remove(&params.machine).await,
        )?;
        let told: Vec<&str> = removed.told.iter().map(|told| told.name.as_str()).collect();
        tracing::info!(target: "rho_coding_agent::app::daemon_host::mesh::remove",
            connection = ?caller.connection,
            client = ?caller.client.name,
            machine = %removed.removed.name,
            daemon = %removed.removed.id,
            unlinked_there = removed.unlinked_there,
            ?told,
            "removed a machine from every machine"
        );
        Ok(removed)
    }

    /// Removes linked machine `machine`, by name or daemon id, here and,
    /// through the outbox, from every other machine linked with this one.
    /// Should the machine be linked again here while this runs, its new
    /// link stays and this fails, to run again: the commands queued are
    /// dropped once the new link is finished, but a machine told meanwhile
    /// keeps the machine unlinked, the safe side.
    async fn remove(&self, machine: &str) -> Result<MeshRemoveEverywhereResponse, RpcError> {
        let outbox = self.outbox()?.clone();
        let links = off_workers(load_links).await??;
        let removed_link = links.find(machine).map_err(not_linked)?;
        let removed = removed_link.peer.clone();
        let mut told: Vec<DaemonIdentity> = links
            .kept()
            .filter(|link| link.peer.id != removed.id)
            .map(|link| DaemonIdentity::new(link.peer.id.clone(), link.name.clone()))
            .collect();
        told.sort_by(|left, right| left.name.cmp(&right.name));
        let telling = told.clone();
        let command = PeerCommand::removal(removed_link);
        let removing = removed_link.link_id();
        off_workers(move || outbox.command(&telling, &command))
            .await?
            .map_err(|error| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!(
                        "could not keep word for the linked machines to unlink {}: {error:#}; nothing was removed",
                        removed.name
                    ),
                )
            })?;
        let UnlinkedHere {
            outcome,
            unlinked_there,
        } = self
            .unlink_here(removed.id.as_str(), move |link| link.link_id() != removing)
            .await
            .map_err(|error| RpcError {
                message: format!(
                    "{}; the other machines will still unlink {}, so run this again to unlink it here",
                    error.message, removed.name
                ),
                ..error
            })?;
        match outcome {
            Unlink::Removed | Unlink::NotLinked => Ok(MeshRemoveEverywhereResponse::new(
                removed, told,
            )
            .with_unlinked_there(unlinked_there)),
            Unlink::Kept => Err(RpcError::new(
                ErrorCode::InternalError,
                format!(
                    "{} was linked again meanwhile, so it stays linked here; the other machines are told no more once its new link is finished, though any told already unlinked it; run this again to remove it",
                    removed.name
                ),
            )),
        }
    }

    /// Answers `rho/mesh/unlink_peer` for `caller`, which must be a linked
    /// machine's own connection.
    pub(super) async fn unlink_for_peer(
        &self,
        caller: Caller,
        params: MeshUnlinkPeerParams,
    ) -> Result<MeshUnlinkedResponse, RpcError> {
        let peer = Self::calling_machine(&caller, MESH_UNLINK_PEER)?.clone();
        let MeshUnlinkPeerParams {
            machine,
            removed_secs_ago,
            ..
        } = params;
        if machine == peer.id {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "{} named itself; a machine unlinks this one with rho/mesh/unlinked",
                    peer.name
                ),
            ));
        }
        let asking = peer.id.clone();
        off_workers(move || {
            load_links()?
                .find(asking.as_str())
                .map(drop)
                .map_err(not_linked)
        })
        .await??;
        let now = unix_now();
        let UnlinkedHere {
            outcome,
            unlinked_there,
        } = log_failure(
            &caller,
            "unlink a machine a linked machine removed from every machine",
            self.unlink_here(machine.as_str(), move |link| {
                !reaches(link.linked_at, removed_secs_ago, now)
            })
            .await,
        )?;
        let unlinked = match outcome {
            Unlink::Kept => {
                tracing::info!(target: "rho_coding_agent::app::daemon_host::mesh::remove",
                    by = %peer.name,
                    by_daemon = %peer.id,
                    daemon = %machine,
                    removed_secs_ago,
                    "kept a link made after a linked machine removed that machine from every machine"
                );
                false
            }
            Unlink::Removed | Unlink::NotLinked => {
                let unlinked = outcome == Unlink::Removed;
                tracing::info!(target: "rho_coding_agent::app::daemon_host::mesh::remove",
                    by = %peer.name,
                    by_daemon = %peer.id,
                    daemon = %machine,
                    unlinked,
                    unlinked_there,
                    "unlinked a machine a linked machine removed from every machine"
                );
                unlinked
            }
        };
        Ok(MeshUnlinkedResponse::new(unlinked))
    }

    /// Each machine this one removed from every machine that some linked
    /// machines have yet to unlink, as the outbox still owes them.
    pub(super) fn pending_removals(&self) -> Vec<PendingRemoval> {
        let Some(this) = &self.this else {
            return Vec::new();
        };
        let mut removals: Vec<PendingRemoval> = Vec::new();
        for (on, owed) in this.outbox.commands() {
            let machine = match owed.command {
                PeerCommand::UnlinkPeer { machine, .. } => machine,
                PeerCommand::RevokeDevice { .. } => continue,
            };
            match removals
                .iter_mut()
                .find(|removal| removal.machine.id == machine.id)
            {
                Some(removal) => removal.pending_on.push(on),
                None => removals.push(PendingRemoval::new(machine, vec![on])),
            }
        }
        removals
    }
}

/// Whether a removal made `removed_secs_ago` seconds before `now`, Unix
/// seconds by this machine's clock, reaches a link made at `linked_at`:
/// only one made no later than the second it was removed.
fn reaches(linked_at: u64, removed_secs_ago: u64, now: u64) -> bool {
    linked_at <= now.saturating_sub(removed_secs_ago)
}

#[cfg(test)]
#[path = "remove_tests.rs"]
mod tests;
