use std::{path::PathBuf, sync::Arc};

use pretty_assertions::assert_eq;
use rho_protocol::{
    BotLevel, ClientEnvironment, ContentBlock, InputAnswer, PromptAuthor, SessionAnswerParams,
    SessionAnswerQuery, SessionAttachParams, SessionAttachQuery, SessionId, SessionNewParams,
    SessionNewQuery, SessionPromptParams, SessionPromptQuery, SessionSetup,
};

use super::*;
use crate::{
    app::{
        bot::{
            test_support::{has_bot, Fake, CHANNEL, JOHN},
            Bots,
        },
        daemon_host::{
            jobs::{JobRegistry, JobStore},
            sessions::{
                feed::ResumeFrom,
                pull_request_wake::watch_for_tests,
                queue::{tests::message, Owner},
                reopen::parse_session,
                test_sessions::{isolated_delete_home, until},
            },
            wire::session_to_wire,
        },
        pull_requests::ScriptedForge,
    },
    git::test_git::git,
    workspace::TRUST_PROJECT_HOOKS_ENV,
};

/// A daemon whose bot asks its person for work in the Git project `shop`,
/// while the user's hooks file has a wrong blocking hook.
struct Asking {
    sessions: Arc<Sessions>,
    bots: Bots,
    forge: Arc<ScriptedForge>,
    chat: Arc<LoadedSession>,
    hooks: PathBuf,
    shop: PathBuf,
    _fake: Fake,
    _code: tempfile::TempDir,
}

impl Asking {
    /// `None` where this test can't run, or runs in a process of its own.
    async fn new() -> Option<Self> {
        if !has_bot() {
            return None;
        }
        let home = isolated_delete_home()?;
        let home = crate::paths::canonicalize(&home).unwrap();
        std::fs::create_dir_all(home.join("sessions")).unwrap();
        std::fs::write(
            home.join("config.toml"),
            r#"
                [model]
                provider = "fake"
                model = "m"
                auth = "none"
                [providers.custom.fake]
                base_url = "http://127.0.0.1:9/v1"
                prompt_cache_ttl = "1h"
                [behavior]
                trust_project_hooks = true
            "#,
        )
        .unwrap();
        let hooks = home.join("hooks.toml");
        let wrong = "version = 1\n[[hook]]\nid = \"guard\"\non = \"before_tool_use\"\n";
        std::fs::write(&hooks, wrong).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let code = crate::paths::canonicalize(folder.path()).unwrap();
        let shop = code.join("shop");
        std::fs::create_dir_all(&shop).unwrap();
        git(&shop, &["init", "--quiet", "--initial-branch=main"]);
        git(&shop, &["commit", "--quiet", "--allow-empty", "-m", "base"]);

        let fake = Fake::start_in(home.clone()).await;
        let bots = fake.in_channel().await;
        let level = BotLevel::Work;
        bots.set_level(CHANNEL, JOHN, level).await.unwrap();
        bots.set_can_read(CHANNEL, &code, /*allowed*/ true).unwrap();
        fake.asks_for_work_in(&bots, &shop, "Fix the door");
        let jobs = Arc::new(JobRegistry::open(JobStore::open(&home).unwrap()));
        let forge = ScriptedForge::new();
        let sessions = Sessions::with_bot(jobs, &home, forge.clone(), Some(bots.clone()));
        let chat = || {
            let loaded = sessions.loaded();
            let mut loaded = loaded.values();
            loaded.find(|session| session.has_bot_approvals()).cloned()
        };
        tokio::select! {
            () = sessions.show_bot_approvals(&bots) => panic!("it stopped asking"),
            () = until(|| chat().is_some(), "nothing was asked") => {}
        }
        let chat = chat().unwrap();
        assert_eq!(chat.environment.watch().missing().len(), 1);
        Some(Self {
            sessions,
            bots,
            forge,
            chat,
            hooks,
            shop,
            _fake: fake,
            _code: folder,
        })
    }

