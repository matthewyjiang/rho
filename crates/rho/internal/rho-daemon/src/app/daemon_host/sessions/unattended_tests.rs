use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    ContentBlock, PromptAuthor, SessionChange, SessionConfigureParams, SessionPromptParams,
};
use serde_json::json;
use tempfile::TempDir;

use super::*;
use crate::app::daemon_host::{
    jobs::{
        JobId, JobRegistry, JobState, JobStore, StarterNotice, TurnEnd, TurnRecord, WordChange,
        WorkLeft,
    },
    sessions::{
        acp_turns::{settings::tests::claude_code, AcpTurns},
        job_record::SessionJobRecord,
        pull_request_wake::watch_for_tests,
        test_sessions::{isolated_delete_home, load, opened_unadded, Load},
    },
    wire::session_to_wire,
};
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_other_agents::grant_limits::Workspaces;
use rho_pull_requests::ScriptedForge;
use rho_sessions::{
    app::{
        peer_sessions::{PeerEvent, PeerTurnEnd},
        session_runtime::HangUntilCancel,
    },
    caller_context::{Access, Scope},
};
use rho_sessions::{
    session::{SavedAgent, Session, SessionOrigin, SessionProvenance},
    workspace::{HooksSaid, ProjectTrust},
};

fn environment(variables: &[(&str, &str)]) -> ClientEnvironment {
    variables
        .iter()
        .map(|&(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

/// A session's trust in its project's hooks, plugins, and extensions alone.
const TRUSTED: ProjectTrusts = ProjectTrusts {
    hooks: ProjectTrust::Trusted,
    agents: ProjectTrust::Untrusted,
    plugins: ProjectTrust::Trusted,
    extensions: ProjectTrust::Trusted,
    openapi: ProjectTrust::Untrusted,
};

/// The setup of a client that takes the daemon's turns and brings an MCP
/// server with a secret.
fn setup() -> SessionSetup {
    serde_json::from_value(json!({
        "idle_wake": "turn",
        "without": ["questions"],
        "surfaces": "drawn",
        "session_secret_asks": "shown",
        "mcp_servers": [{
            "transport": "stdio",
            "name": "tracker",
            "command": "tracker",
            "env": {"TRACKER_TOKEN": "s3cret"},
        }],
    }))
    .expect("a setup")
}

fn session_job(opening: Option<SavedOpening>) -> JobRecord {
    JobRecord {
        opening,
        ..JobRecord::new_session(JobId::generate(), PathBuf::from("/work"), SessionId::new())
    }
}

// Covers: a session saved with its job reopens in the login shell's
// environment with exactly the trust it had, whichever way the shell's own
// differs, hooks trust said rather than left in a variable its children
// would inherit after the setting is off, with its last turn's grant in place of one the shell carries,
// and asking and drawing only what it did. A miss gives an unattended
// session a right nobody gave it, or drops one a trigger relies on.
// Owner: daemon opening of a session with no client.
#[test]
fn a_saved_session_opens_with_the_rights_it_had() {
    let saved = SavedOpening::of_setup(&setup(), TRUSTED, PermissionMode::Supervised);
    let grant = CallerContext {
        depth: 2,
        scope: Scope::of(
            Access::Write,
            Workspaces::Only(vec![PathBuf::from("/work")]),
        ),
    };
    let login = environment(&[
        ("PATH", "/login/bin"),
        ("RHO_TRUST_PROJECT_AGENTS", "1"),
        ("RHO_TRUST_PROJECT_HOOKS", "1"),
        ("RHO_SESSION_DEPTH", "0"),
    ]);

    let with = saved
        .open_with(&login, grant.clone(), TRUSTED)
        .expect("it opens");

    let environment = &with.environment;
    assert_eq!(
        (
            with.hooks,
            rho_sessions::workspace::ProjectTrusts::from_ambient(environment),
            CallerContext::from_env(|name| environment.read_os(name)).unwrap(),
            environment.read("PATH"),
            with.grant,
            with.setup,
        ),
        (
            HooksSaid::Trust(ProjectTrust::Trusted),
            ProjectTrusts {
                hooks: ProjectTrust::Untrusted,
                ..TRUSTED
            },
            grant.clone(),
            Some("/login/bin".to_owned()),
            grant,
            SessionSetup {
                mcp_servers: Vec::new(),
                ..setup()
            },
        )
    );
}

// Covers: what the job's file keeps of a session's opening holds nothing of
// its client's MCP servers, whose settings may hold secrets, and reads back
// as it was; one that names something this rho does not know, or says
// nothing of a required right, counts as none. Older jobs lack extension
// trust but retain the rights they recorded. A miss puts a token on disk
// or opens a session with a right it never had.
// Owner: daemon opening of a session with no client.
#[test]
fn a_saved_opening_holds_no_secret_and_is_read_whole_or_not_at_all() {
    let saved = SavedOpening::of_setup(&setup(), TRUSTED, PermissionMode::Supervised);
    let job = session_job(Some(saved.clone()));
    let written = serde_json::to_value(&job).unwrap();
    assert_eq!(
        written["opening"],
        json!({
            "idle_wake": "turn",
            "child_threads": "daemon",
            "questions": false,
            "surfaces": "drawn",
            "session_secret_asks": "shown",
            "project_trust": {
                "hooks": "trusted",
                "agents": "untrusted",
                "plugins": "trusted",
                "extensions": "trusted",
                "openapi": "untrusted",
            },
            "permission_mode": "supervised",
        })
    );

    let read = |change: fn(&mut serde_json::Value)| {
        let mut written = written.clone();
        change(&mut written);
        let read: JobRecord = serde_json::from_value(written).expect("the job reads");
        assert_eq!(read.id, job.id);
        read.opening
    };
    let legacy = read(|job| {
        let trust = job["opening"]["project_trust"].as_object_mut().unwrap();
        trust.remove("extensions");
    });
    let mut expected = saved.clone();
    expected.project_trust.extensions = ProjectTrust::Untrusted;
    assert_eq!(legacy, Some(expected));
    assert_eq!(
        [
            read(|_| {}),
            // As a job an earlier daemon wrote.
            read(|job| {
                job.as_object_mut().unwrap().remove("opening");
            }),
            read(|job| job["opening"]["network"] = json!("open")),
            read(|job| job["opening"]["project_trust"]["tasks"] = json!("trusted")),
            read(|job| job["opening"]["permission_mode"] = json!("reckless")),
            read(|job| {
                let trust = job["opening"]["project_trust"].as_object_mut().unwrap();
                trust.remove("hooks");
            }),
        ],
        [Some(saved), None, None, None, None, None]
    );
}

// Covers: the daemon opens by itself a session that takes the turns it
// starts, as its client asked or as one that reports to its starter, and
// none whose client did not ask, whose host runs its children, or that has
// nothing saved. A miss starts turns in a session whose client never takes
// them, or leaves a worker's news unread.
// Owner: daemon opening of a session with no client.
#[test]
fn only_a_session_that_takes_daemon_turns_opens_with_no_client() {
    let opening = |idle_wake, child_threads| {
        let setup = SessionSetup {
            idle_wake,
            child_threads,
            ..SessionSetup::default()
        };
        Some(SavedOpening::of_setup(
            &setup,
            TRUSTED,
            PermissionMode::Supervised,
        ))
    };
    let asked = || opening(IdleWake::Turn, ChildThreads::Daemon);
    let reporting = |opening| JobRecord {
        reports_to: Some(Addressed::Here(SessionId::new())),
        ..session_job(opening)
    };
    let quiet = || opening(IdleWake::Never, ChildThreads::Daemon);
    let cases = [
        ("asked", session_job(asked()), Ok(())),
        ("reports", reporting(quiet()), Ok(())),
        (
            "did not ask",
            session_job(quiet()),
            Err(NotUnattended::TakesNoTurns),
        ),
        (
            "its host runs its children",
            session_job(opening(IdleWake::Turn, ChildThreads::Host)),
            Err(NotUnattended::TakesNoTurns),
        ),
        (
            "nothing saved",
            reporting(None),
            Err(NotUnattended::NothingSaved),
        ),
    ];
    for (case, job, expected) in cases {
        assert_eq!(
            SavedOpening::of_job(&job, OpenedFor::DaemonTurn).map(|_| ()),
            expected,
            "{case}"
        );
    }
}

// Covers: a session that trusted its project's hooks opens by itself with
// them only while the setting is on, without them once it is off, and,
// while nobody chose, not at all if its project defines hooks, or has a
// hooks file that cannot be read, as the app
// that opened it may have its own switch off, and without the trust if it
// defines none; one that did not trust them never gains them. A miss runs a
// project's commands for a person who turned them off, or stops the pull
// request news of sessions that have no hooks to run.
// Owner: daemon opening of a session with no client.
#[test]
fn the_hooks_setting_only_takes_trust_from_a_session_opened_with_no_client() {
    use ProjectTrust::{Trusted, Untrusted};
    let project = |hooks: Option<&str>| {
        let project = TempDir::new().unwrap();
        std::fs::create_dir(project.path().join(".rho")).unwrap();
        if let Some(hooks) = hooks {
            std::fs::write(project.path().join(".rho/hooks.toml"), hooks).unwrap();
        }
        project
    };
    let hooked = project(Some(
        "version = 1\n[[hook]]\nid = \"probe\"\non = \"run_completed\"\ncommand = [\"./.rho/hooks.toml\"]\ntimeout = \"5s\"\n",
    ));
    let (bare, unreadable) = (project(None), project(Some("not toml")));
    let (hooked, bare, unreadable) = (hooked.path(), bare.path(), unreadable.path());
    let removed = &bare.join("removed worktree");
    let cases = [
        (Trusted, Some(true), hooked, Ok(Trusted)),
        (Trusted, Some(true), bare, Ok(Trusted)),
        (Trusted, Some(false), hooked, Ok(Untrusted)),
        (Trusted, None, hooked, Err(NotUnattended::HooksUndecided)),
        (Trusted, None, removed, Err(NotUnattended::HooksUndecided)),
        (Trusted, None, bare, Ok(Untrusted)),
        (
            Trusted,
            None,
            unreadable,
            Err(NotUnattended::HooksUndecided),
        ),
        (Untrusted, Some(true), hooked, Ok(Untrusted)),
        (Untrusted, Some(false), hooked, Ok(Untrusted)),
        (Untrusted, None, hooked, Ok(Untrusted)),
    ];
    for (had, setting, workspace, expected) in cases {
        let trust = ProjectTrusts {
            hooks: had,
            ..TRUSTED
        };
        let opening = SavedOpening::of_setup(&setup(), trust, PermissionMode::Supervised);
        assert_eq!(
            opening
                .under_hooks_setting(setting, workspace)
                .map(|saved| saved.project_trust),
            expected.map(|hooks| ProjectTrusts { hooks, ..trust }),
            "had {had:?}, setting {setting:?}, in {workspace:?}"
        );
    }
}

// Covers: a session that opened in a more permissive mode than it was last
// in, as when the configured default is looser now, is put back in the one
// it had, and one that opened stricter stays so. A miss lets an edit of the
// config loosen a session nobody watches.
// Owner: daemon opening of a session with no client.
#[tokio::test]
async fn a_session_opens_in_no_looser_a_mode_than_it_had() {
    use PermissionMode::{Bypass, Plan, Supervised};
    let cases = [
        (Bypass, Plan, Plan),
        (Bypass, Supervised, Supervised),
        (Plan, Bypass, Plan),
    ];
    for (opens_in, had, expected) in cases {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
            home.path(),
            ScriptedForge::new(),
        );
        let provider = Arc::new(HangUntilCancel);
        let (_, mut opened) = opened_unadded(
            &sessions,
            &root,
            Load::Saved,
            provider,
            /*parent*/ None,
        )
        .await;
        let Engine::Rho(runtime) = &mut opened.engine else {
            panic!("a session on Rho's loop");
        };
        runtime
            .set_permission_mode(opens_in, &opened.config)
            .await
            .unwrap();

        let held = opened
            .held_to(/*own*/ None, ModeCap(had))
            .await
            .expect("it opens");

        let Engine::Rho(runtime) = &held.engine else {
            panic!("a session on Rho's loop");
        };
        assert_eq!(
            runtime.permission_mode(),
            expected,
            "opens in {opens_in:?}, was in {had:?}"
        );
    }
}

// Covers: a session another runtime's agent runs is held to the mode it was
// last in too. A miss runs Claude Code in a looser mode with nobody there.
// Owner: daemon opening of a session with no client.
#[tokio::test]
async fn an_agents_session_opens_in_no_looser_a_mode_than_it_had() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    let root = TempDir::new().unwrap();
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(&home).unwrap())),
        &home,
        ScriptedForge::new(),
    );
    let mut agent = claude_code(root.path());
    agent.set_permission_mode(PermissionMode::Bypass).unwrap();
    let turns = AcpTurns::create(
        SessionId::new(),
        root.path().to_owned(),
        agent,
        SessionProvenance {
            origin: SessionOrigin::Daemon,
            parent: None,
            started_by: None,
        },
    )
    .unwrap();
    let provider = Arc::new(HangUntilCancel);
    let (_, opened) = opened_unadded(
        &sessions,
        &root,
        Load::Saved,
        provider,
        /*parent*/ None,
    )
    .await;
    let opened = OpenedSession {
        engine: Engine::Acp(Box::new(turns)),
        ..opened
    };

    let held = opened
        .held_to(/*own*/ None, ModeCap(PermissionMode::Plan))
        .await
        .expect("it opens");

    let Engine::Acp(turns) = &held.engine else {
        panic!("a session on Claude Code");
    };
    assert_eq!(
        turns.options().permission_mode.current,
        rho_protocol::PermissionMode::Plan
    );
}

