//! The user's global instructions, prompt templates and per-model prompts
//! read and changed through the daemon's socket (`rho/instructions/file/*`,
//! `rho/prompt_templates/*`, `rho/model_prompts/*`), as a settings screen does. The rules for the
//! files themselves are unit tested beside the daemon's `global_files`.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        InstructionsFileGet, InstructionsFileSet, Method, ModelPromptsFileDelete,
        ModelPromptsFileSet, ModelPromptsList, PromptTemplatesFileDelete, PromptTemplatesFileSet,
        PromptTemplatesList,
    },
    Client, ClientError, ErrorCode, InstructionsFileGetParams, InstructionsFileGetResponse,
    InstructionsFileSetParams, ModelPromptFile, ModelPromptMode, ModelPromptStatus,
    ModelPromptsFileDeleteParams, ModelPromptsFileSetParams, ModelPromptsListParams,
    PromptTemplate, PromptTemplateFile, PromptTemplateSource, PromptTemplateStatus,
    PromptTemplatesFileDeleteParams, PromptTemplatesFileSetParams, PromptTemplatesListParams,
    MAX_LINE_BYTES,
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

async fn instructions(client: &Client) -> InstructionsFileGetResponse {
    call::<InstructionsFileGet>(client, InstructionsFileGetParams::new())
        .await
        .unwrap()
}

// Covers: the daemon serves the instructions of its user's home; of two
// clients saving over the same revision one wins and the other gets a
// conflict; an agent's connection may read them and not write them; and
// text that is not UTF-8 is an error the client can tell apart.
// Owner: daemon global instructions protocol.
#[tokio::test]
async fn one_of_two_clients_saving_the_same_instructions_wins() {
    let sandbox = Sandbox::new();
    let path = sandbox.isolated.home.join(".rho").join("AGENTS.md");
    let client = sandbox.start_daemon("fixed").await;
    let other = sandbox.connect().await;
    let agent = sandbox.connect_as_agent().await;

    let absent = instructions(&agent).await;
    assert_eq!((&absent.path, &absent.text), (&path, &None));
    let set = |text: Option<&str>| {
        InstructionsFileSetParams::new(absent.revision.clone(), text.map(str::to_owned))
    };
    assert_eq!(
        call::<InstructionsFileSet>(&agent, set(Some("agent"))).await,
        Err(ErrorCode::CapabilityRequired)
    );
    let (one, two) = tokio::join!(
        call::<InstructionsFileSet>(&client, set(Some("one\r\n"))),
        call::<InstructionsFileSet>(&other, set(Some("two\n"))),
    );
    let (saved, text) = match (one, two) {
        (Ok(saved), Err(ErrorCode::ConfigConflict)) => (saved, "one\r\n"),
        (Err(ErrorCode::ConfigConflict), Ok(saved)) => (saved, "two\n"),
        both => panic!("one save wins and the other conflicts: {both:?}"),
    };
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    assert_eq!(instructions(&client).await.revision, saved.revision);

    let cleared = InstructionsFileSetParams::new(saved.revision, None);
    assert_eq!(
        call::<InstructionsFileSet>(&client, cleared)
            .await
            .map(|cleared| cleared.revision),
        Ok(absent.revision.clone())
    );
    assert!(!path.exists());

    std::fs::write(&path, b"caf\xe9").unwrap();
    assert_eq!(
        call::<InstructionsFileGet>(&client, InstructionsFileGetParams::new()).await,
        Err(ErrorCode::ConfigInvalid)
    );
}

