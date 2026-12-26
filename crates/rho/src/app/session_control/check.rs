//! A call in two steps: [`SessionControl::check`] parses its arguments and
//! applies every policy that does not depend on what else runs (the access
//! the action needs, the workspaces the grant reaches, the nesting depth),
//! and [`SessionControl::run`] admits it under the per-holder session cap
//! and acts. A front end that asks a person first, as the native `sessions`
//! tool does, checks before asking, so nobody approves a call the core would
//! refuse, and names the session it acts on ([`ActedOn`]).

use std::path::{Path, PathBuf};

use rho_protocol::{Ask, InputRequest, InputRequestId, QuestionAnswer, QuestionAsk, SessionId};
use serde_json::{Map, Value};

use super::{
    answer::{by_choice_values, not_open, Answerer},
    canonical,
    dispatch::parse_arguments,
    lead_folder::{self, Asked, LeadFolder, NewWorkspace},
    prompt_content,
    router::{starts_nothing_there, MachineError, Routed, Target},
    Action, AnswerParams, Caller, CancelParams, ControlError, ListParams, NewParams, PromptParams,
    ReadParams, SessionControl, SteerParams, WaitParams,
};

/// A call that passed [`SessionControl::check`].
pub(crate) struct Checked {
    pub(super) call: CheckedCall,
    acted_on: Option<ActedOn>,
}

/// A checked call's parsed arguments, each session named on its machine
/// (`at`), the params' own id as it was named.
pub(super) enum CheckedCall {
    List(ListParams),
    Read {
        params: ReadParams,
        at: Routed,
    },
    New {
        params: NewParams,
        target: Target,
        workspace: NewWorkspace,
    },
    Prompt {
        params: PromptParams,
        at: Routed,
    },
    Steer {
        params: SteerParams,
        at: Routed,
    },
    Cancel {
        at: Routed,
    },
    Wait {
        params: WaitParams,
        at: Routed,
    },
    /// `by` gives `answer` to question `request` of the session.
    Answer {
        at: Routed,
        request: InputRequestId,
        answer: QuestionAnswer,
        by: Answerer,
    },
}

/// The session a call acts on, for an approval to name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActedOn {
    pub(crate) action: Action,
    /// The linked machine it acts on, by name; `None` for this one.
    pub(crate) machine: Option<String>,
    /// The session it prompts, steers, cancels, or answers, qualified on
    /// another machine; `None` for one it starts.
    pub(crate) session: Option<SessionId>,
    /// The session's workspace, canonical, on its machine; for a start on
    /// another machine, as the call named it, and for a lead whose folder
    /// rho makes, the folder as proposed.
    pub(crate) workspace: PathBuf,
    /// What it sends: the first prompt, the prompt's or steer's text, or
    /// the answer with the request it answers.
    pub(crate) text: Option<String>,
    /// How a session it starts runs, where the call says so
    /// ([`NewParams::setup`]). Kept out of `text`, which the caller writes,
    /// so no prompt can pass for it.
    pub(crate) setup: Option<String>,
}

impl Checked {
    /// What the call acts on; `None` for an action that only watches.
    pub(crate) fn acted_on(&self) -> Option<&ActedOn> {
        self.acted_on.as_ref()
    }

    /// Whether the call goes to another machine, whose daemon tells this
    /// one of nothing yet: the caller's inbox hears of no turn it starts.
    pub(crate) fn remote(&self) -> bool {
        let target = match &self.call {
            CheckedCall::List(_) => return false,
            CheckedCall::New { target, .. } => target,
            CheckedCall::Read { at, .. }
            | CheckedCall::Prompt { at, .. }
            | CheckedCall::Steer { at, .. }
            | CheckedCall::Cancel { at }
            | CheckedCall::Wait { at, .. }
            | CheckedCall::Answer { at, .. } => &at.target,
        };
        *target != Target::Local
    }
}

