//! Work a person approved for their bot, which starts on another machine:
//! what a linked machine's prompt for it ([`SessionPromptQuery::for_bot`])
//! does here, through a real daemon.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{BotLinkedFolderAsked, SessionNewQueried, SessionPromptQueried},
    BotAsker, BotChannelName, BotLinkedFolderParams, BotLinkedFolderResponse, BotLinkedWork,
    BotWorkFor, Client, ContentBlock, DiscordMessage, ErrorCode, MachineStarter, MessageOrigin,
    PermissionMode, PromptAuthor, SessionAddress, SessionId, SessionNewParams, SessionNewQuery,
    SessionPromptParams, SessionPromptQuery, SessionSetup,
};

use super::{
    git_repo::init_repo,
    message_origins::replayed_user_messages,
    sessions::{settled_job, Sandbox},
    steer_retries::as_linked,
};

fn work() -> BotWorkFor {
    BotWorkFor::new(
        BotAsker::new("12", "john", BotChannelName::new("100", "agents")),
        DiscordMessage::new("Pip", "Fix it", /*bot*/ true),
    )
}

fn prompt(sandbox: &Sandbox, session: &SessionId, text: &str) -> SessionPromptQuery {
    SessionPromptQuery::new(SessionPromptParams {
        author: PromptAuthor::Person,
        session: session.clone(),
        content: vec![ContentBlock::Text { text: text.into() }],
        timeout_ms: None,
        environment: sandbox.client_environment(),
        idempotency_key: None,
        grant: None,
    })
}

async fn send(client: &Client, query: &SessionPromptQuery) -> Result<(), Option<ErrorCode>> {
    let sent = client.request::<SessionPromptQueried>(query).await;
    sent.map(|_| ()).map_err(|error| error.error_code())
}

// Covers: work on a linked machine that looks like its person's own prompt,
// or whose end goes to a session past the bot's check of who may read it;
// or whose text there isn't the task its person reads as approved; or a link,
// or an agent here, that writes "approved by you" where the
// bot's person never approved anything
// Owner: a linked machine's prompts (`mesh/linked.rs`, `sessions/start.rs`)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_link_that_started_a_session_marks_its_work_approved() {
    let there = Sandbox::new();
    let person = there.start_daemon("fixed").await;
    let here = Sandbox::new();
    let here_client = here.start_daemon("fixed").await;
    let (_bridge, linked) = as_linked(&there, &person, &here, &here_client).await;
    let here_id = here_client.daemon_identity().unwrap().id.clone();
    let new = SessionNewQuery::new(
        SessionNewParams {
            cwd: there.workspace.canonicalize().unwrap(),
            environment: there.client_environment(),
            agent: None,
            setup: SessionSetup::default(),
            parent: None,
            grant: None,
            worktree: false,
        },
        /*runtime*/ None,
    )
    .started_by_machine(MachineStarter::new(here_id.clone(), /*via*/ None));
    let started = linked.request::<SessionNewQueried>(&new).await.unwrap();
    let started = started.session;
    let theirs = there.new_session(&person).await;

    let marked = |session: &SessionId| prompt(&there, session, "do it").for_bot(work());
    let chat = SessionAddress::new(here_id, SessionId::new("chat"));
    let sent = [
        send(&linked, &marked(&started).sent_from(chat)).await,
        send(&linked, &marked(&theirs)).await,
        send(&linked, &marked(&started)).await,
        send(&linked, &marked(&started)).await,
        send(&person, &marked(&theirs)).await,
    ];
    for session in [&started, &theirs] {
        settled_job(&there, &person, session).await;
    }
    let (_, _, on_started) = replayed_user_messages(&there, &started).await;
    let (_, _, on_theirs) = replayed_user_messages(&there, &theirs).await;

    // The bridge's name for the machine that sent it, and nothing of the text
    // it sent beside the work.
    let there_called = here_client.daemon_identity().unwrap().name.clone();
    let task = DiscordMessage::new(
        format!("Pip on {there_called}"),
        "Fix it",
        /*bot*/ true,
    );
    let approved = MessageOrigin::approved_work(work().asker, task);
    let told = on_started[0].0.clone();
    assert!(told.contains("Fix it") && !told.contains("do it"), "{told}");
    let again = sent[3];
    assert!(again.is_err());
    assert_eq!(
        (sent, on_started, on_theirs),
        (
            [
                Err(Some(ErrorCode::InvalidParams)),
                Err(Some(ErrorCode::NotForLinkedMachines)),
                Ok(()),
                // Busy with the first, or past it.
                again,
                Ok(()),
            ],
            vec![(told, Some(approved))],
            vec![("do it".to_owned(), None)],
        ),
        "daemon log:\n{}",
        there.isolated.daemon_log()
    );
}

// Covers: a question for work on a linked machine that names a mode the work
// can't open in there, as Auto with no classifier or above what sessions open
// in; or Supervised though Auto can run
// Owner: a linked machine's calls (`mesh/linked_bot.rs`, `sessions/limit.rs`)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_linked_machine_says_the_mode_its_work_opens_in() {
    let there = Sandbox::new();
    let folder = there.workspace.canonicalize().unwrap();
    init_repo(&folder);
    let person = there.start_daemon("fixed").await;
    let here = Sandbox::new();
    let here_client = here.start_daemon("fixed").await;
    let (_bridge, linked) = as_linked(&there, &person, &here, &here_client).await;
    let here_id = here_client.daemon_identity().unwrap().id.clone();
    let classifier = r#"[internal_agents.permission-classifier]
provider = "xai"
model = "grok-fixture"
auth = "xai-oauth"
"#;
    for (opens_in, tables, runs_in) in [
        ("bypass", classifier, PermissionMode::Auto),
        ("bypass", "", PermissionMode::Supervised),
        ("auto", "", PermissionMode::Supervised),
        ("allow_edits", classifier, PermissionMode::Supervised),
    ] {
        there.set_config(opens_in, tables);
        let asked = BotLinkedFolderParams::new(&folder);
        let asked = linked.request::<BotLinkedFolderAsked>(&asked).await;
        let BotLinkedFolderResponse::Allowed(allowed) = asked.unwrap() else {
            panic!("the folder is refused");
        };
        assert_eq!(allowed.work, BotLinkedWork::Possible { mode: runs_in });
        let mut new = SessionNewQuery::new(
            SessionNewParams {
                cwd: folder.clone(),
                environment: Default::default(),
                agent: None,
                setup: SessionSetup::default(),
                parent: None,
                grant: None,
                worktree: true,
            },
            /*runtime*/ None,
        )
        .started_by_machine(MachineStarter::new(here_id.clone(), /*via*/ None));
        new.permission_mode = Some(runs_in);
        let opened = linked.request::<SessionNewQueried>(&new).await.unwrap();
        assert_eq!(opened.options.permission_mode.current, runs_in);
    }
}
