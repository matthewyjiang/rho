use std::{path::PathBuf, time::Duration};

use pretty_assertions::assert_eq;
use rho_protocol as wire;
use tokio::time::timeout;

use super::{
    super::super::{
        engine::Engine,
        pull_request_wake::TEST_PULL_REQUEST,
        restart_resume,
        test_sessions::{git, Load},
        Entered, OpenWith, TurnTask,
    },
    answer, Fixture, Told, NOTED, TEST_BUDGET,
};
use crate::{
    app::{daemon_host::jobs::JobRecord, pull_requests::LinkOrigin, starter_report::ReportKind},
    caller_context::CallerContext,
    session::SessionMark,
};

/// Who prompts the session while its last turn's end waits for the forge.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Meanwhile {
    Nobody,
    /// Nobody, and the forge fails the lookup in the end.
    NobodyThenFails,
    Person,
    /// Its lead, through session control.
    Lead,
    /// The person, whose turn is cancelled before it begins.
    Cancelled,
    /// The daemon, as when a CI result comes.
    Daemon,
    /// The daemon, once the session reported its work done, which no mark
    /// says yet.
    DaemonAfterReport,
    /// The daemon, whose turn leaves a run it started in progress.
    DaemonAtWork,
    /// Both of the last two.
    DaemonAfterReportAtWork,
    /// Its lead, once the session reported its work done, with new work: the
    /// turn leaves a run it started in progress and reports nothing.
    LeadAfterReportAtWork,
}