// Covers: a client adds, renames and deletes a template it lists, each at
// the revision the last answer gave; a hand edit since makes the change a
// conflict; an agent's connection may list and not change; and a list too
// large for one message is refused without ending the connection.
// Owner: daemon prompt templates protocol.
#[tokio::test]
async fn a_client_manages_the_global_prompt_templates() {
    let sandbox = Sandbox::new();
    let folder = sandbox.isolated.home.join(".rho").join("prompts");
    let client = sandbox.start_daemon("fixed").await;
    let agent = sandbox.connect_as_agent().await;
    let list = || PromptTemplatesListParams::new(Some(sandbox.workspace.clone()));
    let set = |replaces, name: &str, text: &str| {
        PromptTemplatesFileSetParams::new(replaces, name.to_owned(), text.to_owned())
    };

    let added = call::<PromptTemplatesFileSet>(&client, set(None, "review", "Review this.\n"))
        .await
        .unwrap();
    let read = PromptTemplateFile::new(added.file, added.revision);
    assert_eq!(
        (
            call::<PromptTemplatesFileSet>(&agent, set(Some(read.clone()), "review", "x")).await,
            call::<PromptTemplatesFileDelete>(
                &agent,
                PromptTemplatesFileDeleteParams::new(read.file.clone(), read.revision.clone())
            )
            .await,
        ),
        (
            Err(ErrorCode::CapabilityRequired),
            Err(ErrorCode::CapabilityRequired)
        )
    );
    let renamed =
        call::<PromptTemplatesFileSet>(&client, set(Some(read), "check", "Check this.\n"))
            .await
            .unwrap();
    let listed = call::<PromptTemplatesList>(&agent, list()).await.unwrap();
    assert_eq!(
        (listed.directory, listed.templates),
        (
            folder.clone(),
            vec![PromptTemplate::new(
                "check".to_owned(),
                Some("Check this.\n".to_owned()),
                PromptTemplateSource::File {
                    file: "check.md".to_owned(),
                    path: folder.join("check.md"),
                    revision: renamed.revision.clone(),
                },
                PromptTemplateStatus::Used,
            )]
        )
    );

    let delete =
        || PromptTemplatesFileDeleteParams::new(renamed.file.clone(), renamed.revision.clone());
    std::fs::write(folder.join("check.md"), "By hand.\n").unwrap();
    assert_eq!(
        call::<PromptTemplatesFileDelete>(&client, delete()).await,
        Err(ErrorCode::ConfigConflict)
    );
    std::fs::write(folder.join("check.md"), "Check this.\n").unwrap();
    call::<PromptTemplatesFileDelete>(&client, delete())
        .await
        .unwrap();
    assert!(!folder.join("check.md").exists());

    std::fs::write(folder.join("large.md"), "x".repeat(MAX_LINE_BYTES)).unwrap();
    assert_eq!(
        call::<PromptTemplatesList>(&client, list()).await,
        Err(ErrorCode::InternalError)
    );
    assert_eq!(instructions(&client).await.text, None);
}

// Covers: of two clients editing a per-model prompt at one revision one wins
// and the other gets a conflict; an agent's connection may list and not
// change; and a client repairs a broken file it lists, then deletes it.
// Owner: daemon model prompts protocol.
#[tokio::test]
async fn a_client_manages_the_per_model_prompts() {
    let sandbox = Sandbox::new();
    let folder = sandbox.isolated.home.join(".rho").join("model-prompts");
    let client = sandbox.start_daemon("fixed").await;
    let other = sandbox.connect().await;
    let agent = sandbox.connect_as_agent().await;
    let set = |replaces, text: &str| {
        ModelPromptsFileSetParams::new(
            replaces,
            "xai".to_owned(),
            "grok-4.6".to_owned(),
            ModelPromptMode::Append,
            text.to_owned(),
        )
    };

    std::fs::create_dir_all(&folder).unwrap();
    let broken = "---\nprovider: xai\nmodel: grok-4.6\nmode: bad\n---\nbody\n";
    std::fs::write(folder.join("mine.md"), broken).unwrap();
    let listed = call::<ModelPromptsList>(&agent, ModelPromptsListParams::new())
        .await
        .unwrap();
    assert_eq!(listed.directory, folder);
    let [prompt] = &listed.prompts[..] else {
        panic!("one prompt: {listed:?}");
    };
    assert!(matches!(prompt.status, ModelPromptStatus::Invalid { .. }));
    let read = ModelPromptFile::new(prompt.file.clone(), prompt.revision.clone());
    let delete =
        |read: ModelPromptFile| ModelPromptsFileDeleteParams::new(read.file, read.revision);
    assert_eq!(
        (
            call::<ModelPromptsFileSet>(&agent, set(Some(read.clone()), "x")).await,
            call::<ModelPromptsFileDelete>(&agent, delete(read.clone())).await,
        ),
        (
            Err(ErrorCode::CapabilityRequired),
            Err(ErrorCode::CapabilityRequired)
        )
    );

    let (one, two) = tokio::join!(
        call::<ModelPromptsFileSet>(&client, set(Some(read.clone()), "one")),
        call::<ModelPromptsFileSet>(&other, set(Some(read.clone()), "two")),
    );
    let (saved, text) = match (one, two) {
        (Ok(saved), Err(ErrorCode::ConfigConflict)) => (saved, "one"),
        (Err(ErrorCode::ConfigConflict), Ok(saved)) => (saved, "two"),
        both => panic!("one save wins and the other conflicts: {both:?}"),
    };
    let listed = call::<ModelPromptsList>(&client, ModelPromptsListParams::new())
        .await
        .unwrap();
    assert_eq!(
        (&listed.prompts[0].text, &listed.prompts[0].status),
        (&Some(text.to_owned()), &ModelPromptStatus::Used)
    );

    let saved = ModelPromptFile::new(saved.file, saved.revision);
    call::<ModelPromptsFileDelete>(&client, delete(saved))
        .await
        .unwrap();
    assert!(!folder.join("mine.md").exists());
}
