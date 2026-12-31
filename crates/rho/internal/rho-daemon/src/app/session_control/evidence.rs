//! History on linked machines, for the native `sessions` tool's `search`
//! and its `read` of an anchor: which machines a call goes to, as `list`
//! finds them, and what each answers (`rho/session/evidence`). This
//! machine's own history the tool reads itself.

use futures_util::future::join_all;
use rho_protocol::{
    methods::SessionEvidenceRead, ClientError, DaemonIdentity, ErrorCode, SessionEvidenceParams,
    SessionId,
};
use serde_json::{Map, Value};

use super::{
    error_code,
    router::{MachineError, Reached, Target},
    Action, Caller, ControlError, DaemonError, SessionControl,
};
use crate::app::mesh::reach::MeshReach;
use rho_sessions::session::search::{
    for_each_machine, qualify_read, Answer, Gaps, Machines, Request,
};

/// One linked machine whose history a call reads.
pub(crate) struct HistoryOn {
    machine: DaemonIdentity,
}

/// The machines a search covers.
pub(crate) struct Covered {
    /// Whether this machine is among them.
    pub(crate) here: bool,
    linked: Vec<HistoryOn>,
    /// Why the caller reaches some of them not, a sentence each.
    refused: Vec<String>,
}

impl Covered {
    const HERE: Self = Self {
        here: true,
        linked: Vec::new(),
        refused: Vec::new(),
    };

    /// Whether it is this machine alone, with none to name beside it.
    pub(crate) fn is_here_alone(&self) -> bool {
        self.here && self.linked.is_empty() && self.refused.is_empty()
    }

    /// What each linked machine answers the tool's `arguments` with, all
    /// asked at once, and which of them didn't and why.
    pub(crate) async fn evidence_of_each(
        &self,
        arguments: &Map<String, Value>,
    ) -> (Vec<Answer>, Gaps) {
        let asked = self
            .linked
            .iter()
            .map(|on| async move { (on, on.evidence(arguments.clone()).await) });
        let mut answers = Vec::new();
        let mut gaps = Gaps {
            not_searched: self.refused.clone(),
            ..Gaps::default()
        };
        for (on, answered) in join_all(asked).await {
            let answer = answered
                .map_err(|error| said(&on.machine.name, &error))
                .and_then(|result| Answer::read(Some(on.machine.name.clone()), result));
            match answer {
                Ok(answer) => answers.push(answer),
                Err(why) => gaps.not_searched.push(why),
            }
        }
        (answers, gaps)
    }
}

impl HistoryOn {
    /// `target`, unless it is this machine.
    fn of(target: Target) -> Option<Self> {
        match target {
            Target::Local => None,
            Target::Peer(machine) => Some(Self { machine }),
        }
    }

    /// Reads one passage, naming its machine in the result or the error.
    pub(crate) async fn read(&self, request: &Request, budget: usize) -> anyhow::Result<String> {
        let arguments = for_each_machine(request)?;
        let result = self
            .evidence(arguments)
            .await
            .map_err(|error| anyhow::Error::msg(said(&self.machine.name, &error)))?;
        qualify_read(&self.machine.name, result, budget)
    }

    /// What the machine answers the tool's `arguments` with. It goes on
    /// after the answer is given up as late, so its index is ready for the
    /// next call.
    async fn evidence(&self, arguments: Map<String, Value>) -> Result<Value, ControlError> {
        let answered = Reached::peer(&self.machine)?
            .request::<SessionEvidenceRead>(&SessionEvidenceParams::new(arguments))
            .await;
        match answered {
            Ok(answered) => Ok(answered.result),
            Err(error) => Err(match error_code(&error) {
                Some(ErrorCode::NotForLinkedMachines | ErrorCode::MethodNotFound) => {
                    MachineError::NoHistory {
                        machine: self.machine.name.clone(),
                    }
                    .into()
                }
                _ => error,
            }),
        }
    }
}

impl SessionControl {
    /// The machines `machines` stands for, for `caller`: every machine is
    /// this one, with why no other, in a rho that knows no links.
    pub(crate) fn covered(
        &self,
        caller: &Caller,
        machines: &Machines,
    ) -> Result<Covered, ControlError> {
        match machines {
            Machines::Here => Ok(Covered::HERE),
            Machines::Every => {
                caller.grant.permit(Action::Read)?;
                let read = MeshReach::get().map_or(Ok(()), |reach| reach.links.read());
                let linked = read
                    .map_err(|error| ControlError::Machine(error.into()))
                    .and_then(|()| self.linked_machines(caller, "a search of every machine"));
                Ok(match linked {
                    Ok(linked) => Covered {
                        here: true,
                        linked: linked
                            .reached
                            .into_iter()
                            .filter_map(HistoryOn::of)
                            .collect(),
                        refused: linked
                            .refused
                            .into_iter()
                            .map(|(machine, error)| said(&machine, &error))
                            .collect(),
                    },
                    // Which machines there are is not known here.
                    Err(error) => Covered {
                        refused: vec![error.to_string()],
                        ..Covered::HERE
                    },
                })
            }
            Machines::Named(name) => {
                caller.grant.permit(Action::Read)?;
                let linked = HistoryOn::of(self.machine(caller, Some(name))?);
                Ok(Covered {
                    here: linked.is_none(),
                    linked: linked.into_iter().collect(),
                    refused: Vec::new(),
                })
            }
        }
    }

    /// The linked machine a search's handle `session` names, `None` for one
    /// of this machine's, with the handle there.
    pub(crate) fn history_of(
        &self,
        caller: &Caller,
        session: &str,
    ) -> Result<(Option<HistoryOn>, String), ControlError> {
        caller.grant.permit(Action::Read)?;
        let routed = self.routed(caller, &SessionId::new(session))?;
        Ok((HistoryOn::of(routed.target), routed.session.to_string()))
    }
}

/// `error`, which kept `machine` from answering, naming the machine and not
/// the method.
fn said(machine: &str, error: &ControlError) -> String {
    match error {
        ControlError::Machine(error @ MachineError::TimedOut { .. }) => {
            format!("{error}, or it is still searching: ask again later")
        }
        ControlError::Machine(error) => error.to_string(),
        ControlError::Daemon(DaemonError::Request(ClientError::Rpc { error, .. })) => {
            format!("{machine}: {}", error.message)
        }
        error => format!("{machine}: {error}"),
    }
}
