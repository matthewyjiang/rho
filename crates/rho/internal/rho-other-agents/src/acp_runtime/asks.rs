//! What the agent of a run asks the person who attends it (`person.rs`):
//! put to them without holding up the turn's other messages, and answered
//! to the agent once they settle. A run nobody attends, or one being
//! cancelled, asks nobody: its policy's answer, or `cancelled`, goes back.

use std::{collections::HashSet, future::Future, pin::Pin, sync::Mutex};

use agent_client_protocol::{
    v1::schema::{
        CreateElicitationRequest, CreateElicitationResponse, ElicitationAction,
        RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse, ToolCallId,
    },
    Error, RequestCancellation,
};
use rho_tools::cancellation::RunCancellation;
use serde_json::Value;

use super::{
    deciders::Deciders,
    elicitation::AgentForm,
    permission::{choose_option, is_allowed, Asking, PermissionDecision},
    person::{AskedCall, Person, PersonAnswer, PersonAsk},
    policy::AcpAgentPolicy,
};

/// The plan of a plan exit whose input carries none, as Claude's may not:
/// what the agent showed before it holds it.
const PLAN_SHOWN_BEFORE: &str =
    "The agent asks to leave plan mode and carry out the plan it drafted above.";

/// Where the answer to one of the agent's requests goes, in v1 form: the
/// v1 client responds with it, and the v2 client responds with its v2 form.
pub(super) struct Reply<T> {
    respond: Box<dyn FnOnce(T) -> Result<(), Error> + Send>,
    /// Set once the agent no longer waits for the answer
    /// (`$/cancel_request`), as when it aborts the tool call it asks for.
    withdrawn: RequestCancellation,
}

impl<T> Reply<T> {
    pub(super) fn new(
        withdrawn: RequestCancellation,
        respond: impl FnOnce(T) -> Result<(), Error> + Send + 'static,
    ) -> Self {
        Self {
            respond: Box::new(respond),
            withdrawn,
        }
    }

    fn send(self, answer: T) -> Result<(), Error> {
        (self.respond)(answer)
    }
}

/// Who a session's asks go to while one message is dispatched.
#[derive(Clone, Copy)]
pub(super) struct Asker<'a> {
    pub(super) person: Option<&'a Person>,
    pub(super) cancellation: &'a RunCancellation,
    /// The turn is being cancelled: every ask is answered `cancelled`.
    pub(super) cancelled_by_us: bool,
}

/// An [`Asker`] with a person to ask.
pub(super) struct Attended<'a> {
    person: &'a Person,
    cancellation: &'a RunCancellation,
}

/// An ask put to the person, settled once they answer, the run stops, or
/// the ask is withdrawn.
pub(super) type PendingAsk<'a> = Pin<Box<dyn Future<Output = SettledAsk<'a>> + Send + 'a>>;

/// An ask the person settled, with the request it answers.
pub(super) struct SettledAsk<'a> {
    person: &'a Person,
    reply: AskReply,
    /// `None` when nobody answers any more.
    answer: Option<PersonAnswer>,
}

enum AskReply {
    Permission {
        responder: Reply<RequestPermissionResponse>,
        request: Box<RequestPermissionRequest>,
        asking: Asking,
    },
    Form {
        responder: Reply<CreateElicitationResponse>,
        form: AgentForm,
    },
}

impl<'a> Asker<'a> {
    /// The person to ask; `None` when nobody attends the run, or it is
    /// being cancelled.
    pub(super) fn attended(self) -> Option<Attended<'a>> {
        match (self.person, self.cancelled_by_us) {
            (Some(person), false) => Some(Attended {
                person,
                cancellation: self.cancellation,
            }),
            (Some(_), true) | (None, _) => None,
        }
    }
}

impl<'a> Attended<'a> {
    /// Puts `request`, of the tool call `asked`, to the person, as `asking`
    /// says.
    pub(super) fn permission(
        self,
        request: RequestPermissionRequest,
        responder: Reply<RequestPermissionResponse>,
        asking: Asking,
        asked: AskedCall,
    ) -> PendingAsk<'a> {
        let ask = person_ask(&request, asking, asked);
        let reply = AskReply::Permission {
            responder,
            request: Box::new(request),
            asking,
        };
        self.put(ask, reply)
    }

    /// Puts the agent's `form`, which the person sees as `ask`, to them.
    pub(super) fn form(
        self,
        form: AgentForm,
        ask: PersonAsk,
        responder: Reply<CreateElicitationResponse>,
    ) -> PendingAsk<'a> {
        self.put(ask, AskReply::Form { responder, form })
    }

    fn put(self, ask: PersonAsk, reply: AskReply) -> PendingAsk<'a> {
        let Self {
            person,
            cancellation,
        } = self;
        let answer = person.ask(ask);
        let withdrawn = match &reply {
            AskReply::Permission { responder, .. } => responder.withdrawn.clone(),
            AskReply::Form { responder, .. } => responder.withdrawn.clone(),
        };
        Box::pin(async move {
            let answer = tokio::select! {
                biased;
                // A stopped run takes no answer; the agent hears `cancelled`.
                _ = cancellation.cancelled() => None,
                // Dropping `answer` tells the person's side it is withdrawn.
                () = withdrawn.cancelled() => None,
                answer = answer => answer,
            };
            SettledAsk {
                person,
                reply,
                answer,
            }
        })
    }
}