impl SessionControl {
    /// Parses `arguments` for `action` and checks them for `caller`:
    /// whether its grant allows the action and reaches the session's
    /// workspace, the machine is one the caller reaches and its link is up,
    /// the session is one its daemon knows, a prompt is not empty, a start
    /// stays within the caller's nesting depth, and an answer gives answers
    /// or declines, from a calling session or an agent outside any, to a
    /// question the session has open, naming its choices by value or label.
    /// Whether a calling session may answer is the daemon's to decide, when
    /// it answers, and so is whether the answers fit the questions, and
    /// whether only the user may answer the question, which its wire ask
    /// does not say.
    ///
    /// An answer's check reads the asking session's open inputs as `wait`
    /// does, on a connection of its own that replays the session's events
    /// from its start with no deadline; a failure there fails the check, so
    /// nothing is sent.
    pub(crate) async fn check(
        &self,
        caller: &Caller,
        action: Action,
        arguments: Map<String, Value>,
    ) -> Result<Checked, ControlError> {
        caller.grant.permit(action)?;
        let acted_on = |at: &Routed, workspace, text| {
            Some(ActedOn {
                action,
                machine: at.target.machine_name().map(str::to_owned),
                session: Some(at.shown()),
                workspace,
                text,
                setup: None,
            })
        };
        let (call, acted_on) = match action {
            Action::List => {
                let params: ListParams = parse_arguments(action.name(), arguments)?;
                params.limit()?;
                (CheckedCall::List(params), None)
            }
            Action::Read => {
                let params: ReadParams = parse_arguments(action.name(), arguments)?;
                params.window()?;
                let at = self.routed(caller, &params.session)?;
                self.reach_session(caller, &at).await?;
                (CheckedCall::Read { params, at }, None)
            }
            Action::Wait => {
                let params: WaitParams = parse_arguments(action.name(), arguments)?;
                params.timeout()?;
                params.cursor()?;
                let at = self.routed(caller, &params.session)?;
                self.reach_session(caller, &at).await?;
                (CheckedCall::Wait { params, at }, None)
            }
            Action::New => {
                let mut params: NewParams = parse_arguments(action.name(), arguments)?;
                let target = self.machine(caller, params.machine.as_deref())?;
                // Refused for good before the link or the cap is asked, so
                // a caller never reads it as one that may pass.
                if let Target::Peer(machine) = &target {
                    if starts_nothing_there(caller) {
                        return Err(MachineError::NoStarter {
                            machine: machine.name.clone(),
                        }
                        .into());
                    }
                }
                let workspace = match (lead_folder::asked(&params, &target)?, &target) {
                    (Asked::LeadFolder(name), _) => {
                        NewWorkspace::LeadFolder(LeadFolder::propose(caller, name)?)
                    }
                    (Asked::Named(workspace), Target::Local) => {
                        let workspace = canonical(caller, workspace)?;
                        caller.grant.reach(&workspace)?;
                        self.keep_briefs_apart(caller, &params, &workspace).await?;
                        NewWorkspace::Named(workspace)
                    }
                    // Its machine canonicalizes it, and holds it to the
                    // folders it lets this machine use and those the
                    // caller reaches there, which it is held to here first.
                    (Asked::Named(workspace), Target::Peer(_)) => {
                        if !crate::paths::is_plain_absolute(workspace) {
                            return Err(ControlError::Invalid(format!(
                                "workspace {} is not a plain absolute path; name the folder on that machine from its root, with no `..`",
                                workspace.display()
                            )));
                        }
                        caller.on(&target).grant.reach(workspace)?;
                        NewWorkspace::Named(workspace.to_path_buf())
                    }
                };
                for repo in params.worktree.repos_mut() {
                    if let Some(at) = repository_at(caller, repo, &target)? {
                        *repo = at;
                    }
                }
                prompt_content(&params.prompt)?;
                caller.check_depth()?;
                // A machine out of reach fails now, before anyone approves.
                self.reached(&target)?;
                let acted_on = Some(ActedOn {
                    action,
                    machine: target.machine_name().map(str::to_owned),
                    session: None,
                    workspace: workspace.path().to_path_buf(),
                    text: Some(params.prompt.clone()),
                    setup: params.setup(workspace.path(), &target),
                });
                let call = CheckedCall::New {
                    params,
                    target,
                    workspace,
                };
                (call, acted_on)
            }
            Action::Prompt => {
                let params: PromptParams = parse_arguments(action.name(), arguments)?;
                let at = self.routed(caller, &params.session)?;
                let workspace = self.reach_session(caller, &at).await?;
                prompt_content(&params.prompt)?;
                let acted_on = acted_on(&at, workspace, Some(params.prompt.clone()));
                (CheckedCall::Prompt { params, at }, acted_on)
            }
            Action::Steer => {
                let params: SteerParams = parse_arguments(action.name(), arguments)?;
                let at = self.routed(caller, &params.session)?;
                let workspace = self.reach_session(caller, &at).await?;
                let acted_on = acted_on(&at, workspace, Some(params.prompt.clone()));
                (CheckedCall::Steer { params, at }, acted_on)
            }
            Action::Cancel => {
                let params: CancelParams = parse_arguments(action.name(), arguments)?;
                let at = self.routed(caller, &params.session)?;
                let workspace = self.reach_session(caller, &at).await?;
                let acted_on = acted_on(&at, workspace, None);
                (CheckedCall::Cancel { at }, acted_on)
            }
            Action::Answer => {
                let params: AnswerParams = parse_arguments(action.name(), arguments)?;
                let answer = params.answer()?;
                let by = Answerer::of(caller)?;
                let at = self.routed(caller, &params.session)?;
                let workspace = self.reach_session(caller, &at).await?;
                let question = self.open_question(&at, params.request).await?;
                let answer = by_choice_values(answer, &question);
                let text = answer_text(&params, &question, &answer);
                let acted_on = acted_on(&at, workspace, Some(text));
                let call = CheckedCall::Answer {
                    at,
                    request: params.request,
                    answer,
                    by,
                };
                (call, acted_on)
            }
        };
        Ok(Checked { call, acted_on })
    }