// Covers: a session whose own model the login cannot sign in to, which
// opened on the config's instead, is refused, as one that cannot be opened;
// one on its own model opens. A miss sends a conversation to another
// provider with nobody there, and leaves the session on it for good.
// Owner: daemon opening of a session with no client.
#[tokio::test]
async fn a_session_opens_on_its_own_model_or_not_at_all() {
    let mut opens = Vec::new();
    for on_its_own in [true, false] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
            home.path(),
            ScriptedForge::new(),
        );
        let provider = Arc::new(HangUntilCancel);
        let (_, opened) = opened_unadded(
            &sessions,
            &root,
            Load::Saved,
            provider,
            /*parent*/ None,
        )
        .await;
        let Engine::Rho(runtime) = &opened.engine else {
            panic!("a session on Rho's loop");
        };
        let runs_on = runtime.current_model();
        let own = if on_its_own {
            runs_on
        } else {
            CurrentModel {
                provider: "elsewhere".into(),
                ..runs_on
            }
        };
        let held = opened
            .held_to(Some(&own), ModeCap(PermissionMode::Bypass))
            .await;
        opens.push(held.map(|_| ()).map_err(|error| cannot_open(&error)));
    }
    assert_eq!(opens, [Ok(()), Err(true)]);
}

// Covers: a mode a person sets while the session is loaded is the one the
// daemon opens it in later. A miss reopens a session a person put in Plan in
// the mode it first opened in.
// Owner: daemon opening of a session with no client.
#[tokio::test]
async fn a_changed_mode_is_the_one_the_session_opens_in_next() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let session = load(&sessions, &root, Load::Waking).await;
    let saved = || sessions.jobs.get(&session.job).unwrap().opening.unwrap();
    let opened_with = saved();

    sessions
        .configure(SessionConfigureParams {
            session: session_to_wire(session.id.clone()),
            change: SessionChange::PermissionMode {
                mode: rho_protocol::PermissionMode::Plan,
            },
        })
        .await
        .unwrap();

    assert_eq!(
        saved(),
        SavedOpening {
            permission_mode: ModeCap(PermissionMode::Plan),
            ..opened_with
        }
    );
}