/// The agent's permission ask `request`, decided by `deciders`: put to the
/// person when they say to ask and one attends, else answered now, failing
/// closed. A tool call it may not run is noted in `rejected`.
pub(super) fn permission<'a, P: AcpAgentPolicy>(
    request: RequestPermissionRequest,
    reply: Reply<RequestPermissionResponse>,
    deciders: &Deciders<'_, P>,
    asker: Asker<'a>,
    rejected: &mut HashSet<ToolCallId>,
) -> Result<Option<PendingAsk<'a>>, Error> {
    let decision = deciders.decide(&request);
    let outcome = match (decision, asker.attended()) {
        _ if asker.cancelled_by_us => RequestPermissionOutcome::Cancelled,
        (PermissionDecision::AskPerson(asking), Some(attended)) => {
            let asked = deciders.asked_call(&request);
            return Ok(Some(attended.permission(request, reply, asking, asked)));
        }
        // Nobody attends to ask: it fails closed.
        (
            PermissionDecision::AskPerson(_)
            | PermissionDecision::AllowOnce
            | PermissionDecision::Reject,
            _,
        ) => choose_option(decision, &request.options),
    };
    if !is_allowed(&outcome, &request.options) {
        rejected.insert(request.tool_call.tool_call_id.clone());
    }
    reply.send(RequestPermissionResponse::new(outcome))?;
    Ok(None)
}

/// The agent's form `request`: put to the person, or declined when Rho
/// cannot show it. Only a run a person attends advertised forms; any other
/// is cancelled.
pub(super) fn form<'a>(
    request: &CreateElicitationRequest,
    reply: Reply<CreateElicitationResponse>,
    asker: Asker<'a>,
) -> Result<Option<PendingAsk<'a>>, Error> {
    let Some(attended) = asker.attended() else {
        reply.send(CreateElicitationResponse::new(ElicitationAction::Cancel))?;
        return Ok(None);
    };
    match AgentForm::of(request) {
        Ok((form, ask)) => Ok(Some(attended.form(form, ask, reply))),
        Err(declined) => {
            reply.send(declined)?;
            Ok(None)
        }
    }
}

/// Answers the agent's request the person settled, noting in `rejected`
/// a tool call it may not run. A plan the agent hears approved first moves
/// `policy` to the mode it leaves plan mode for, so the agent's switch to
/// it keeps the run, and then the person hears it left.
pub(super) fn settle<P: AcpAgentPolicy>(
    settled: SettledAsk<'_>,
    policy: &Mutex<P>,
    rejected: &mut HashSet<ToolCallId>,
) -> Result<(), Error> {
    let SettledAsk {
        person,
        reply,
        answer,
    } = settled;
    let (responder, request, asking) = match reply {
        AskReply::Permission {
            responder,
            request,
            asking,
        } => (responder, request, asking),
        AskReply::Form { responder, form } => return responder.send(form.response(answer)),
    };
    let decision = match answer {
        Some(PersonAnswer::Allow) => PermissionDecision::AllowOnce,
        Some(PersonAnswer::Deny | PersonAnswer::Form(_)) => PermissionDecision::Reject,
        None => {
            rejected.insert(request.tool_call.tool_call_id.clone());
            return responder.send(RequestPermissionResponse::new(
                RequestPermissionOutcome::Cancelled,
            ));
        }
    };
    let mut outcome = choose_option(decision, &request.options);
    let mut left_plan = None;
    if let (Asking::PlanExit { to }, true) = (asking, is_allowed(&outcome, &request.options)) {
        match policy.lock().expect("ACP policy").leave_plan(to) {
            true => left_plan = Some(to),
            false => outcome = choose_option(PermissionDecision::Reject, &request.options),
        }
    }
    if !is_allowed(&outcome, &request.options) {
        rejected.insert(request.tool_call.tool_call_id.clone());
    }
    responder.send(RequestPermissionResponse::new(outcome))?;
    if let Some(mode) = left_plan {
        person.left_plan(mode);
    }
    Ok(())
}

/// What the person is asked for `request`, of the tool call `asked`, as
/// `asking` says.
fn person_ask(request: &RequestPermissionRequest, asking: Asking, asked: AskedCall) -> PersonAsk {
    let call = &request.tool_call;
    let tool_call = call.tool_call_id.to_string();
    match asking {
        Asking::Tool => PersonAsk::Tool { tool_call, asked },
        Asking::PlanExit { to } => PersonAsk::PlanExit {
            tool_call,
            plan: call
                .fields
                .raw_input
                .as_ref()
                .and_then(|input| input.get("plan"))
                .and_then(Value::as_str)
                .filter(|plan| !plan.trim().is_empty())
                .unwrap_or(PLAN_SHOWN_BEFORE)
                .to_owned(),
            to,
        },
    }
}
