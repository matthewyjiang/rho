//! A delegated Claude Code run. Only Supervised with a listening parent
//! installs a person: doing so in Auto or Plan would change Claude's fence.

use futures_util::{stream::FuturesUnordered, StreamExt};
use rho_other_agents::{
    acp_runtime::person::{Asked, Heard, Person, PersonAsk, ToolGrants},
    claude_runtime::{
        fence::declares_nested_agents,
        session::{run_session, ClaudeSessionRequest, SessionPersistence as ClaudePersistence},
    },
};
use rho_sdk::ApprovalDecision;

use super::{
    AgentConcurrency, ChildAsker, QueueWatch, RecordedChildren, SessionPersistence,
    SubagentHostInputBridge,
};
use crate::app::{
    agent_binding::CapacityClass, agent_concurrency::RuntimePermits,
    subagent_host_input::ChildApproval,
};

pub(super) fn configure(
    session: &mut ClaudeSessionRequest,
    persistence: SessionPersistence,
    children: Option<RecordedChildren>,
) {
    session.persistence = match persistence {
        SessionPersistence::Saved => ClaudePersistence::Keep,
        SessionPersistence::Ephemeral => ClaudePersistence::Discard,
    };
    session.overrides.runtime_children = children
        .filter(|_| declares_nested_agents(&session.tools))
        .map(|children| children.host(&session.identity, session.permission_mode));
}

pub(super) async fn supervised(
    mut session: ClaudeSessionRequest,
    asker: ChildAsker,
    bridge: SubagentHostInputBridge,
    permits: RuntimePermits,
    concurrency: AgentConcurrency,
    queue: QueueWatch,
) -> anyhow::Result<()> {
    let (person, mut heard) = Person::tool_approvals();
    session.overrides.person = Some(person);
    let runtime = session.identity.runtime;
    let cancellation = session.cancellation.clone();
    // Claude's own Task agents can still make model requests while Claude
    // waits. Keep both permits whenever the run can start one.
    let can_lend = session.overrides.runtime_children.is_none();
    let mut held = Some(permits);
    let mut grants = ToolGrants::default();
    let mut pending = FuturesUnordered::new();
    let run = run_session(session);
    tokio::pin!(run);
    loop {
        tokio::select! {
            result = &mut run => return result,
            Some(heard) = heard.recv() => {
                let Heard::Asked(Asked { ask: PersonAsk::Tool { tool_call, asked }, mut reply }) = heard else {
                    continue;
                };
                let allowed = grants.allows(&asked);
                if can_lend && !allowed {
                    held.take();
                }
                let bridge = bridge.clone();
                let asker = asker.clone();
                pending.push(async move {
                    let request = ChildApproval::Agent { runtime, tool_call, title: asked.title };
                    let decision = if allowed {
                        Some(ApprovalDecision::AllowOnce)
                    } else {
                        tokio::select! {
                            () = reply.closed() => None,
                            answer = bridge.approve(asker, request) => answer,
                        }
                    };
                    (reply, asked.covers, decision)
                });
            }
            Some((reply, covers, decision)) = pending.next() => {
                // Claude makes its next model request only once every call of
                // its last reply ended, so an answered call may run without
                // capacity while another still waits. The last one takes it
                // back, even withdrawn: the agent goes on.
                if held.is_none() && pending.is_empty() {
                    let waiting = concurrency.join_with_watch(CapacityClass::Claude, queue.clone());
                    held = tokio::select! {
                        result = &mut run => return result,
                        acquired = waiting.acquire(&cancellation) => acquired,
                    };
                    if held.is_none() {
                        continue;
                    }
                }
                if let Some(decision) = decision.filter(|_| !reply.is_closed()) {
                    let _ = reply.send(grants.decide(decision, covers));
                }
            }
        }
    }
}
