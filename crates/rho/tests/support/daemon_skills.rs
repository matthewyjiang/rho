//! Skills listed, read and changed through the daemon's socket
//! (`rho/skills/*`), as a settings screen does. The rules for the files
//! themselves are unit tested beside the daemon's `skills`.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{Method, SkillsDelete, SkillsFileGet, SkillsFileSet, SkillsList},
    Client, ClientEnvironment, ClientError, ErrorCode, SkillFolder, SkillInfo, SkillSource,
    SkillsDeleteParams, SkillsFileGetParams, SkillsFileSetParams, SkillsListParams, MAX_LINE_BYTES,
};

use super::sessions::Sandbox;

async fn call<M: Method>(client: &Client, params: M::Params) -> Result<M::Result, ErrorCode> {
    client
        .request::<M>(&params)
        .await
        .map_err(|error| match error {
            ClientError::Rpc { error, .. } => error.error_code().unwrap(),
            error => panic!("{} failed outside the protocol: {error}", M::NAME),
        })
}

async fn mine(client: &Client) -> Vec<SkillInfo> {
    call::<SkillsList>(client, SkillsListParams::default())
        .await
        .unwrap()
        .skills
        .into_iter()
        .filter(|skill| matches!(skill.source, SkillSource::User { .. }))
        .collect()
}

// Covers: a client adds, reads, edits and deletes a skill of the daemon
// user's home; a hand edit since makes the change a conflict; an agent's
// connection may read and not change; and a skill too large for one message
// is refused without ending the connection.
// Owner: daemon skills protocol.
#[tokio::test]
async fn a_client_manages_the_users_skills() {
    let sandbox = Sandbox::new();
    let folder = SkillFolder::Agents;
    let dir = sandbox.isolated.home.join(".agents/skills/notes");
    let client = sandbox.start_daemon("fixed").await;
    let agent = sandbox.connect_as_agent().await;
    let text = |body: &str| format!("---\nname: notes\ndescription: d\n---\n{body}");
    let set = |revision, body: &str| {
        SkillsFileSetParams::new(folder, "notes".to_owned(), revision, text(body))
    };
    let delete = |revision| SkillsDeleteParams::new(folder, "notes".to_owned(), revision);
    let get = || {
        SkillsFileGetParams::new(
            SkillSource::User { folder },
            "notes".to_owned(),
            /*workspace*/ None,
            ClientEnvironment::default(),
        )
    };

    let added = call::<SkillsFileSet>(&client, set(/*revision*/ None, "One.\n"))
        .await
        .unwrap();
    assert_eq!(
        (
            call::<SkillsFileSet>(&agent, set(Some(added.revision.clone()), "x")).await,
            call::<SkillsDelete>(&agent, delete(added.revision.clone())).await,
        ),
        (
            Err(ErrorCode::CapabilityRequired),
            Err(ErrorCode::CapabilityRequired)
        )
    );
    let read = call::<SkillsFileGet>(&agent, get()).await.unwrap();
    assert_eq!(
        (read.text, &read.revision),
        (Some(text("One.\n")), &added.revision)
    );
    assert_eq!(
        mine(&agent)
            .await
            .into_iter()
            .map(|skill| (skill.name, skill.path, skill.files))
            .collect::<Vec<_>>(),
        [("notes".to_owned(), Some(added.path), Some(1))]
    );

    let edited = call::<SkillsFileSet>(&client, set(Some(added.revision), "Two.\n"))
        .await
        .unwrap();
    std::fs::write(dir.join("SKILL.md"), text("By hand.\n")).unwrap();
    assert_eq!(
        (
            call::<SkillsFileSet>(&client, set(Some(edited.revision.clone()), "Three.\n")).await,
            call::<SkillsDelete>(&client, delete(edited.revision.clone())).await,
        ),
        (
            Err(ErrorCode::ConfigConflict),
            Err(ErrorCode::ConfigConflict)
        )
    );
    std::fs::write(dir.join("SKILL.md"), text("Two.\n")).unwrap();
    call::<SkillsDelete>(&client, delete(edited.revision))
        .await
        .unwrap();
    assert!(!dir.exists());

    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("SKILL.md"), text(&"x".repeat(MAX_LINE_BYTES))).unwrap();
    assert_eq!(
        call::<SkillsFileGet>(&client, get()).await,
        Err(ErrorCode::InternalError)
    );
    assert_eq!(mine(&client).await.len(), 1);
}
