use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire, Ask, BotLevel, DaemonId, DaemonIdentity, InputAnswer, InputRequestId,
    QuestionAnswer, SessionAnswerParams, SessionAnswerQuery,
};
use tempfile::TempDir;

use super::*;
use crate::app::daemon_host::{
    jobs::{JobRegistry, JobStore},
    sessions::{
        bot_work::WorkEnd,
        feed::ResumeFrom,
        inputs::AgentAnswerer,
        test_sessions::{insert, opened_unsaved, until},
    },
    wire::session_to_wire,
};
use rho_bot::{
    test_support::{Fake, CHANNEL, JOHN},
    Part,
};
use rho_pull_requests::ScriptedForge;

struct Asking {
    sessions: Arc<Sessions>,
    bots: Bots,
    root: TempDir,
    fake: Fake,
}

impl Asking {
    async fn new() -> Self {
        let fake = Fake::start().await;
        let bots = fake.in_channel().await;
        let jobs = Arc::new(JobRegistry::open(JobStore::open(fake.home()).unwrap()));
        let bot = bots.clone();
        let sessions = Sessions::with_bot(jobs, fake.home(), ScriptedForge::new(), bot);
        Self {
            sessions,
            bots,
            root: TempDir::new().unwrap(),
            fake,
        }
    }

    /// A session that talks in `place` from now on, which nobody has written
    /// in yet.
    async fn session(&self, place: BotPlace) -> Arc<LoadedSession> {
        self.seat(&self.bots, place).await
    }

    async fn seat(&self, owner: &Bots, place: BotPlace) -> Arc<LoadedSession> {
        let session = opened_unsaved(&self.sessions, &self.root).await;
        let bot = owner.session_in(place, &session.id);
        owner.set_talks_in(place, &session.id).unwrap();
        let session = LoadedSession {
            bot: Some(bot),
            ..session
        };
        insert(&self.sessions, session)
    }

    /// Someone asks for work in the channel.
    async fn asks(&self) {
        self.asks_in(std::path::Path::new("/code/shop")).await;
    }

    async fn asks_in(&self, folder: &std::path::Path) {
        let work = BotLevel::Work;
        self.bots.set_level(CHANNEL, JOHN, work).await.unwrap();
        self.fake.asks_for_work_in(&self.bots, folder, "Fix it");
        self.sessions.show_bot_approvals_now(&self.bots).await;
    }

    async fn answers(&self, session: &LoadedSession, answer: InputAnswer) -> Result<(), String> {
        let open = open(session);
        let request = open.first().map_or(InputRequestId(0), |(id, _)| *id);
        let params = SessionAnswerParams {
            session: session_to_wire(session.id.clone()),
            request,
            answer,
        };
        let answered = self.sessions.answer(SessionAnswerQuery::from(params)).await;
        answered.map(drop).map_err(|error| error.message)
    }
}

/// The approvals open in `session`, as a client that attaches is told.
fn open(session: &LoadedSession) -> Vec<(InputRequestId, String)> {
    let open = session.feed.attach(ResumeFrom::default()).inputs;
    open.into_iter()
        .filter_map(|request| match request.ask {
            Ask::Approval(ask) => Some((request.id, ask.reason)),
            _ => None,
        })
        .collect()
}

/// What `session` saved.
fn saved_text(session: &LoadedSession) -> String {
    let engine = session.engine.try_lock();
    let file = engine
        .as_ref()
        .ok()
        .and_then(|engine| engine.as_ref()?.as_rho()?.saved_file().cloned());
    file.map_or_else(String::new, |file| {
        std::fs::read_to_string(file.path()).unwrap()
    })
}

/// The rows `session` saved that say how something ended.
fn lines(session: &LoadedSession) -> Vec<String> {
    let text = saved_text(session);
    let rows = text.lines().filter(|line| line.contains("asked for work"));
    let how = ["approved", "refused", "closed"];
    rows.filter_map(|row| how.iter().find(|how| row.contains(*how)))
        .map(|how| (*how).to_owned())
        .collect()
}

// Covers: work that a session, a starter or a program approves, or a yes
// for all later ones; an answer that counts twice; and an end nobody can see
// afterwards, as in a chat nobody has written in
// Owner: daemon bot approvals
#[tokio::test]
async fn only_the_person_answers_and_once() {
    let asking = Asking::new().await;
    let session = asking.session(BotPlace::Chat).await;
    let channel = asking.session(CHANNEL.into()).await;
    asking.asks().await;
    assert_eq!(open(&channel), []);
    let [(id, _)] = open(&session)[..] else {
        panic!("one question is open")
    };
    for by in [AgentAnswerer::StartingSession, AgentAnswerer::Outside] {
        for answer in [
            QuestionAnswer::Decline,
            QuestionAnswer::Answers {
                answers: Default::default(),
            },
        ] {
            let answered = session.change_inputs(|inputs| inputs.answer_question(id, answer, by));
            assert!(answered.unwrap_err().message.contains("only a person"));
        }
    }
    let for_all = asking.answers(&session, InputAnswer::AllowForSession).await;
    assert_eq!(
        for_all,
        Err("you can only allow this once or deny it".to_owned())
    );
    assert_eq!(open(&session).len(), 1);
    // It stays loaded for its answer.
    assert!(session.has_bot_approvals() && session.word_keeps().next().is_some());

    let no = || InputAnswer::Deny { reason: None };
    asking.answers(&session, no()).await.unwrap();
    let again = asking.answers(&session, no()).await;
    assert!(again.unwrap_err().contains("not open"));
    asking.sessions.show_bot_approvals_now(&asking.bots).await;
    assert_eq!(open(&session), []);
    until(|| lines(&session) == ["refused"], "no line stayed").await;
}

