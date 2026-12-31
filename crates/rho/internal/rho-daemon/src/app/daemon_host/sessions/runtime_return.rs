//! The way back of `runtime_switch.rs`: a session Claude Code runs moves to
//! Rho's loop, in place.
//!
//! Rho keeps each prompt and final reply of such a session in its file, and the
//! session goes on from those, with a summary Claude writes in the conversation
//! it had, or, when it can't, the model the session moves to
//! (`session_runtime/from_agent.rs`). What else Claude did stays in the journal
//! in the session's agent folder, which nothing here touches.
//!
//! Everything that refuses the switch is checked first, then the handoff's one
//! node saved, which says all the reopen on Rho's loop reads. A restart before
//! it finds the session on Claude Code as it was; one after it opens the
//! session on Rho's loop.

use std::sync::Arc;

use rho_protocol::{self as wire, ErrorCode, PermissionModeChange, RpcError};
use rho_sessions::{
    app::{
        background_delivery::CountedWork,
        served_tools::delivery,
        session_events::CompactionEnd,
        session_runtime::{turn_error, RhoSuccessor},
    },
    display_transcript::side_label,
};

use super::{
    acp_turns::AcpTurns,
    configure::{selection_for, setting_error},
    open::config_for_saved,
    open_agent::bind_returned_agent,
    runtime_switch::{could_not_switch, HandedOver},
    stopping,
    store::store_blocking,
    LoadedSession, Sessions,
};
use rho_other_agents::agent_runtime::AgentRuntime;

impl Sessions {
    /// Hands `session`'s conversation off from its agent, which `turns` runs,
    /// to `model` on Rho's loop, on `auth` when the change names one, for the
    /// session to reopen there. Refused, changing nothing, when it has no
    /// message yet, when what its agent started can't move, or when Rho's
    /// loop can't run its agent or the model. It keeps its mode, or takes the
    /// closest stricter one that can run there.
    pub(super) async fn hand_off_to_rho(
        &self,
        session: &Arc<LoadedSession>,
        turns: &mut AcpTurns,
        (model, auth): (&wire::ModelRef, Option<&str>),
    ) -> Result<HandedOver, RpcError> {
        let refused = |why: &str| {
            Err(could_not_switch(
                AgentRuntime::Rho,
                ErrorCode::InvalidParams,
                why,
            ))
        };
        // From here on the session's cancel reaches the switch.
        let prompt = session.handle.begin_change();
        // A run that ended may still be writing what the summary reads.
        if let Some(mut writer) = turns.writer().cloned() {
            tokio::select! {
                () = self.stopping.cancelled() => return Err(stopping()),
                () = async { while writer.changed().await.is_ok() {} } => {}
            }
        }
        let unmovable = turns.served().is_some_and(|served| {
            delivery::has_work(session.id.as_str(), served, CountedWork::Unmovable)
        });
        if unmovable {
            return refused(
                "background work it started still runs or has a result it hasn't read; wait for it or stop it, then switch",
            );
        }
        let leaving = turns.leaving(&session.environment, crate::usage::ledger(cfg!(test)));
        if leaving.history.is_empty() {
            return refused("the session has no message yet; start a new session on it instead");
        }
        // As the reopen reads it, so nothing passes here that fails there.
        let config = config_for_saved(&self.settings).await?;
        let bound = {
            let (cwd, config, stored, environment) = (
                session.workspace.clone(),
                Arc::clone(&config),
                Arc::clone(turns.file()),
                session.environment.clone(),
            );
            store_blocking("bind the agent", move || {
                bind_returned_agent(&cwd, &config, &stored, &environment)
            })
            .await?
        };
        let agent = match bound {
            Ok(agent) => agent,
            Err(why) => return refused(&why),
        };
        let own = agent.rho_config().unwrap_or(&config);
        let (selection, origin) =
            selection_for(model, auth, own, session.environment.credentials()).await?;
        let mode = turns.permission_mode();
        let successor = RhoSuccessor::ready(
            &leaving,
            (&selection, origin),
            mode,
            own,
            self.settings.agent_path(),
        )
        .await
        .map_err(setting_error)?;

        let mut handoff = wire::ContextHandoff::new(turns.side(), successor.side());
        let settled = successor.permission_mode();
        if settled != mode {
            handoff = handoff.with_permission_mode_change(PermissionModeChange::new(
                mode.into(),
                settled.into(),
            ));
        }
        let (from, to) = (side_label(&handoff.from), side_label(&handoff.to));
        let failed = |why: &str| {
            RpcError::new(
                ErrorCode::HandoffFailed,
                format!("could not hand off to {to}: {why}; still on {from}"),
            )
        };
        let started = session.live().handoff_started(handoff.clone());
        session.feed.publish(started);
        let ended = async {
            let Some(taken) = successor.take_over(&leaving, handoff, &prompt).await? else {
                return Ok(None);
            };
            // Held until the node that records the choice is saved.
            let _change = self.choices.changes.lock().await;
            let children = self
                .choice_on_rho(session)
                .await
                .map_err(|error| anyhow::anyhow!(error.message))?;
            super::in_place(|| successor.save(&leaving, &taken, &children))?;
            Ok(Some(taken))
        }
        .await;
        let (end, answer) = match ended {
            Ok(Some(taken)) => (
                CompactionEnd::TakenOver {
                    counts: *taken.counts(),
                    handoff: taken.handoff().clone(),
                },
                Ok(()),
            ),
            Ok(None) => (CompactionEnd::Cancelled, Err(failed("it was cancelled"))),
            Err(error) => {
                let error: anyhow::Error = error;
                let shown = turn_error(&error, &config).message;
                (CompactionEnd::Failed(shown.clone()), Err(failed(&shown)))
            }
        };
        let ended = session.live().compaction_ended(end);
        let ended = super::cost::priced(ended, &session.id).await;
        session.feed.publish(ended);
        answer.map(|()| HandedOver {
            to,
            moves_children: true,
        })
    }
}
