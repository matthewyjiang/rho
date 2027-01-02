use std::{
    future::{ready, Future},
    ops::ControlFlow,
};

use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use super::LinkedService;
use crate::methods::*;
use crate::{server_calls::ServiceCall, DaemonId, DaemonIdentity, ErrorCode, RpcError};

/// Refuses each call with the name of the method it answers, so a test
/// tells which one a call reached.
struct Named;

fn named<T: Send>(method: &str) -> impl Future<Output = Result<T, RpcError>> + Send {
    ready(Err(RpcError::new(ErrorCode::InternalError, method)))
}

impl LinkedService for Named {
    fn new_session(
        &self,
        _: &DaemonIdentity,
        _: SessionNewParams,
    ) -> impl Future<Output = Result<SessionNewResponse, RpcError>> + Send {
        named(SESSION_NEW)
    }

    fn prompt(
        &self,
        _: &DaemonIdentity,
        _: SessionPromptQuery,
    ) -> impl Future<Output = Result<SessionPromptResponse, RpcError>> + Send {
        named(SESSION_PROMPT)
    }

    fn steer(
        &self,
        _: &DaemonIdentity,
        _: SessionSteerQuery,
    ) -> impl Future<Output = Result<SessionSteerResponse, RpcError>> + Send {
        named(SESSION_STEER)
    }

    fn done(
        &self,
        _: &DaemonIdentity,
        _: SessionId,
        _: SessionId,
    ) -> impl Future<Output = Result<SessionMarkResponse, RpcError>> + Send {
        named(SESSION_MARK)
    }

    fn cancel(
        &self,
        _: &DaemonIdentity,
        _: SessionCancelParams,
    ) -> impl Future<Output = Result<SessionCancelResponse, RpcError>> + Send {
        named(SESSION_CANCEL)
    }

    fn read_queued(
        &self,
        _: &DaemonIdentity,
        _: SessionQueueMessageParams,
    ) -> impl Future<Output = Result<SessionQueueReadResponse, RpcError>> + Send {
        named(SESSION_QUEUE_READ)
    }

    fn remove_queued(
        &self,
        _: &DaemonIdentity,
        _: SessionQueueMessageParams,
    ) -> impl Future<Output = Result<SessionQueueRemoveResponse, RpcError>> + Send {
        named(SESSION_QUEUE_REMOVE)
    }

    fn answer_question(
        &self,
        _: &DaemonIdentity,
        _: SessionAnswerQuestionParams,
    ) -> impl Future<Output = Result<SessionAnswerQuestionResponse, RpcError>> + Send {
        named(SESSION_ANSWER_QUESTION)
    }

    fn answer_question_by_agent(
        &self,
        _: &DaemonIdentity,
        _: SessionAnswerQuestionByAgentParams,
    ) -> impl Future<Output = Result<SessionAnswerQuestionByAgentResponse, RpcError>> + Send {
        named(SESSION_ANSWER_QUESTION_BY_AGENT)
    }

    fn session_evidence(
        &self,
        _: &DaemonIdentity,
        _: SessionEvidenceParams,
    ) -> impl Future<Output = Result<SessionEvidenceResponse, RpcError>> + Send {
        named(SESSION_EVIDENCE)
    }

    fn bot_folder(
        &self,
        _: &DaemonIdentity,
        _: BotLinkedFolderParams,
    ) -> impl Future<Output = Result<BotLinkedFolderResponse, RpcError>> + Send {
        named(BOT_LINKED_FOLDER)
    }

    fn bot_read(
        &self,
        _: &DaemonIdentity,
        _: BotLinkedReadParams,
    ) -> impl Future<Output = Result<BotLinkedReadResponse, RpcError>> + Send {
        named(BOT_LINKED_READ)
    }
}

/// Where a linked machine's call went.
#[derive(Debug, PartialEq)]
enum Went {
    /// To the `LinkedService` method answering this method.
    Linked(String),
    /// Back, to run as any connection's read does.
    Read,
    /// Nowhere: refused.
    Refused(Option<ErrorCode>),
}