// Covers: a yes for a folder that is off the list by then, which starts
// nothing, can't help a second time either, and yet looks as if something had
// started; and one lost because the folder is away for a moment
// Owner: daemon bot approvals
#[tokio::test]
async fn a_yes_that_can_never_start_closes_the_question() {
    let asking = Asking::new().await;
    let session = asking.session(BotPlace::Chat).await;
    let folder = asking.root.path().join("shop");
    asking.asks_in(&folder).await;
    let yes = asking.answers(&session, InputAnswer::AllowOnce).await;
    assert!(yes.unwrap_err().contains("can't be opened now"));
    assert_eq!((open(&session).len(), lines(&session).len()), (1, 0));

    std::fs::create_dir(&folder).unwrap();
    let yes = asking.answers(&session, InputAnswer::AllowOnce).await;
    assert_eq!(yes, Ok(()));
    assert_eq!((open(&session).len(), asking.bots.works().len()), (0, 0));
    until(|| lines(&session) == ["closed"], "no line stayed").await;
}

// Covers: a question lost, or answered in the wrong place, when another
// session becomes the private chat, and one that stays open once its asker may
// not ask any more
// Owner: daemon bot approvals
#[tokio::test]
async fn a_question_follows_the_chat_until_it_is_withdrawn() {
    let asking = Asking::new().await;
    let first = asking.session(BotPlace::Chat).await;
    asking.asks().await;
    let second = asking.session(BotPlace::Chat).await;
    asking.sessions.show_bot_approvals_now(&asking.bots).await;
    assert_eq!((open(&first).len(), open(&second).len()), (0, 1));
    assert!(first.word_keeps().next().is_none());

    // The answer comes before the chat hears that it was withdrawn.
    let channel = Part::Channel(CHANNEL);
    asking.bots.begin_removal(channel).await.unwrap();
    let late = asking.answers(&second, InputAnswer::AllowOnce).await;
    assert!(late.unwrap_err().contains("not open"));
    asking.sessions.show_bot_approvals_now(&asking.bots).await;
    assert_eq!(open(&second), []);
    until(|| lines(&second) == ["closed"], "no line stayed").await;
}