// Covers: a session is reopened before the disk has what it opened with. A
// daemon killed right then has the next one open it in the looser mode, or
// with the trust, it had before.
// Owner: daemon opening of a session with no client.
#[tokio::test]
async fn a_reopen_waits_until_what_it_opened_with_is_saved() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let provider = Arc::new(HangUntilCancel);
    let (record, opened) = opened_unadded(
        &sessions,
        &root,
        Load::Saved,
        provider,
        /*parent*/ None,
    )
    .await;
    let id = record.id.clone();
    sessions.jobs.register(record).unwrap();
    let reused = SessionJobRecord::Reuse(sessions.jobs.get(&id).unwrap());
    let (told, waited) = std::sync::mpsc::channel();
    let jobs = Arc::downgrade(&sessions.jobs);
    sessions.jobs.on_wait(move |id| {
        let job = jobs.upgrade().and_then(|jobs| jobs.get(id));
        let _ = told.send(job.is_some_and(|job| job.opening.is_some()));
    });

    sessions
        .add(reused, opened, FirstTurn::Daemon)
        .await
        .unwrap();

    assert!(waited.try_iter().any(|has_opening| has_opening));
}

// Covers: a session the daemon cannot open shows why as a turn that failed,
// which the session it reports to hears once however often the daemon
// tries; one with nothing saved, as every session an earlier rho last
// opened, or whose hooks trust nobody decided, shows no failure, and its
// starter hears only the restart notice.
// Both answer the caller why. A miss leaves a worker stopped with nobody
// told, or fails each older session at its first news after an update.
// Owner: daemon opening of a session with no client.
#[tokio::test]
async fn only_a_session_with_an_opening_shows_that_it_could_not_be_opened() {
    let on_its_host = SessionSetup {
        child_threads: ChildThreads::Host,
        ..SessionSetup::default()
    };
    let opening = SavedOpening::of_setup(&on_its_host, TRUSTED, PermissionMode::Supervised);
    let trusting = SavedOpening::of_setup(&setup(), TRUSTED, PermissionMode::Supervised);
    let cases = [
        (None, NotUnattended::NothingSaved),
        (Some(opening), NotUnattended::TakesNoTurns),
        (Some(trusting), NotUnattended::HooksUndecided),
    ];
    for (opening, why) in cases {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let forge = ScriptedForge::new();
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
            home.path(),
            forge.clone(),
        );
        let starter = load(&sessions, &root, Load::Waking).await;
        let inbox = starter.peer_wake.links.inbox().expect("the starter hears");
        let job = JobRecord {
            workspace: root.path().join("gone"),
            ..session_job(opening)
        };
        let (id, session) = (job.id.clone(), job.subject.session().unwrap().clone());
        sessions.jobs.register(job).unwrap();
        sessions.jobs.set_reports_to(&id, Some(&starter.address()));
        let turn = TurnRecord::starting(/*key*/ None);
        sessions
            .jobs
            .start_turn(&id, turn, CallerContext::ROOT)
            .unwrap();
        sessions
            .jobs
            .end_turn(
                &id,
                TurnEnd::Completed,
                None,
                StarterNotice::Nothing,
                WordChange::Keep,
                WorkLeft::Nothing,
            )
            .unwrap();
        watch_for_tests(&forge, &sessions.pull_requests.inbox(&session, root.path())).await;
        let mut heard = Vec::new();
        let mut hear = || {
            let mut taken = inbox.take();
            heard.extend(taken.notices.iter().map(|notice| notice.event.clone()));
            inbox.commit(&mut taken);
        };

        // As the daemon starts and the starter loads, then as news comes
        // twice.
        sessions.note_restart_notices();
        sessions.tell_untold_ends(&starter);
        hear();
        let mut answers = Vec::new();
        for _ in 0..2 {
            let opened = sessions
                .session_unattended(&session, OpenedFor::DaemonTurn)
                .await;
            answers.push(opened.map(|_| ()).map_err(|error| error.message));
            hear();
        }

        let error = why.to_string();
        let restarted = PeerEvent::Restarted {
            pull_requests: vec!["https://github.com/acme/widgets/pull/12".into()],
        };
        let (events, state) = match why {
            NotUnattended::NothingSaved | NotUnattended::HooksUndecided => {
                (vec![restarted], JobState::Ended(TurnEnd::Completed))
            }
            NotUnattended::TakesNoTurns => {
                let failed = PeerTurnEnd::Failed {
                    error: error.clone(),
                };
                (
                    vec![restarted, PeerEvent::TurnEnded(failed)],
                    JobState::Ended(TurnEnd::Failed(error.clone())),
                )
            }
        };
        assert_eq!(
            (heard, sessions.jobs.get(&id).unwrap().state, answers),
            (events, state, vec![Err(error.clone()), Err(error)]),
            "{why:?}"
        );
    }
}

