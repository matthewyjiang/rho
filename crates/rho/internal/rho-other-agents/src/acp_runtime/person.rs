//! The person who attends a run: who the driver hands what the agent asks
//! a person for (a tool approval, a plan approval, a form), and whose answer
//! it sends back to the agent.
//!
//! A run nobody attends has no [`Person`]: its policy answers every ask
//! itself, and the driver advertises no elicitation, so the agent never asks
//! a question nobody would answer.

use std::collections::HashSet;

use rho_sdk::{ApprovalDecision, HostInputRefusal, HostInputRequest, HostInputResponse};
use tokio::sync::{mpsc, oneshot};

use crate::permission::PermissionMode;

/// Whether a person attends a run, decided when its session opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attendance {
    /// A person answers what the session's agent asks: one who opened it, or
    /// anyone, for a session that reports to the one that started it.
    Attended,
    /// Nobody answers: the run's policy answers every ask itself.
    Unattended,
}

impl Attendance {
    /// A delegated tool approver does not attend forms.
    pub(crate) fn for_forms(person: Option<&Person>) -> Self {
        Self::of(person.filter(|person| !person.tools_only))
    }

    /// A run's attendance: attended when it has a person to ask.
    pub(crate) fn of(person: Option<&Person>) -> Self {
        match person {
            Some(_) => Self::Attended,
            None => Self::Unattended,
        }
    }
}

/// What an agent asks the person.
#[derive(Debug)]
pub enum PersonAsk {
    /// May the agent run its tool call `tool_call`?
    Tool { tool_call: String, asked: AskedCall },
    /// May the agent leave plan mode to carry out `plan` in mode `to`?
    PlanExit {
        tool_call: String,
        plan: String,
        to: PermissionMode,
    },
    /// The agent's form, as Rho's questions, asked by tool call `tool_call`
    /// when one did.
    Form {
        tool_call: Option<String>,
        request: HostInputRequest,
    },
}

/// A tool call as the person is asked about it.
#[derive(Debug, PartialEq)]
pub struct AskedCall {
    /// What it does, when the agent said.
    pub title: Option<String>,
    /// What an approval for the session covers: every later ask with the
    /// same. `None` when it covers none, so each is asked about.
    pub covers: Option<String>,
}

/// Grants kept by the owner of one ACP session (one run for a child).
#[derive(Default)]
pub struct ToolGrants(HashSet<String>);

impl ToolGrants {
    pub fn allows(&self, asked: &AskedCall) -> bool {
        asked
            .covers
            .as_ref()
            .is_some_and(|key| self.0.contains(key))
    }

    /// Only Rho remembers a grant. The adapter always hears a one-shot answer.
    pub fn decide(&mut self, decision: ApprovalDecision, covers: Option<String>) -> PersonAnswer {
        match decision {
            ApprovalDecision::AllowOnce => PersonAnswer::Allow,
            ApprovalDecision::AllowForSession => {
                self.0.extend(covers);
                PersonAnswer::Allow
            }
            _ => PersonAnswer::Deny,
        }
    }
}

/// The person's answer to a [`PersonAsk`].
#[derive(Debug, PartialEq)]
pub enum PersonAnswer {
    /// Run the tool call; a plan exit's approval.
    Allow,
    /// Do not; for a plan exit, keep planning.
    Deny,
    /// The answers to a form, or why there are none.
    Form(Result<HostInputResponse, HostInputRefusal>),
}

/// What the person hears of a run.
pub enum Heard {
    /// An ask, which waits for their answer.
    Asked(Asked),
    /// The agent left plan mode for this mode, as the person approved: the
    /// run's later asks, and its later runs, are that mode's.
    LeftPlan(PermissionMode),
}

/// One ask on its way to the person, with where the answer goes.
pub struct Asked {
    pub ask: PersonAsk,
    pub reply: oneshot::Sender<PersonAnswer>,
}

/// The line to the person who attends a run.
#[derive(Clone)]
pub struct Person {
    heard: mpsc::UnboundedSender<Heard>,
    tools_only: bool,
}

impl Person {
    /// A person who hears the run on the receiver.
    pub fn channel() -> (Self, mpsc::UnboundedReceiver<Heard>) {
        let (heard, receiver) = mpsc::unbounded_channel();
        (
            Self {
                heard,
                tools_only: false,
            },
            receiver,
        )
    }

    /// A delegated run may ask for tool approval, not a form or plan exit.
    pub fn tool_approvals() -> (Self, mpsc::UnboundedReceiver<Heard>) {
        let (heard, receiver) = mpsc::unbounded_channel();
        (
            Self {
                heard,
                tools_only: true,
            },
            receiver,
        )
    }

    /// Tells the person the agent left plan mode for `mode`.
    pub(crate) fn left_plan(&self, mode: PermissionMode) {
        // A person's side that went away hears nothing more.
        let _ = self.heard.send(Heard::LeftPlan(mode));
    }

    /// Asks `ask`. `None` once nobody will answer: the person's side went
    /// away, or withdrew the ask.
    pub(crate) fn ask(
        &self,
        ask: PersonAsk,
    ) -> impl std::future::Future<Output = Option<PersonAnswer>> + Send + 'static {
        let (reply, answer) = oneshot::channel();
        let sent = (!self.tools_only || matches!(ask, PersonAsk::Tool { .. }))
            && self.heard.send(Heard::Asked(Asked { ask, reply })).is_ok();
        async move {
            match sent {
                true => answer.await.ok(),
                false => None,
            }
        }
    }
}