// Covers: a way to the work on a linked machine that is lost once the machine
// has another name, or that leads to a session of this one, and a reason of
// that machine's that is cut or told twice
// Owner: daemon bot approvals
#[tokio::test]
async fn the_line_of_work_elsewhere_names_its_machine_by_id() {
    let asking = Asking::new().await;
    let chat = asking.session(BotPlace::Chat).await;
    let level = BotLevel::Work;
    asking.bots.set_level(CHANNEL, JOHN, level).await.unwrap();
    let id = DaemonId::new("6f1c2a9e-4d0b-4b8e-9a51-0c77e3a2b41d").unwrap();
    let machine = Some(DaemonIdentity::new(id.clone(), "workstation"));
    let folder = std::path::Path::new("/code/shop");
    asking
        .fake
        .asks_for_work_on(&asking.bots, machine, folder, "Fix it");
    let (question, _) = asking.bots.open_approvals().remove(0);
    let deciding = asking.bots.decide(&question).unwrap();
    assert!(deciding.started("work").unwrap());

    let end = WorkEnd::NotStarted("workstation: This can't start.".to_owned());
    let ended = asking.sessions.end_work(&asking.bots, "work", end);
    ended.await.unwrap();
    // A row is saved as JSON in a string.
    let saved = || {
        let saved = saved_text(&chat).replace('\\', "");
        saved.contains(&format!(r#""machine":"{id}""#))
            && saved.contains(r#""session":"work""#)
            // That machine's words are whole, and below Rho's own.
            && saved.contains(r#": not started""#)
            && saved.contains(r#""output":"workstation: This can't start.""#)
            && saved.contains(r#""preview":"full""#)
    };
    until(saved, "the line doesn't lead to the work").await;
}

// Covers: a linked machine that names a session of this one, or work it
// doesn't do, as the one it opened: that is deleted, or its end is taken from
// there
// Owner: daemon bot work
#[tokio::test]
async fn a_linked_machine_names_nothing_of_this_one() {
    let asking = Asking::new().await;
    let sessions = &asking.sessions;
    let theirs = asking.session(BotPlace::Chat).await;
    asking.asks().await;
    let (question, _) = asking.bots.open_approvals().remove(0);
    let under_way = "7f0c1d52-3b84-4c57-9d0e-52a1c6b8e911";
    let deciding = asking.bots.decide(&question).unwrap();
    assert!(deciding.started(under_way).unwrap());

    let here = session_to_wire(theirs.id.clone());
    let new = "0d9a4c1e-6a55-4f0b-8b57-b8f2f7f3c0aa";
    let mut may_be = Vec::new();
    for id in [here.as_str(), under_way, "../../config", "", new] {
        may_be.push(sessions.is_nothing_here(&wire::SessionId::new(id)).await);
    }
    assert_eq!(may_be, [false, false, false, false, true]);

    let id = DaemonId::new("6f1c2a9e-4d0b-4b8e-9a51-0c77e3a2b41d").unwrap();
    let machine = Some(DaemonIdentity::new(id, "workstation"));
    let folder = std::path::Path::new("/code/shop");
    asking
        .fake
        .asks_for_work_on(&asking.bots, machine, folder, "Fix it");
    let (question, _) = asking.bots.open_approvals().remove(0);
    let elsewhere = asking.bots.decide(&question).unwrap();
    // As two at once can be, which each asked before the other was saved.
    let started = elsewhere.started(under_way);
    assert!(matches!(started, Err(Refused::OtherWork)));
    let rho_bot::Target::Project(work) = &elsewhere.target else {
        unreachable!()
    };
    sessions.discard_work(work, &here).await;
    assert!(sessions.loaded().contains_key(&theirs.id));
}

// Covers: an approval shown, answered or withdrawn in the other bot's chat
// when both Discord apps hear the same writer in the same channel.
// Owner: daemon bot approvals
#[tokio::test]
async fn approvals_stay_in_their_own_chat() {
    let asking = Asking::new().await;
    let first = asking.session(BotPlace::Chat).await;
    let other = asking
        .sessions
        .bots()
        .create(&rho_protocol::BotAddParams::new("Robin", wire::BotFace::default()).additional())
        .unwrap();
    asking.fake.another_in_channel(&other).await;
    let second = asking.seat(&other, BotPlace::Chat).await;
    asking.asks().await;
    assert!(open(&second).is_empty());
    let original = open(&first);
    assert_eq!(original.len(), 1);
    other
        .set_level(CHANNEL, JOHN, BotLevel::Work)
        .await
        .unwrap();
    asking.fake.asks_for_work(&other, "Another task");
    asking.sessions.show_bot_approvals_now(&other).await;
    assert_eq!(open(&first), original);
    assert_eq!(open(&second).len(), 1);
    asking
        .answers(&second, InputAnswer::Deny { reason: None })
        .await
        .unwrap();
    assert!(other.open_approvals().is_empty());
    assert_eq!(asking.bots.open_approvals().len(), 1);
    assert_eq!(open(&first), original);
    asking
        .bots
        .set_level(CHANNEL, JOHN, BotLevel::Ask)
        .await
        .unwrap();
    asking.sessions.show_bot_approvals_now(&asking.bots).await;
    assert!(open(&first).is_empty());
    until(|| lines(&first) == ["closed"], "no withdrawal stayed").await;
    until(|| lines(&second) == ["refused"], "no refusal stayed").await;
}

// Covers: another wake during a storage outage must not spin on the same
// approval; it stays queued until a retry can publish it safely.
// Owner: daemon bot approvals.
#[tokio::test]
async fn an_unsaved_bot_approval_waits_for_the_retry_even_on_other_wakes() {
    let asking = Asking::new().await;
    let session = asking.session(BotPlace::Chat).await;
    asking.sessions.jobs.wait_saved(&session.job);
    asking
        .bots
        .set_level(CHANNEL, JOHN, BotLevel::Work)
        .await
        .unwrap();
    asking
        .fake
        .asks_for_work_in(&asking.bots, std::path::Path::new("/code/shop"), "Fix it");
    let jobs = asking.fake.home().join("jobs");
    let saved = asking.fake.home().join("saved-jobs");
    std::fs::rename(&jobs, &saved).unwrap();
    std::fs::write(&jobs, []).unwrap();
    tokio::time::pause();
    let mut retry = Instant::now();
    asking
        .sessions
        .sync_bot_approvals(&asking.bots, &mut retry)
        .await;
    assert!(open(&session).is_empty() && !session.has_bot_approvals());
    assert_eq!(asking.bots.open_approvals().len(), 1);
    std::fs::remove_file(&jobs).unwrap();
    std::fs::rename(saved, jobs).unwrap();
    asking
        .sessions
        .sync_bot_approvals(&asking.bots, &mut retry)
        .await;
    assert!(open(&session).is_empty());
    tokio::time::advance(PAUSE).await;
    asking
        .sessions
        .sync_bot_approvals(&asking.bots, &mut retry)
        .await;
    assert_eq!(open(&session).len(), 1);
    asking
        .answers(&session, InputAnswer::Deny { reason: None })
        .await
        .unwrap();
    assert!(asking.bots.open_approvals().is_empty());
}
