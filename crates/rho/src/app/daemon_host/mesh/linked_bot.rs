//! What the bot of a linked machine may do in folders here
//! (`rho/bot/linked/*`): only what a session that machine starts here could.
//! So its grant has to let it start sessions, and in that folder.

use rho_protocol::{
    methods::{BOT_LINKED_FOLDER, BOT_LINKED_READ},
    BotLinkedFolder, BotLinkedFolderParams, BotLinkedFolderResponse, BotLinkedReadParams,
    BotLinkedReadResponse, BotLinkedWork, DaemonIdentity, RpcError,
};

use super::{linked::Driving, Mesh};
use crate::{
    app::{
        bot::{is_project, Lent, NotLent},
        daemon_host::auth::off_workers,
    },
    caller_context::Workspaces,
};

impl Mesh {
    pub(super) async fn folder_for_bot(
        &self,
        peer: &DaemonIdentity,
        BotLinkedFolderParams { folder, .. }: BotLinkedFolderParams,
    ) -> Result<BotLinkedFolderResponse, RpcError> {
        let driving = self.may_drive(peer, BOT_LINKED_FOLDER).await?;
        let Driving::Within(sessions, limit) = driving else {
            return Ok(BotLinkedFolderResponse::SessionsOff);
        };
        let bots = sessions.bot()?.clone();
        let workspaces = limit.workspaces.clone();
        let lent = off_workers(move || {
            let lent = bots.lend(&folder, &workspaces)?;
            Ok((is_project(&lent.path), lent))
        });
        let (is_project, Lent { path, shown, lead }) = match lent.await? {
            Ok(lent) => lent,
            Err(NotLent::OutsideLink) => return Ok(BotLinkedFolderResponse::OutsideLink),
            Err(NotLent::NotReadable) => return Ok(BotLinkedFolderResponse::NotReadable),
        };
        let work = if matches!(limit.workspaces, Workspaces::Only(_)) {
            BotLinkedWork::NoWorktrees
        } else if !is_project {
            BotLinkedWork::NoRepository
        } else {
            let mode = sessions.opens_in(&limit).await?.into();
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
        let driving = self.may_drive(peer, BOT_LINKED_READ).await?;
        let Driving::Within(sessions, limit) = driving else {
            return Ok(BotLinkedReadResponse::NotAllowed);
        };
        let bots = sessions.bot()?;
        let max_bytes = sessions.max_output_bytes();
        Ok(bots.read_lent(params, limit.workspaces, max_bytes).await)
    }
}