// Covers: a turn's end that waits for the forge, to say whether the
// session's work is over, holds up no prompt: the next turn begins while the
// forge answers nothing. The forge's late answer never marks the session
// done under a person's prompt. With no prompt it does, and the session is
// not unloaded meanwhile, but not when the lookup failed: the branch may have
// a pull request nothing links. Any other turn takes the wait over and
// settles it at its own end, as does one cancelled before it began, but not
// one that leaves a run the session started in progress. A daemon that waits
// for the forge under the runtime's lock never begins the next turn; one
// that lets the wait go on past the person's turn marks that session done;
// one that counts a failed lookup as none found marks the second done;
// one that unloads the session while it waits leaves the first as it was;
// one that forgets what the next turn cut short leaves four so; one that
// takes it over whatever runs marks the last three done at work.
// Owner: daemon session marks.
#[tokio::test]
async fn a_late_lookup_holds_up_no_prompt_and_marks_no_working_session_done() {
    use Meanwhile::{
        Cancelled, Daemon, DaemonAfterReport, DaemonAfterReportAtWork, DaemonAtWork, Lead,
        LeadAfterReportAtWork, Nobody, NobodyThenFails, Person,
    };
    const LINKED_AT: u64 = 1_700_000_000_000;
    let lead = wire::SessionGrant {
        depth: 1,
        access: wire::GrantAccess::Write,
        workspaces: wire::GrantWorkspaces::Any,
        origin: None,
        max_permission_mode: None,
    };
    let cases = [
        (Nobody, true),
        (NobodyThenFails, false),
        (Person, false),
        (Lead, true),
        (Cancelled, true),
        (Daemon, true),
        (DaemonAfterReport, true),
        (DaemonAtWork, false),
        (DaemonAfterReportAtWork, false),
        (LeadAfterReportAtWork, false),
    ];
    for (meanwhile, marks_again) in cases {
        let answers = [NOTED, NOTED].map(answer);
        let load = match meanwhile {
            Nobody | NobodyThenFails | Person | Lead | Cancelled | Daemon | DaemonAtWork => {
                Load::InOwnWorktree
            }
            DaemonAfterReport | DaemonAfterReportAtWork | LeadAfterReportAtWork => {
                Load::ReportingInOwnWorktree
            }
        };
        let fixture = Fixture::answering(Told::AtTheNextPrompt, load, answers).await;
        // A finished worker: its branch's pull request merged.
        fixture.forge.set_open(TEST_PULL_REQUEST, &[], &[]);
        let inbox = fixture.inbox();
        let linked = inbox.link(TEST_PULL_REQUEST, LinkOrigin::Agent, LINKED_AT);
        linked.await.unwrap();
        fixture.forge.set_merged(TEST_PULL_REQUEST);
        let service = fixture.sessions.pull_requests.service();
        service.tick(LINKED_AT + 60_000).await;
        let root = fixture.root.path();
        git(root, &["init", "--quiet", "--initial-branch=feature"]);
        let origin = "git@github.com:acme/widgets.git";
        git(root, &["remote", "add", "origin", origin]);
        fixture.forge.set_branch(TEST_PULL_REQUEST, "feature");
        // Ahead of every save, so a mark made again differs from it.
        let done_at = fixture.listed().updated_at + 3600;
        let done = match meanwhile {
            Nobody | NobodyThenFails | Person | Lead | Cancelled | Daemon | DaemonAtWork => {
                Some(SessionMark::Done { at: done_at })
            }
            DaemonAfterReport | DaemonAfterReportAtWork | LeadAfterReportAtWork => {
                let engine = fixture.session.engine.lock().await;
                let Some(Engine::Rho(runtime)) = &*engine else {
                    panic!("a Rho session");
                };
                let report = runtime.starter_report().expect("it reports");
                report.mark(ReportKind::Done);
                None
            }
        };
        let id = &fixture.session.id;
        let saved = fixture.sessions.change_saved_mark(id, move |_, _| done);
        saved.await.unwrap();

        if let NobodyThenFails = meanwhile {
            fixture.forge.time_out_next();
        }
        fixture.forge.hang();
        fixture.prompt_begins(Some(lead.clone())).await;
        let ended = timeout(TEST_BUDGET, fixture.sessions.turn_ended(&fixture.session));
        ended.await.expect("the turn's end is told");
        let waits = timeout(TEST_BUDGET, fixture.forge.waited_on());
        waits.await.expect("the turn's end asks the forge");
        let first = fixture.session.turn().settling.clone();
        if let DaemonAtWork | DaemonAfterReportAtWork | LeadAfterReportAtWork = meanwhile {
            let run = JobRecord::new_subagent(
                fixture.session.job.clone(),
                PathBuf::from("/work"),
                /*session*/ None,
                "run".into(),
                /*worktree*/ None,
            );
            fixture.sessions.jobs.register(run).unwrap();
        }
        match meanwhile {
            Nobody | NobodyThenFails => {
                for _ in 0..3 {
                    fixture.sessions.sweep(Duration::ZERO).await;
                }
            }
            Person => fixture.prompt_begins(/*grant*/ None).await,
            Lead | LeadAfterReportAtWork => fixture.prompt_begins(Some(lead.clone())).await,
            Cancelled => {
                let held = fixture.session.engine.lock().await;
                let prompted = fixture
                    .sessions
                    .prompt(fixture.prompt_params(/*grant*/ None));
                let cancelled = async {
                    // The start cuts the first turn's end short.
                    let first = first.as_ref().expect("it waits for the forge");
                    first.ended.cancelled().await;
                    fixture.session.cancel_turn();
                    drop(held);
                };
                let both = async { tokio::join!(prompted, cancelled) };
                let (prompted, ()) = timeout(TEST_BUDGET, both).await.expect("it is cancelled");
                prompted.expect_err("the turn never begins");
            }
            Daemon | DaemonAtWork | DaemonAfterReport | DaemonAfterReportAtWork => {
                fixture.daemon_turn()
            }
        }
        let ended = timeout(TEST_BUDGET, fixture.sessions.turn_ended(&fixture.session));
        ended.await.expect("the last turn's end is told");
        // A late answer has had its effect by then, if it has one.
        let answered = timeout(TEST_BUDGET, fixture.forge.resume());
        answered.await.expect("the forge answers what waited");
        let first = first.expect("the first turn's end waits for the forge");
        let settled = timeout(TEST_BUDGET, first.ended.cancelled());
        settled.await.expect("the first turn's end is settled");
        fixture.settled().await;

        let mark = fixture.listed().mark;
        let done_anew = matches!(mark, Some(SessionMark::Done { .. })) && mark != done;
        assert_eq!((meanwhile, done_anew), (meanwhile, marks_again), "{mark:?}");
    }
}

impl Fixture {
    /// The daemon starts a turn of its own on the session.
    fn daemon_turn(&self) {
        let (sessions, session) = (&self.sessions, &self.session);
        let with = OpenWith::of_open(session, CallerContext::ROOT);
        let started = sessions.start_turn(
            session,
            &mut session.turn(),
            &with,
            /*key*/ None,
            /*limit*/ None,
            Some(wire::PromptedBy::Agent),
        );
        let Ok(Entered::Started(turn)) = started else {
            panic!("the session is free");
        };
        TurnTask {
            session: session.clone(),
            turn,
            stopping: sessions.stopping.clone(),
            pull_requests: sessions.pull_requests.at_turn_end(),
        }
        .spawn_daemon(restart_resume::resume_turn());
    }
}
