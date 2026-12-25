use std::collections::BTreeMap;

use pretty_assertions::{assert_eq, assert_ne};
use rho_protocol::{
    ApprovalAsk, ApprovalSource, InputAsker, Operation, PlanApprovalAsk, Question, Selection,
};

use super::*;

/// A questionnaire with the default title and one question, `q1`, asking
/// `prompt`.
fn ask(prompt: &str) -> QuestionAsk {
    QuestionAsk {
        title: "questionnaire".into(),
        reason: None,
        questions: vec![Question {
            id: "q1".into(),
            prompt: prompt.into(),
            header: None,
            choices: Vec::new(),
            selection: Selection::One,
            allow_other: true,
            help: None,
            default: None,
            required: true,
        }],
    }
}

// Covers: an answer's approval text names each question's prompt, so an
// approval of `q1: Yes` to one question does not cover the same answer to
// another, as one a reloaded session asks under the same request id and
// the default title; a decline names the prompts it declines; two values
// read apart from one value that holds a comma, so an approval of one does
// not cover the other.
// Owner: session-control check, where the approval text is built.
#[test]
fn an_answers_approval_text_names_the_questions_prompts() {
    let params = AnswerParams {
        session: SessionId::new("s"),
        request: InputRequestId(0),
        answers: None,
        decline: false,
    };
    let answers = [
        QuestionAnswer::Answers {
            answers: BTreeMap::from([("q1".to_owned(), vec!["Yes".to_owned()])]),
        },
        QuestionAnswer::Decline,
    ];
    for answer in answers {
        assert_ne!(
            answer_text(&params, &ask("Deploy to staging?"), &answer),
            answer_text(&params, &ask("Delete the branch?"), &answer),
            "{answer:?}"
        );
    }
    let [two, one] = [vec!["A", "B"], vec!["A, B"]].map(|values| {
        let values = values.into_iter().map(str::to_owned).collect();
        let answer = QuestionAnswer::Answers {
            answers: BTreeMap::from([("q1".to_owned(), values)]),
        };
        answer_text(&params, &ask("Which?"), &answer)
    });
    assert_ne!(two, one);
}

// Covers: the check refuses, before anyone is asked to approve it, an
// answer to a request that is not open and to an approval or a plan
// approval, as the daemon would; it finds an open question otherwise.
// Owner: session-control check.
#[test]
fn only_an_open_question_takes_an_answer() {
    let request = |id, asked| InputRequest {
        id: InputRequestId(id),
        ask: asked,
        tool_call: None,
        timeout: None,
        asker: InputAsker::Turn,
        subagent: None,
        told_starter: false,
        held_by: None,
    };
    let open = vec![
        request(1, Ask::Question(ask("Deploy to staging?"))),
        request(
            2,
            Ask::Approval(ApprovalAsk {
                source: ApprovalSource::Rho,
                operation: Operation::Network { url: None },
                reason: "network access".into(),
            }),
        ),
        request(
            3,
            Ask::PlanApproval(PlanApprovalAsk {
                plan: "plan".into(),
                modes: Vec::new(),
            }),
        ),
    ];
    let cases = [
        ("an open question", 1, Ok(ask("Deploy to staging?"))),
        ("an approval", 2, Err(Unanswerable::NotQuestion)),
        ("a plan approval", 3, Err(Unanswerable::NotQuestion)),
        ("a request not open", 4, Err(Unanswerable::NotOpen)),
    ];

    let found: Vec<_> = cases
        .iter()
        .map(|(case, id, _)| (*case, find_question(open.clone(), InputRequestId(*id))))
        .collect();
    let expected: Vec<_> = cases
        .into_iter()
        .map(|(case, _, expected)| (case, expected))
        .collect();
    assert_eq!(found, expected);
}