    /// Question `request` of the session `at` names, from its open inputs
    /// as `wait` reports them, its subagents' included. Refuses, as the
    /// daemon would, a request that is not open or is not a question, so
    /// nobody is asked to approve an answer the daemon refuses.
    async fn open_question(
        &self,
        at: &Routed,
        request: InputRequestId,
    ) -> Result<QuestionAsk, ControlError> {
        let now = self.now_at(at).await?;
        let session = at.shown();
        find_question(now.inputs, request).map_err(|refused| match refused {
            Unanswerable::NotOpen => not_open(&session, request),
            Unanswerable::NotQuestion => ControlError::Invalid(format!(
                "input request {request} of session {session} is not a question: only a person answers an approval or a plan approval"
            )),
        })
    }
}

/// The repository `named` by its absolute path to give a session on `target` a
/// worktree of, held to what `caller` reaches there as the session's workspace
/// is, so what a person approves is what the daemon opens; `None` for one
/// named by its folder in the workspace.
fn repository_at(
    caller: &Caller,
    named: &str,
    target: &Target,
) -> Result<Option<String>, ControlError> {
    let path = Path::new(named);
    if crate::paths::names_another_computer(path) {
        return Err(ControlError::Invalid(format!(
            "{named} names another computer; name a repository on the session's machine"
        )));
    }
    if !path.is_absolute() {
        return Ok(None);
    }
    let path = match target {
        Target::Local => {
            let at = canonical(caller, path)?;
            caller.grant.reach(&at)?;
            crate::paths::without_verbatim_prefix(at)
        }
        // Its machine resolves it, and holds it to the same folders again.
        Target::Peer(_) => {
            if !crate::paths::is_plain_absolute(path) {
                return Err(ControlError::Invalid(format!(
                    "{named} is not a plain absolute path; name the repository on that machine from its root, with no `..`"
                )));
            }
            caller.on(target).grant.reach(path)?;
            path.to_path_buf()
        }
    };
    match path.into_os_string().into_string() {
        Ok(path) => Ok(Some(path)),
        Err(path) => Err(ControlError::Invalid(format!(
            "{} is not valid Unicode",
            path.display()
        ))),
    }
}

/// Why the check refuses an answer before anyone approves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unanswerable {
    /// No open request has the id: it was answered, timed out, or
    /// withdrawn, or never opened.
    NotOpen,
    /// The request is an approval or a plan approval, which only a person
    /// answers.
    NotQuestion,
}

/// The question that request `request` among the open `inputs` asks.
fn find_question(
    inputs: Vec<InputRequest>,
    request: InputRequestId,
) -> Result<QuestionAsk, Unanswerable> {
    let input = inputs
        .into_iter()
        .find(|input| input.id == request)
        .ok_or(Unanswerable::NotOpen)?;
    match input.ask {
        Ask::Question(question) => Ok(question),
        // Only a person answers these.
        Ask::Approval(_) | Ask::PlanApproval(_) | Ask::Secret(_) | Ask::SessionSecret(_) => {
            Err(Unanswerable::NotQuestion)
        }
        // A kind a newer protocol adds: not a question an answer may name.
        _ => Err(Unanswerable::NotQuestion),
    }
}

/// What an answer sends, for an approval to show and remember: the request
/// and session it answers with the `question`'s title, then each question
/// it answers by id and prompt with its answers, each quoted, as
/// `color ("Which color?"): ["Blue"]; size ("Which sizes?"): ["S", "M"]`,
/// or the questions it declines. The quoting keeps two answers apart from
/// one answer that holds a comma, since an approval is remembered by this
/// text. Request ids restart when the daemon reloads the
/// session, and titles default to the same text, so the prompts are what
/// keep an approval for this answer from covering the same answers to
/// another question.
fn answer_text(params: &AnswerParams, question: &QuestionAsk, answer: &QuestionAnswer) -> String {
    // A question id the ask lacks, which the daemon refuses, shows bare.
    let named = |id: &str| match question.questions.iter().find(|asked| asked.id == id) {
        Some(asked) => format!("{id} ({:?})", asked.prompt),
        None => id.to_owned(),
    };
    let answers = match answer {
        QuestionAnswer::Answers { answers } => answers
            .iter()
            .map(|(id, values)| format!("{}: {values:?}", named(id)))
            .collect::<Vec<_>>()
            .join("; "),
        QuestionAnswer::Decline => format!(
            "decline {}",
            question
                .questions
                .iter()
                .map(|asked| named(&asked.id))
                .collect::<Vec<_>>()
                .join("; ")
        ),
        // A kind a newer protocol adds, which this core never builds.
        _ => "answer".to_owned(),
    };
    format!(
        "request {} of session {} ({:?}): {answers}",
        params.request, params.session, question.title
    )
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