// Covers: each call that starts or drives a session from a linked machine
// runs through `LinkedService`, its reads run as any connection's, and any
// other call is refused even when an allowlist lets it through, as
// `rho/session/configure`, which raises a session's mode, would be. A call on
// a session that isn't there for linked machines finds none.
// Owner: protocol linked-machine routing.
#[tokio::test]
async fn a_linked_machines_session_calls_reach_the_linked_service_alone() {
    let peer = DaemonIdentity::new(
        DaemonId::new("6f1c2a9e-4d0b-4b8e-9a51-0c77e3a2b41d").unwrap(),
        "mac",
    );
    let answer = json!({"kind": "answers", "answers": {"q": ["yes"]}});
    let calls: [(&str, Value, Went); 24] = [
        (
            SESSION_NEW,
            json!({"cwd": "/", "environment": {}}),
            Went::Linked(SESSION_NEW.to_owned()),
        ),
        (
            SESSION_PROMPT,
            json!({"session": "s", "content": [{"type": "text", "text": "hi"}], "environment": {}}),
            Went::Linked(SESSION_PROMPT.to_owned()),
        ),
        (
            SESSION_STEER,
            json!({"session": "s", "text": "hi"}),
            Went::Linked(SESSION_STEER.to_owned()),
        ),
        (
            SESSION_MARK,
            json!({"session": "s", "mark": {"kind": "done_by", "by": "p"}}),
            Went::Linked(SESSION_MARK.to_owned()),
        ),
        (
            SESSION_MARK,
            json!({"session": "s", "mark": {"kind": "done"}}),
            Went::Refused(Some(ErrorCode::NotForLinkedMachines)),
        ),
        (
            SESSION_CANCEL,
            json!({"session": "s"}),
            Went::Linked(SESSION_CANCEL.to_owned()),
        ),
        (
            SESSION_QUEUE_READ,
            json!({"session": "s", "turn": "t"}),
            Went::Linked(SESSION_QUEUE_READ.to_owned()),
        ),
        (
            SESSION_QUEUE_REMOVE,
            json!({"session": "s", "turn": "t"}),
            Went::Linked(SESSION_QUEUE_REMOVE.to_owned()),
        ),
        (
            SESSION_ANSWER_QUESTION,
            json!({"session": "s", "request": 1, "answer": answer, "by": "p"}),
            Went::Linked(SESSION_ANSWER_QUESTION.to_owned()),
        ),
        (
            SESSION_ANSWER_QUESTION_BY_AGENT,
            json!({"session": "s", "request": 1, "answer": answer}),
            Went::Linked(SESSION_ANSWER_QUESTION_BY_AGENT.to_owned()),
        ),
        (
            SESSION_EVIDENCE,
            json!({"arguments": {}}),
            Went::Linked(SESSION_EVIDENCE.to_owned()),
        ),
        (
            BOT_LINKED_FOLDER,
            json!({"folder": "~/shop"}),
            Went::Linked(BOT_LINKED_FOLDER.to_owned()),
        ),
        (
            BOT_LINKED_READ,
            json!({"folder": "/shop", "tool": "glob", "max_bytes": 1}),
            Went::Linked(BOT_LINKED_READ.to_owned()),
        ),
        (
            BOT_CHANNEL_LEAD,
            json!({"kind": "status", "bot_id": "local", "channel": "1"}),
            Went::Refused(Some(ErrorCode::NotForLinkedMachines)),
        ),
        (
            BOT_CHANNEL_WORK_APPROVAL,
            json!({"bot_id":"bot", "channel":"1", "revision":"rev", "required":false}),
            Went::Refused(Some(ErrorCode::NotForLinkedMachines)),
        ),
        (
            BOT_CHANNEL_POST_APPROVAL,
            json!({"bot_id":"bot", "channel":"1", "revision":"rev", "required":false}),
            Went::Refused(Some(ErrorCode::NotForLinkedMachines)),
        ),
        (
            BOT_CHANNEL_DEFAULT_MODE,
            json!({"bot_id":"bot", "channel":"1", "mode":"bypass"}),
            Went::Refused(Some(ErrorCode::NotForLinkedMachines)),
        ),
        (
            BOT_CHANNEL_SHELL_ACCESS,
            json!({"bot_id":"bot", "channel":"1", "allowed":true}),
            Went::Refused(Some(ErrorCode::NotForLinkedMachines)),
        ),
        (
            BOT_CHANNEL_WEB_ACCESS,
            json!({"bot_id":"bot", "channel":"1", "allowed":true}),
            Went::Refused(Some(ErrorCode::NotForLinkedMachines)),
        ),
        (
            BOT_CHANNEL_CAN_READ,
            json!({"bot_id": "bot", "channel": "1", "path": "/shop", "allowed": true}),
            Went::Refused(Some(ErrorCode::NotForLinkedMachines)),
        ),
        (SESSION_LIST, json!({}), Went::Read),
        (
            SESSION_HISTORY,
            json!({"session": "s", "through": "e", "max_bytes": 1}),
            Went::Read,
        ),
        (
            SESSION_CONFIGURE,
            json!({"session": "s", "change": {"kind": "permission_mode", "mode": "bypass"}}),
            Went::Refused(Some(ErrorCode::NotForLinkedMachines)),
        ),
        (
            DAEMON_STATUS,
            Value::Null,
            Went::Refused(Some(ErrorCode::NotForLinkedMachines)),
        ),
    ];
    for (method, params, expected) in calls {
        let params = (!params.is_null()).then_some(params);
        let call = ServiceCall::decode(method, params).unwrap();
        let went = match call.run_linked(&Named, &peer) {
            ControlFlow::Continue(_) => Went::Read,
            ControlFlow::Break(answer) => match answer.await {
                Ok(_) => panic!("{method}: answered without a service"),
                Err(error) => match error.error_code() {
                    Some(ErrorCode::InternalError) => Went::Linked(error.message),
                    code => Went::Refused(code),
                },
            },
        };
        assert_eq!(went, expected, "{method}");
    }
}