// Covers: a repository named by path is held to the folders the caller
// reaches, as the workspace is: a token's, a limited session's, and a token's
// on a linked machine, links resolved here; one a caller reaches is given
// back resolved, as the approval shows it and the daemon opens it. A path to
// another computer is refused, and one by its folder is left to the daemon.
// Otherwise an agent held to one folder gets a checkout of any repository.
// Owner: session-control check.
#[cfg(unix)]
#[test]
fn a_repository_named_by_path_is_held_to_the_callers_folders() {
    use std::collections::BTreeMap;

    use super::super::{Grant, Holder, Limits, MachineReach};
    use crate::caller_context::{Access, CallerContext, Scope, Workspaces};

    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let [mine, theirs] = ["mine", "theirs"].map(|name| home.join(name));
    for folder in [&mine, &theirs] {
        std::fs::create_dir(folder).unwrap();
    }
    std::os::unix::fs::symlink(&theirs, mine.join("out")).unwrap();
    std::os::unix::fs::symlink(&mine, theirs.join("in")).unwrap();
    let only = Workspaces::Only(vec![mine.clone()]);
    let mac = rho_protocol::DaemonIdentity::new(
        rho_protocol::DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap(),
        "mac",
    );
    let caller = |holder, workspaces, machines| {
        let grant = Grant {
            holder,
            scope: Scope::of(Access::Write, workspaces),
            machines,
        };
        Caller::new(
            grant,
            &CallerContext::ROOT,
            Default::default(),
            Limits::NONE,
        )
    };
    let token = Holder::Token("bot".into());
    let there = MachineReach::Named(BTreeMap::from([("mac".to_owned(), only.clone())]));
    let limited = CallerContext {
        scope: Scope::of(Access::Write, only.clone()),
        ..CallerContext::ROOT
    };
    let callers = [
        (caller(token.clone(), only, there.clone()), Target::Local),
        (
            Caller::session(
                SessionId::new("s"),
                &limited,
                Default::default(),
                Limits::NONE,
            ),
            Target::Local,
        ),
        (caller(token, Workspaces::Any, there), Target::Peer(mac)),
    ];

    let held = callers.map(|(caller, target)| {
        let at = |path: &Path| {
            let named = repository_at(&caller, path.to_str().unwrap(), &target);
            named.map_err(|error| matches!(error, ControlError::Refused(_)))
        };
        [
            at(&mine),
            at(&theirs),
            at(&mine.join("out")),
            at(&theirs.join("in")),
            at(Path::new("//server/share")),
            at(Path::new("api")),
        ]
    });

    let resolved = Ok(Some(mine.to_str().unwrap().to_owned()));
    let here = [
        resolved.clone(),
        Err(true),
        Err(true),
        resolved.clone(),
        Err(false),
        Ok(None),
    ];
    // That machine resolves it, and holds it to them again.
    let as_named = Ok(Some(mine.join("out").to_str().unwrap().to_owned()));
    let on_the_mac = [
        resolved,
        Err(true),
        as_named,
        Err(true),
        Err(false),
        Ok(None),
    ];
    assert_eq!(held, [here.clone(), here, on_the_mac]);
}

// Covers: a new session's folder, or the one a list is held to, taken on the
// network where the calling session's tools take no network path.
// Owner: session control's folders, on Windows.
#[cfg(windows)]
#[test]
fn a_callers_folder_on_the_network_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let workspace = rho_sdk::Workspace::new(folder.path())
        .unwrap()
        .with_unrestricted_file_access()
        .without_network_paths();
    let caller = Caller {
        tool_workspace: Some(workspace.clone()),
        ..Caller::session(
            SessionId::new("s"),
            &crate::caller_context::CallerContext::ROOT,
            Default::default(),
            super::super::Limits::NONE,
        )
    };
    let path = std::path::Path::new(r"\\localhost\C$\");
    let refused = workspace.resolve(path).unwrap_err().to_string();

    let error = canonical(&caller, path).unwrap_err();

    assert_eq!(
        error.to_string(),
        ControlError::Invalid(refused).to_string()
    );
}