    async fn yes(&self) -> Result<(), String> {
        let asked = self.chat.feed.attach(ResumeFrom::default()).inputs;
        let answer = SessionAnswerQuery::from(SessionAnswerParams {
            session: session_to_wire(self.chat.id.clone()),
            request: asked[0].id,
            answer: InputAnswer::AllowOnce,
        });
        let answered = Box::pin(self.sessions.answer(answer)).await;
        answered.map(drop).map_err(|error| error.message)
    }

    fn has_turn(&self) -> bool {
        let job = self.sessions.jobs.get(&self.chat.job).unwrap();
        job.turn.is_some()
    }
}

// Covers: approved work that runs without its project's own hooks, though its
// person trusts them, as the chat it is started from trusts no project; and
// their trust outliving the setting in what the work starts
// Owner: daemon bot work
#[tokio::test]
async fn work_runs_with_the_hooks_of_a_trusted_project() {
    let Some(asking) = Asking::new().await else {
        return;
    };
    let projects = asking.shop.join(".rho/hooks.toml");
    std::fs::create_dir(projects.parent().unwrap()).unwrap();
    std::fs::rename(&asking.hooks, &projects).unwrap();
    let refused = asking.yes().await.unwrap_err();
    assert!(refused.contains("the hook \"guard\""), "{refused}");

    std::fs::remove_file(&projects).unwrap();
    asking.yes().await.unwrap();
    let work = parse_session(&SessionId::new(asking.bots.works().remove(0))).unwrap();
    let work = asking.sessions.loaded().get(&work).cloned().unwrap();
    assert!(work.environment.project_trust().hooks.is_trusted());

    asking.sessions.set_hooks_trust(false).await.unwrap();
    let inherited = work.environment.current().read(TRUST_PROJECT_HOOKS_ENV);
    let environment: ClientEnvironment = inherited
        .map(|value| (TRUST_PROJECT_HOOKS_ENV.to_owned(), value))
        .into_iter()
        .collect();
    let child = SessionNewQuery::from(SessionNewParams {
        cwd: asking.shop.clone(),
        environment: environment.knowing_hooks_setting(),
        agent: None,
        setup: SessionSetup::default(),
        parent: Some(session_to_wire(work.id.clone())),
        grant: None,
        worktree: false,
    });
    let child = Box::pin(asking.sessions.open_new(child)).await.unwrap();
    let child = parse_session(&child.session).unwrap();
    let child = asking.sessions.loaded().get(&child).cloned().unwrap();
    assert!(!child.environment.project_trust().hooks.is_trusted());
}

// Covers: a worktree and its branch left behind by a session opened for work
// that then couldn't be recorded
// Owner: daemon bot work
#[tokio::test]
async fn a_session_opened_for_no_work_goes_with_its_worktree() {
    let Some(asking) = Asking::new().await else {
        return;
    };
    std::fs::remove_file(&asking.hooks).unwrap();
    asking.yes().await.unwrap();
    let opened = SessionId::new(asking.bots.works().remove(0));
    let id = parse_session(&opened).unwrap();
    let sessions = &asking.sessions;
    let worktree = sessions.loaded().get(&id).unwrap().workspace.clone();
    let branches = || git(&asking.shop, &["branch", "--list", "rho/*"]);
    assert!(worktree.is_dir() && !branches().is_empty());

    sessions.discard_work(&opened).await;
    let is_loaded = sessions.loaded().contains_key(&id);
    assert_eq!(
        (worktree.is_dir(), branches().as_str(), is_loaded),
        (false, "", false)
    );
}

// Covers: a turn a restart cut off that never goes on, though the file is
// right and its person is there, as no result waits to start one
// Owner: daemon bot chat
#[tokio::test]
async fn a_turn_a_restart_cut_off_goes_on_once_the_hook_is_right() {
    let Some(asking) = Asking::new().await else {
        return;
    };
    let Asking { sessions, chat, .. } = &asking;
    sessions.resume_after_restart(vec![chat.id.clone()]);
    let attach = SessionAttachQuery::from(SessionAttachParams {
        session: session_to_wire(chat.id.clone()),
        environment: Default::default(),
        setup: Default::default(),
        after: None,
    });
    let _follows = Box::pin(sessions.attach(attach)).await.unwrap();
    assert!(!asking.has_turn());
    std::fs::remove_file(&asking.hooks).unwrap();
    sessions.reload_chat_hooks(chat).await;
    assert!(asking.has_turn());
}

