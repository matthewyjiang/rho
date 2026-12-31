use std::path::PathBuf;

use rho_sdk::{
    model::{ContentBlock, ModelResponse},
    provider::ScriptedTurn,
};
use tokio::time::timeout;

use super::{
    super::super::{
        engine::Engine,
        pull_request_wake::TEST_PULL_REQUEST,
        test_sessions::{git, Load},
    },
    lead, Fixture, Told, TEST_BUDGET,
};
use crate::app::daemon_host::jobs::JobRecord;
use rho_pull_requests::LinkOrigin;
use rho_sessions::app::starter_report::ReportKind;

/// Who sends one of a reporting session's prompts.
#[derive(Clone, Copy)]
enum Prompter {
    /// The person, through a client.
    Person,
    /// Its starter's agent, through session control.
    Lead,
}

/// What stands before a reporting session's turns.
#[derive(Clone, Copy)]
enum Before {
    Nothing,
    /// A pull request linked to it is open.
    OpenPullRequest,
    /// The branch of its own worktree has an open one nothing linked.
    OpenOnItsBranch,
    /// A subagent run it started is still in progress.
    StartedInProgress,
}

/// How a turn reports, ahead of its final answer.
#[derive(Clone, Copy)]
enum Reports {
    Nothing,
    /// It called for a report, which its answer is.
    Calls(ReportKind),
    /// It wrote one, then a steer made it go on.
    Wrote(ReportKind),
}

// Covers: a session that reports to its starter, as an orchestrator that links
// no pull request of its own, is done when it reports `done`, at or after its
// last save, also while a job it started is still in progress, but not while a
// pull request linked to it is left open, nor when it wrote nothing as the
// report, though a blank reply after it changes nothing; a report of another
// kind leaves it active, and so does one that follows a `done` report, though a
// lead sent the prompt. A lead's prompt whose turn reports nothing keeps a
// finished session finished. A daemon that settles only on merged pull requests
// leaves the first and the last active; one that holds a report back for a
// started job leaves the fourth active, as an orchestrator whose worker's turn
// still runs would stay for good; one that ignores the links hides the fifth
// and sixth; one that keeps the report whatever follows leaves the eighth done.
// Owner: daemon session marks (a reporting session's).
#[tokio::test]
async fn a_reporting_session_is_done_when_it_reports_done() {
    use ReportKind::{Done, NeedsDecision};
    use Reports::{Calls, Nothing, Wrote};
    const LINKED_AT: u64 = 1_700_000_000_000;
    let cases = [
        (
            "done",
            Before::Nothing,
            vec![(Prompter::Person, Calls(Done), "the answer")],
            true,
        ),
        (
            "done, with a blank text",
            Before::Nothing,
            vec![(Prompter::Person, Calls(Done), " ")],
            false,
        ),
        (
            "done, then a blank reply",
            Before::Nothing,
            vec![(Prompter::Person, Wrote(Done), " ")],
            true,
        ),
        (
            "done, a job it started in progress",
            Before::StartedInProgress,
            vec![(Prompter::Person, Calls(Done), "the answer")],
            true,
        ),
        (
            "done, a pull request open",
            Before::OpenPullRequest,
            vec![(Prompter::Person, Calls(Done), "the answer")],
            false,
        ),
        (
            "done, one open on its branch",
            Before::OpenOnItsBranch,
            vec![(Prompter::Person, Calls(Done), "the answer")],
            false,
        ),
        (
            "needs a decision",
            Before::Nothing,
            vec![(Prompter::Person, Calls(NeedsDecision), "the answer")],
            false,
        ),
        (
            "done, then needs a decision",
            Before::Nothing,
            vec![
                (Prompter::Person, Calls(Done), "the answer"),
                (Prompter::Lead, Calls(NeedsDecision), "the answer"),
            ],
            false,
        ),
        (
            "done, then a lead's silent turn",
            Before::Nothing,
            vec![
                (Prompter::Person, Calls(Done), "the answer"),
                (Prompter::Lead, Nothing, "the answer"),
            ],
            true,
        ),
    ];
    for (name, before, turns, done) in cases {
        let answers = turns.iter().map(|(_, _, answer)| {
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
                (*answer).into(),
            )]))
        });
        let load = match before {
            Before::OpenOnItsBranch => Load::ReportingInOwnWorktree,
            Before::Nothing | Before::OpenPullRequest | Before::StartedInProgress => {
                Load::Reporting
            }
        };
        let fixture = Fixture::answering(Told::AtTheNextPrompt, load, answers).await;
        match before {
            Before::Nothing => {}
            Before::OpenPullRequest => {
                fixture.forge.set_open(TEST_PULL_REQUEST, &[], &[]);
                fixture
                    .inbox()
                    .link(TEST_PULL_REQUEST, LinkOrigin::Agent, LINKED_AT)
                    .await
                    .unwrap();
            }
            Before::OpenOnItsBranch => {
                // A look at the folder that joins the first turn's would miss
                // the repository.
                let (jobs, job) = (&fixture.sessions.jobs, &fixture.session.job);
                let looked = async {
                    while !jobs.all_branches_read(job) {
                        tokio::task::yield_now().await;
                    }
                };
                timeout(TEST_BUDGET, looked).await.expect(name);
                let root = fixture.root.path();
                git(root, &["init", "--quiet", "--initial-branch=feature"]);
                let origin = "git@github.com:acme/widgets.git";
                git(root, &["remote", "add", "origin", origin]);
                fixture.forge.set_open(TEST_PULL_REQUEST, &[], &[]);
                fixture.forge.set_branch(TEST_PULL_REQUEST, "feature");
            }
            Before::StartedInProgress => {
                let run = JobRecord::new_subagent(
                    fixture.session.job.clone(),
                    PathBuf::from("/work"),
                    /*session*/ None,
                    "run".into(),
                    /*worktree*/ None,
                );
                fixture.sessions.jobs.register(run).unwrap();
            }
        }

        for (from, report, _) in &turns {
            let grant = match from {
                Prompter::Person => None,
                Prompter::Lead => Some(lead()),
            };
            // As its `report_to_starter` call marks it in the turn: the
            // turn starts with it, and its end takes it. The tool itself
            // runs in the daemon end-to-end test.
            {
                let engine = fixture.session.engine.lock().await;
                let Some(Engine::Rho(runtime)) = &*engine else {
                    panic!("a Rho session");
                };
                let reports = runtime.starter_report().expect("it reports");
                match report {
                    Nothing => {}
                    Calls(kind) => reports.mark(*kind),
                    Wrote(kind) => {
                        reports.mark(*kind);
                        reports.replied("merged");
                    }
                }
            }
            fixture.prompt_with(grant).await;
        }

        if let Before::OpenOnItsBranch = before {
            // The turn's end looks its branch up and links what it finds.
            let service = fixture.sessions.pull_requests.service();
            let linked = async {
                while !service.standing(&fixture.session.id).unmerged {
                    tokio::task::yield_now().await;
                }
            };
            timeout(TEST_BUDGET, linked).await.expect(name);
        }
        fixture.comes_to(done, name).await;
    }
}
