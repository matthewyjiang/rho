//! What the bot of a linked machine may do in folders here
//! (`rho/bot/linked/*`): only what a session that machine starts here could.
//! So its grant has to let it start sessions, and in that folder.

use rho_protocol::{
    methods::{BOT_LINKED_FOLDER, BOT_LINKED_READ},
    BotLinkedFolder, BotLinkedFolderParams, BotLinkedFolderResponse, BotLinkedReadParams,
    BotLinkedReadResponse, BotLinkedWork, DaemonIdentity, RpcError,
};

use super::{linked::Allowed, Mesh};
use crate::app::daemon_host::auth::off_workers;
use rho_bot::{Lent, NotLent};
use rho_other_agents::grant_limits::Workspaces;

impl Mesh {
    pub(super) async fn folder_for_bot(
        &self,
        peer: &DaemonIdentity,
        BotLinkedFolderParams { folder, .. }: BotLinkedFolderParams,
    ) -> Result<BotLinkedFolderResponse, RpcError> {
        let (sessions, allowed) = self.may_drive(peer, BOT_LINKED_FOLDER).await?;
        let Allowed::Within(limit) = allowed else {
            return Ok(BotLinkedFolderResponse::SessionsOff);
        };
        let bots = sessions.bots().legacy().clone();
        let workspaces = limit.workspaces.clone();
        let lent = off_workers(move || bots.lend(&folder, &workspaces));
        let Lent { path, shown, lead } = match lent.await? {
            Ok(lent) => lent,
            Err(NotLent::OutsideLink) => return Ok(BotLinkedFolderResponse::OutsideLink),
            Err(NotLent::NotReadable) => return Ok(BotLinkedFolderResponse::NotReadable),
        };
        let work = if matches!(limit.workspaces, Workspaces::Only(_)) {
            BotLinkedWork::NoWorktrees
        } else if !rho_git::checkout::is_whole_project(&path, rho_other_agents::paths::canonicalize)
            .await
        {
            BotLinkedWork::NoRepository
        } else {
            let mode = sessions.mode_of_linked_work(&limit).await?.into();
            BotLinkedWork::Possible { mode }
        };
        let folder = BotLinkedFolder::new(path, shown, lead, work);
        Ok(BotLinkedFolderResponse::Allowed(folder))
    }

    pub(super) async fn read_for_bot(
        &self,
        peer: &DaemonIdentity,
        params: BotLinkedReadParams,
    ) -> Result<BotLinkedReadResponse, RpcError> {
        let (sessions, allowed) = self.may_drive(peer, BOT_LINKED_READ).await?;
        let Allowed::Within(limit) = allowed else {
            return Ok(BotLinkedReadResponse::NotAllowed);
        };
        let bots = sessions.bots().legacy();
        let max_bytes = sessions.max_output_bytes();
        Ok(bots.read_lent(params, limit.workspaces, max_bytes).await)
    }
}