// Covers: a quiet chat compacted while it misses a blocking hook, or no more
// once it doesn't
// Owner: daemon bot chat
#[tokio::test]
async fn a_chat_that_misses_a_blocking_hook_is_not_compacted() {
    let Some(asking) = Asking::new().await else {
        return;
    };
    let chat = &asking.chat;
    assert!(!chat.waits_for_compaction("fake", "m").await);
    std::fs::remove_file(&asking.hooks).unwrap();
    asking.sessions.reload_chat_hooks(chat).await;
    assert!(chat.waits_for_compaction("fake", "m").await);
}

// Covers: approved work that runs without a blocking hook, as the chat it is
// started from was opened with a warning; and a yes that doesn't count once
// the file is right, until the chat has read it again
// Owner: daemon bot work
#[tokio::test]
async fn a_yes_starts_no_work_that_misses_a_blocking_hook() {
    let Some(asking) = Asking::new().await else {
        return;
    };
    let refused = asking.yes().await.unwrap_err();
    assert!(refused.contains("the hook \"guard\""), "{refused}");
    let bots = &asking.bots;
    assert_eq!((bots.open_approvals().len(), bots.works().len()), (1, 0));

    std::fs::remove_file(&asking.hooks).unwrap();
    asking.yes().await.unwrap();
    assert!(asking.chat.chat_misses().is_some());
    assert_eq!((bots.open_approvals().len(), bots.works().len()), (0, 1));
}

// Covers: a model that runs in the chat without a blocking hook and with
// nobody there, once a question opened it: for a result that waited, another
// session's prompt or a turn a restart cut off, whoever attaches; and a
// result that still waits though the file is right
// Owner: daemon bot chat
#[tokio::test]
async fn only_a_person_starts_a_turn_in_a_chat_that_misses_a_blocking_hook() {
    let Some(asking) = Asking::new().await else {
        return;
    };
    let Asking {
        sessions,
        chat,
        forge,
        ..
    } = &asking;
    let inbox = sessions.pull_requests.inbox(&chat.id, &chat.workspace);
    watch_for_tests(forge, &inbox).await;
    let wakes = &sessions.pull_requests;
    wakes.fail_checks_for_tests(forge, &["ci"], 1).await;
    let waits = chat.background.awaited().unwrap();
    assert!(waits.has_result());
    assert_eq!(sessions.deliver_idle_results(chat, &waits), None);

    let id = session_to_wire(chat.id.clone());
    let prompt = SessionPromptParams {
        author: PromptAuthor::Person,
        session: id.clone(),
        content: vec![ContentBlock::Text { text: "hi".into() }],
        timeout_ms: None,
        environment: Default::default(),
        idempotency_key: None,
        grant: None,
    };
    let sent = SessionPromptQuery::from(prompt).sent_by(SessionId::new("another"));
    let refused = Box::pin(sessions.prompt(sent)).await.err().unwrap().message;
    assert!(refused.contains("the hook \"guard\""), "{refused}");
    let may = |by, unattended| chat.check_chat_prompt(by, unattended).is_ok();
    assert!(may(PromptedBy::Person, false) && !may(PromptedBy::Person, true));
    // One that waited over a restart, whose sender may be gone.
    chat.queue_message(&message("waited", Owner::Person))
        .unwrap();
    chat.look_at_queue();
    until(|| chat.queue.listed().held, "it is not held").await;
    assert!(!asking.has_turn());

    sessions.resume_after_restart(vec![chat.id.clone()]);
    let attach = SessionAttachQuery::from(SessionAttachParams {
        session: id,
        environment: Default::default(),
        setup: Default::default(),
        after: None,
    });
    Box::pin(sessions.attach(attach)).await.unwrap();
    assert!(sessions.restart_resumes.waits(&chat.id) && !asking.has_turn());

    std::fs::remove_file(&asking.hooks).unwrap();
    tokio::select! {
        () = sessions.show_bot_approvals(&asking.bots) => panic!("it stopped asking"),
        () = until(|| asking.has_turn(), "what waited is not delivered") => {}
    }
}
