use pretty_assertions::assert_eq;
use rho_bot::{test_support::*, *};
use rho_sdk::model::Message;
use rho_sessions::session::{Session, SessionMark, SessionSummary};
// Covers: what people wrote kept where no one finds it to delete, in a
// session whose place another took, or whose channel, bot or record is gone;
// the one that answers listed among a person's own
// Owner: runtime contract
#[tokio::test]
async fn a_session_that_answers_no_more_is_listed_as_done() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let folder = bots.folder(CHANNEL);
    std::fs::create_dir_all(&folder).unwrap();
    let root = folder.ancestors().nth(2).unwrap().join("sessions");
    for id in ["first", "second"] {
        let saved = Session::create_with_id_in_root_for_test(&root, &folder, id).unwrap();
        saved.append_message(&Message::user_text("hi")).unwrap();
    }
    let listed = || {
        let mut listed = Session::list_all_in_root(&root).unwrap();
        listed.sort_by(|one, other| one.id.cmp(&other.id));
        let done = |session: &SessionSummary| {
            let at = session.updated_at;
            session.mark == Some(SessionMark::Done { at })
        };
        assert!(listed.iter().all(done), "{listed:?}");
        let ids = listed.into_iter().map(|session| session.id);
        ids.collect::<Vec<_>>()
    };

    bots.set_session(CHANNEL, "first").unwrap();
    bots.set_session(CHANNEL, "second").unwrap();
    assert_eq!(listed(), ["first"], "replaced");
    fake.remove(&bots, Part::Channel(CHANNEL)).await;
    assert_eq!(listed(), ["first", "second"], "channel removed");
    bots.add_channel(CHANNEL).await.unwrap();
    bots.set_session(CHANNEL, "second").unwrap();
    let restarted = fake.bots();
    assert_eq!(listed(), ["first"], "restarted");
    fake.remove(&restarted, Part::Whole).await;
    assert_eq!(listed(), ["first", "second"], "bot removed");
    std::fs::write(fake.file(), "{").unwrap();
    assert_eq!(listed(), ["first", "second"], "record unreadable");
    std::fs::remove_file(fake.file()).unwrap();
    assert_eq!(listed(), ["first", "second"], "record gone");
}