/// A session saved in `workspace` that no client has open, which opened
/// with `opening` and runs in its mode. Another runtime's, as it reopens
/// with no model of Rho's. The store is `home`'s.
fn closed_session(
    home: &Path,
    workspace: &Path,
    opening: SavedOpening,
) -> (Arc<Sessions>, SessionId) {
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home).unwrap())),
        home,
        ScriptedForge::new(),
    );
    let id = SessionId::new();
    let runtime = AgentRuntime::ClaudeCli;
    let (saved, _) = Session::create_on_agent(
        workspace,
        id.as_str(),
        SavedAgent::named(runtime.session_agent().unwrap(), "any"),
        runtime,
        SessionOrigin::Daemon.into(),
        opening.permission_mode.0.into(),
    )
    .unwrap();
    let model = rho_sdk::model::ModelIdentity::new("claude-code", "claude-code", "opus");
    saved.save_engine_prompt("remember this", model).unwrap();
    let job = JobRecord::new_session(JobId::generate(), workspace.to_owned(), id.clone());
    sessions
        .jobs
        .register(JobRecord {
            opening: Some(opening),
            ..job
        })
        .unwrap();
    (sessions, id)
}

/// Prompts session `id` under `grant` and `limit`; how that failed, as a
/// turn that started does too, with no `claude` to run.
async fn prompt_closed(
    sessions: &Sessions,
    id: &SessionId,
    grant: CallerContext,
    limit: Option<&SessionLimit>,
) -> Option<ErrorCode> {
    let params = SessionPromptParams {
        author: PromptAuthor::Person,
        session: session_to_wire(id.clone()),
        content: vec![ContentBlock::Text {
            text: "go on".into(),
        }],
        timeout_ms: None,
        environment: environment(&[("PROMPTER", "here")]),
        idempotency_key: None,
        grant: Some(grant.into()),
    };
    let answer = sessions.prompt_within(params.into(), limit).await;
    answer.err().and_then(|error| error.error_code())
}

