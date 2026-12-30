use super::session::{call, obeying};
use rho_bot::{test_support::*, *};
use std::path::Path;

use rho_protocol::BotLevel;
use rho_tools::SeenFiles;
use serde_json::json;

use rho_sessions::tools::channel_shell::TOOL_NAME;

// Covers: work asked for by an account that may not, in a folder nobody
// allowed, with more than a person reads, or as part of telling how other work
// ended
// Owner: the session's own tool
#[tokio::test]
async fn work_is_wanted_only_by_who_may_and_where_the_bot_reads() {
    let fake = Fake::start().await;
    let (bots, session, host) = obeying(&fake).await;
    let folder = tempfile::tempdir().unwrap();
    let project = project(&bots, &folder);
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::create_dir(elsewhere.path().join(".git")).unwrap();
    let wants = async |folder: &Path, task: &str| {
        let wanted = call(
            &host,
            "start_work",
            json!({ "folder": folder, "task": task }),
        );
        wanted.await.map(drop)
    };
    // His @ was written when he could only ask.
    may(&bots, BotLevel::Work).await;
    assert!(wants(&project, "x")
        .await
        .unwrap_err()
        .contains("can't start work"));
    assert!(!session
        .turn_text(&SeenFiles::default(), TOOL_NAME)
        .contains("start_work"));
    bots.turn_was(CHANNEL, TurnWas::Finished);

    let ask = fake.turn_on(&bots, fake.at(202, JOHN, CHANNEL), "session");
    session.turn_began(rho_bot::Asker::At(ask));
    assert!(session
        .turn_text(&SeenFiles::default(), TOOL_NAME)
        .contains("start_work"));
    let refused = [
        (elsewhere.path(), "x".to_owned(), "not in a folder allowed"),
        // As if it were there.
        (
            &*elsewhere.path().join("gone"),
            "x".to_owned(),
            "not in a folder allowed",
        ),
        (&*project.join("docs"), "x".to_owned(), "not the top folder"),
        (&*project, " ".to_owned(), "empty"),
        (&*project, "é".repeat(LONGEST_TASK + 1), "2001"),
    ];
    for (folder, task, why) in refused {
        let refused = wants(folder, &task).await.unwrap_err();
        assert!(refused.contains(why), "{refused}");
    }
    wants(&project, &"é".repeat(LONGEST_TASK)).await.unwrap();
    assert!(bots.wants_work(CHANNEL));
    may(&bots, BotLevel::Ask).await;
    assert!(!bots.wants_work(CHANNEL));
    bots.say_owed(CHANNEL).await.unwrap();
    assert!(fake.said().contains(&"Request withdrawn.".to_owned()));
    assert!(wants(&project, "x").await.is_err());
}

// Covers: sharing notes exposes sibling projects, or lets new work skip Git.
// Owner: the channel tool host and live bot grants
#[tokio::test]
async fn project_reads_are_independent_of_lead_notes_and_new_work() {
    let fake = Fake::start().await;
    let (bots, session, host) = obeying(&fake).await;
    let home = rho_other_agents::paths::canonicalize(fake.home()).unwrap();
    let notes = home.join("leads/old");
    let project = home.join("projects/shop");
    let sibling = home.join("projects/other");
    for folder in [&notes, &project, &sibling] {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("proof.txt"), folder.to_str().unwrap()).unwrap();
    }
    bots.set_can_read(CHANNEL, &notes, /*allowed*/ true)
        .unwrap();
    may(&bots, BotLevel::Work).await;
    bots.turn_was(CHANNEL, TurnWas::Finished);
    let ask = fake.turn_on(&bots, fake.at(202, JOHN, CHANNEL), "session");
    session.turn_began(rho_bot::Asker::At(ask));
    let read = |folder: &Path| {
        call(
            &host,
            "read_file",
            json!({"path": folder.join("proof.txt")}),
        )
    };
    assert!(read(&notes).await.unwrap().contains("old"));
    assert!(read(&project).await.is_err());
    let error = call(
        &host,
        "start_work",
        json!({"folder": notes, "task": "check"}),
    )
    .await
    .unwrap_err();
    assert!(
        error.contains("not the top folder of a Git project"),
        "{error}"
    );
    assert!(!bots.wants_work(CHANNEL));
    bots.set_can_read(CHANNEL, &project, /*allowed*/ true)
        .unwrap();
    assert!(read(&project).await.unwrap().contains("shop"));
    assert!(read(&sibling).await.is_err());
    let path = project.join("new.txt");
    assert!(
        call(&host, "write", json!({"path": path, "content": "changed"}))
            .await
            .is_err()
    );
    assert!(!path.exists());
    bots.set_can_read(CHANNEL, &project, /*allowed*/ false)
        .unwrap();
    assert!(read(&project).await.is_err());
}
