//! What the agent of another runtime that runs a session is doing with the
//! tools rho serves it, which two readers act on: the agent budget, which
//! lends a turn's slot only while the agent waits on those tools, or on a
//! person's answer, alone (see `budget`), and the background delivery, which
//! sends nothing into a turn while they have the agent's attention (see
//! `acp_background`). It counts, as the served tools, the budget and the
//! turn's asks tell it (see `acp_tools`, `budget` and `acp_asks`), and holds
//! the two predicates its readers act on: [`Activity::waits`] for the budget, and
//! [`Activity::served_tools_busy`] for the delivery.

use std::{collections::BTreeSet, sync::Arc};

use tokio::sync::watch;

/// The session's agent activity, as it changes. One per session, whatever
/// turn its calls came from: a call can outlive its turn.
#[derive(Clone)]
pub(super) struct AgentActivity(Arc<watch::Sender<Activity>>);

/// One look at the agent's activity.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Activity {
    /// The served calls running, a call the bridge parked included
    /// ([`AgentActivity::call_running`]).
    calls: usize,
    /// The agent's requests to the served tools whose answers are not yet
    /// ready: the agent is blocked on each
    /// ([`AgentActivity::request_outstanding`]).
    requests: usize,
    /// The agent's requests to the served tools whose answers have yet to
    /// go back: from the request until its answer is readied, or given up
    /// on, a wait for the turn's slot included, which `requests` no longer
    /// counts ([`AgentActivity::answer_pending`]).
    answers: usize,
    /// The agent's own tool calls in progress, outside the served tools, by
    /// the agent's ids, as its run last told
    /// ([`AgentActivity::set_agent_calls`]).
    agent_calls: BTreeSet<String>,
    /// What the agent asked a person on its own, each unanswered, by the
    /// tool call it asks for, when it names one
    /// ([`AgentActivity::asks_person`]).
    asks: Vec<Option<String>>,
}

impl Activity {
    /// Whether the agent waits on the served tools or a person alone:
    /// blocked on a request to the tools or on a person's answer, so it
    /// makes no model request until it has the answer, with no tool call of
    /// its own in progress that could, as a Claude Code Task subagent makes
    /// model requests while its agent waits. A call that waits for a
    /// person's approval does nothing yet, so it holds nothing back.
    pub(super) fn waits(&self) -> bool {
        let asked = |call: &String| self.asks.iter().flatten().any(|asks| asks == call);
        (self.requests > 0 || !self.asks.is_empty()) && self.agent_calls.iter().all(asked)
    }

    /// Whether the served tools have the agent's attention: a call runs, a
    /// parked one included, or a request's answer has yet to go back, as
    /// while it waits for the turn's slot.
    pub(super) fn served_tools_busy(&self) -> bool {
        self.calls > 0 || self.answers > 0
    }
}

impl Default for AgentActivity {
    fn default() -> Self {
        Self(Arc::new(watch::Sender::new(Activity::default())))
    }
}

impl AgentActivity {
    /// Counts a served call running until the guard it returns drops.
    pub(super) fn call_running(&self) -> CallRunning {
        self.0.send_modify(|activity| activity.calls += 1);
        CallRunning(self.clone())
    }

    /// Counts one of the agent's requests to the served tools outstanding
    /// until the guard it returns drops.
    pub(super) fn request_outstanding(&self) -> RequestOutstanding {
        self.0.send_modify(|activity| activity.requests += 1);
        RequestOutstanding(self.clone())
    }

    /// Counts one of the agent's requests to the served tools whose answer
    /// has yet to go back until the guard it returns drops.
    pub(super) fn answer_pending(&self) -> AnswerPending {
        self.0.send_modify(|activity| activity.answers += 1);
        AnswerPending(self.clone())
    }

    /// Counts what the agent asked a person, for its own tool call `call`
    /// when it names one, unanswered until the guard it returns drops.
    pub(super) fn asks_person(&self, call: Option<String>) -> AsksPerson {
        self.0
            .send_modify(|activity| activity.asks.push(call.clone()));
        AsksPerson(self.clone(), call)
    }

    /// The agent's own tool calls in progress, outside the served tools,
    /// are now `running`, by the agent's ids.
    pub(super) fn set_agent_calls(&self, running: BTreeSet<String>) {
        self.0.send_if_modified(|activity| {
            let changed = activity.agent_calls != running;
            activity.agent_calls = running;
            changed
        });
    }

    /// The activity now.
    pub(super) fn now(&self) -> Activity {
        self.0.borrow().clone()
    }

    /// Follows the activity as it changes. The receiver never closes while
    /// `self` lives.
    pub(super) fn watch(&self) -> watch::Receiver<Activity> {
        self.0.subscribe()
    }

    /// Resolves once `done` holds of the activity: at once when it does.
    pub(super) async fn until(&self, done: impl FnMut(&Activity) -> bool) {
        let mut activity = self.0.subscribe();
        // `self` holds the sender, so the wait ends only once `done` holds.
        let _ = activity.wait_for(done).await;
    }
}

/// A served call [`AgentActivity`] counts running, until it drops.
pub(super) struct CallRunning(AgentActivity);

impl Drop for CallRunning {
    fn drop(&mut self) {
        let Self(AgentActivity(activity)) = self;
        activity.send_modify(|activity| activity.calls -= 1);
    }
}

/// A request of the agent's [`AgentActivity`] counts outstanding, until it
/// drops.
pub(super) struct RequestOutstanding(AgentActivity);

impl Drop for RequestOutstanding {
    fn drop(&mut self) {
        let Self(AgentActivity(activity)) = self;
        activity.send_modify(|activity| activity.requests -= 1);
    }
}

/// A request of the agent's whose answer [`AgentActivity`] counts as yet to
/// go back, until it drops.
pub(super) struct AnswerPending(AgentActivity);

impl Drop for AnswerPending {
    fn drop(&mut self) {
        let Self(AgentActivity(activity)) = self;
        activity.send_modify(|activity| activity.answers -= 1);
    }
}

/// What the agent asked a person, which [`AgentActivity`] counts unanswered
/// until it drops.
pub(super) struct AsksPerson(AgentActivity, Option<String>);

impl Drop for AsksPerson {
    fn drop(&mut self) {
        let Self(AgentActivity(activity), call) = self;
        activity.send_modify(|activity| {
            if let Some(at) = activity.asks.iter().position(|asks| asks == call) {
                activity.asks.swap_remove(at);
            }
        });
    }
}