// Covers: a session closed since a client opened it, prompted through session
// control, reopens with the setup it had, in the prompt's environment and
// trust with nothing of the first client's; a client's own prompt, which
// says nothing of a setup, reopens it with none, and so does any whose
// children only its client's host could run. A miss costs the session its
// tools and its provider's prompt cache, or hands one session's variables,
// or its trust in a project, to another.
// Owner: daemon session reopening.
#[tokio::test]
async fn a_prompt_from_session_control_reopens_a_session_with_the_setup_it_had() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    let had = SessionSetup {
        mcp_servers: Vec::new(),
        ..setup()
    };
    let on_its_host = SessionSetup {
        child_threads: ChildThreads::Host,
        ..had.clone()
    };
    let agent = CallerContext {
        depth: 1,
        ..CallerContext::ROOT
    };
    let cases = [
        (had.clone(), agent.clone(), had.clone()),
        (had, CallerContext::ROOT, SessionSetup::default()),
        (on_its_host, agent, SessionSetup::default()),
    ];
    for (opened_with, prompter, expected) in cases {
        let workspace = TempDir::new().unwrap();
        let opening = SavedOpening::of_setup(&opened_with, TRUSTED, PermissionMode::Plan);
        let (sessions, id) = closed_session(&home, workspace.path(), opening);
        let first_client = OpenWith::under(
            CallerContext::ROOT,
            &environment(&[("FIRST_CLIENT", "s3cret")]),
            opened_with.clone(),
        )
        .unwrap();
        sessions
            .pull_requests
            .keep_opening_for_tests(&id, first_client);

        prompt_closed(&sessions, &id, prompter.clone(), /*limit*/ None).await;

        let session = sessions.loaded().get(&id).cloned().expect("it reopened");
        let ambient = session.environment.current();
        if opened_with.child_threads == ChildThreads::Daemon {
            assert_eq!(sessions.last_setup(&id), opened_with);
        }
        assert_eq!(
            (
                &session.setup,
                ambient.read("PROMPTER"),
                ambient.read("FIRST_CLIENT"),
                session.environment.project_trust(),
            ),
            (
                &expected,
                Some("here".into()),
                None,
                ProjectTrusts::UNTRUSTED,
            ),
            "opened with {opened_with:?}, prompted under {prompter:?}"
        );
    }
}

// Covers: a prompt from session control whose grant, or whose linked
// machine, allows no mode as permissive as the session was last in is
// refused with the session still closed, as its job saved it, and a linked
// machine with the code of its limit. A miss opens it with the idle turns it
// had, which the daemon then runs in that mode for a refused prompter.
// Owner: daemon session reopening.
#[tokio::test]
async fn a_prompt_below_the_mode_a_session_was_last_in_leaves_it_closed() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    let plan = PermissionMode::Plan;
    let linked = SessionLimit {
        peer: rho_protocol::DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap(),
        machine: "there".into(),
        call: "rho/session/prompt",
        max_mode: plan,
        workspaces: Workspaces::Any,
        sender: None,
    };
    let cases = [
        (None, ErrorCode::InvalidParams),
        (Some(&linked), ErrorCode::NotForLinkedMachines),
    ];
    for (limit, expected) in cases {
        let workspace = TempDir::new().unwrap();
        let opening = SavedOpening::of_setup(&setup(), TRUSTED, PermissionMode::Bypass);
        let (sessions, id) = closed_session(&home, workspace.path(), opening);
        let job = || match sessions.jobs.session_job(&id) {
            SessionJob::Last(job) => job,
            SessionJob::Busy(_) | SessionJob::New => panic!("its job, with no turn under way"),
        };
        let before = job();
        let mut grant = CallerContext {
            depth: 1,
            ..CallerContext::ROOT
        };
        grant.scope.max_mode = Some(ModeCap(plan));

        let refused = prompt_closed(&sessions, &id, grant, limit).await;

        let loaded = sessions.loaded().contains_key(&id);
        assert_eq!((refused, loaded, job()), (Some(expected), false, before));
    }
}

// Covers: the MCP servers a session's client brought, which are never saved,
// come back with a prompt from session control while the daemon keeps the
// opening, which stays kept until the session reopens; without it the rest
// of the setup still does. A miss costs a session that watches a pull
// request its client's servers at the first such prompt.
// Owner: daemon session reopening.
#[tokio::test]
async fn a_kept_opening_gives_back_its_clients_mcp_servers() {
    let (home, root) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let session = load(&sessions, &root, Load::Waking).await;
    let id = &session.id;
    let opening = SavedOpening::of_setup(&setup(), TRUSTED, PermissionMode::Supervised);
    sessions.jobs.set_opening(&session.job, opening);
    let kept = OpenWith::under(CallerContext::ROOT, &environment(&[]), setup()).unwrap();
    sessions.pull_requests.keep_opening_for_tests(id, kept);

    let while_kept = [sessions.last_setup(id), sessions.last_setup(id)];
    sessions.pull_requests.drop_opening(id);
    let once_dropped = sessions.last_setup(id);

    let without_servers = SessionSetup {
        mcp_servers: Vec::new(),
        ..setup()
    };
    assert_eq!(
        (while_kept, once_dropped),
        ([setup(), setup()], without_servers)
    );
}
