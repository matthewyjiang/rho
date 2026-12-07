//! The agents a session would load, and changing them, through the daemon
//! (`rho/agents/*`), through the real binary and its socket, as rho-ui's
//! Settings → Agents page does: what is listed for a trusting and an
//! untrusted client, a plugin agent's and the advisor's model override
//! saved to `config.toml` and refused where `/agents` offers none, and the
//! user's own agent file replaced and deleted only at the revision read,
//! with every loaded session told.

use std::path::Path;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        AgentsFileDelete, AgentsFileGet, AgentsFileSet, AgentsList, AgentsModelSet, ConfigGet,
        SessionAttach,
    },
    AgentAccess, AgentInfo, AgentOrigin, AgentsFileDeleteParams, AgentsFileGetParams,
    AgentsFileGetResponse, AgentsFileSetParams, AgentsListParams, AgentsListResponse,
    AgentsModelSetParams, Client, ClientEnvironment, ClientError, ConfigGetParams, ConfigNamespace,
    ConfigRevision, DaemonNotification, ErrorCode, ModelSelection, ReasoningLevel,
    SessionAttachParams, SessionEvent, SessionSetup, SettingKey,
};

use super::sessions::{Sandbox, DEADLINE};

const SCHEMA: &str = "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json";

fn agent(description: &str) -> String {
    format!("---\ndescription: {description}\n---\n\nDo the task.\n")
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A user plugin `kit` that ships the Rho agent `review`.
fn write_plugin(home: &Path) {
    let root = home.join(".agents/plugins/kit");
    write(
        &root.join("plugin.json"),
        &format!(r#"{{"$schema":"{SCHEMA}","name":"kit","version":"1.0.0"}}"#),
    );
    write(
        &root.join("io.github.matthewyjiang.rho/agents/review.md"),
        &agent("Reviews diffs"),
    );
}

fn trusting(sandbox: &Sandbox) -> ClientEnvironment {
    // Collected in order, so the trust a later pair grants wins.
    let mut pairs = sandbox.isolated.command_env();
    pairs.push(("RHO_TRUST_PROJECT_AGENTS".to_owned(), "1".to_owned()));
    pairs.into_iter().collect()
}

/// The code of the protocol error `result` failed with.
fn code<T: std::fmt::Debug>(result: Result<T, ClientError>) -> ErrorCode {
    match result.unwrap_err() {
        ClientError::Rpc { error, .. } => error.error_code().unwrap(),
        error => panic!("failed outside the protocol: {error}"),
    }
}

async fn list(
    client: &Client,
    sandbox: &Sandbox,
    environment: ClientEnvironment,
) -> AgentsListResponse {
    client
        .request::<AgentsList>(&AgentsListParams::new(
            Some(sandbox.workspace.clone()),
            environment,
        ))
        .await
        .unwrap()
}

/// What a row of the agents page shows to tell agents apart.
fn row(agent: &AgentInfo) -> (&str, AgentOrigin, AgentAccess, Option<&str>) {
    (
        agent.id.as_str(),
        agent.origin,
        agent.access,
        agent.plugin.as_deref(),
    )
}

async fn set_model(
    client: &Client,
    id: &str,
    model: Option<ModelSelection>,
    reasoning: Option<ReasoningLevel>,
) -> Result<AgentInfo, ClientError> {
    client
        .request::<AgentsModelSet>(&AgentsModelSetParams::new(
            id.to_owned(),
            model,
            reasoning,
            None,
            ClientEnvironment::default(),
        ))
        .await
        .map(|response| response.agent)
}

fn xai(model: &str) -> ModelSelection {
    ModelSelection::Rho {
        provider: "xai".into(),
        model: model.into(),
    }
}

// Covers: a client lists every agent a session in the workspace loads,
// highest precedence first, the project's only for a client that trusts
// it, a plugin agent with its plugin, and a broken file among the skipped;
// sets a plugin agent's model override, which lands in `config.toml` and
// the agent's row, then clears it; sets the advisor's, which every client
// reading the settings is told of; and is refused an override `/agents`
// offers none of: a Claude CLI model for a plugin agent, clearing the
// advisor, any override for the user's own file, and an unknown id.
// Owner: daemon agents protocol.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_lists_agents_and_sets_model_overrides() {
    let sandbox = Sandbox::new();
    let home = &sandbox.isolated.home;
    write(&home.join(".rho/agents/mine.md"), &agent("Mine"));
    write(
        &home.join(".rho/agents/bad.md"),
        "---\n---\nno description\n",
    );
    write(
        &sandbox.workspace.join(".agents/agents/proj.md"),
        &agent("Project"),
    );
    write_plugin(home);
    let _starter = sandbox.start_daemon("fixed").await;
    let (client, mut notifications) = sandbox.connect_following().await;

    let untrusted = list(&client, &sandbox, sandbox.client_environment()).await;
    let trusted = list(&client, &sandbox, trusting(&sandbox)).await;
    let rows = |listed: &AgentsListResponse| {
        listed
            .agents
            .iter()
            .filter(|agent| {
                ["proj", "mine", "review", "reviewer", "advisor"].contains(&agent.id.as_str())
            })
            .map(|agent| row(agent))
            .map(|(id, origin, access, plugin)| {
                (id.to_owned(), origin, access, plugin.map(str::to_owned))
            })
            .collect::<Vec<_>>()
    };
    let user_rows = vec![
        (
            "mine".to_owned(),
            AgentOrigin::RhoHome,
            AgentAccess::Editable,
            None,
        ),
        (
            "review".to_owned(),
            AgentOrigin::UserPlugin,
            AgentAccess::ModelOnly,
            Some("kit".to_owned()),
        ),
        (
            "reviewer".to_owned(),
            AgentOrigin::BuiltIn,
            AgentAccess::ReadOnly,
            None,
        ),
        (
            "advisor".to_owned(),
            AgentOrigin::Internal,
            AgentAccess::Internal,
            None,
        ),
    ];
    assert_eq!(rows(&untrusted), user_rows);
    let mut project_rows = vec![(
        "proj".to_owned(),
        AgentOrigin::Project,
        AgentAccess::Editable,
        None,
    )];
    project_rows.extend(user_rows);
    assert_eq!(rows(&trusted), project_rows);
    let skipped: Vec<_> = trusted
        .skipped
        .iter()
        .map(|file| file.path.file_name().unwrap().to_owned())
        .collect();
    assert_eq!(skipped, ["bad.md"]);

    let review = set_model(&client, "review", Some(xai("grok-review")), None)
        .await
        .unwrap();
    assert_eq!(
        review
            .model_override
            .map(|chosen| (chosen.model, chosen.problem)),
        Some((xai("grok-review"), None))
    );
    let config = std::fs::read_to_string(&sandbox.isolated.config_path).unwrap();
    assert!(
        config.contains("[internal_agents.review]") && config.contains("grok-review"),
        "{config}"
    );

    client
        .request::<ConfigGet>(&ConfigGetParams {
            namespace: ConfigNamespace::Agent,
        })
        .await
        .unwrap();
    let advisor = set_model(
        &client,
        "advisor",
        Some(xai("grok-advisor")),
        Some(ReasoningLevel::High),
    )
    .await
    .unwrap();
    assert_eq!(
        advisor.model_override.map(|chosen| chosen.model),
        Some(xai("grok-advisor"))
    );
    let changed = loop {
        let notification = tokio::time::timeout(DEADLINE, notifications.recv())
            .await
            .expect("the daemon tells the settings reader")
            .expect("the connection stays open");
        if let DaemonNotification::ConfigChanged(params) = notification {
            break params;
        }
    };
    assert!(changed
        .values
        .contains_key(&SettingKey::new("internal_agents.advisor")));

    let refused = [
        code(
            set_model(
                &client,
                "review",
                Some(ModelSelection::ClaudeCli { model: None }),
                None,
            )
            .await,
        ),
        code(set_model(&client, "advisor", None, None).await),
        code(set_model(&client, "mine", Some(xai("grok-mine")), None).await),
        code(set_model(&client, "nobody", Some(xai("grok-mine")), None).await),
    ];
    assert_eq!(
        refused,
        [
            ErrorCode::InvalidParams,
            ErrorCode::InvalidParams,
            ErrorCode::AgentNotEditable,
            ErrorCode::AgentNotFound,
        ]
    );

    let cleared = set_model(&client, "review", None, None).await.unwrap();
    assert_eq!(cleared.model_override, None);
    let config = std::fs::read_to_string(&sandbox.isolated.config_path).unwrap();
    assert!(!config.contains("[internal_agents.review]"), "{config}");
}

async fn get(
    client: &Client,
    id: &str,
    environment: ClientEnvironment,
) -> Result<AgentsFileGetResponse, ClientError> {
    client
        .request::<AgentsFileGet>(&AgentsFileGetParams::new(id.to_owned(), None, environment))
        .await
}

async fn put(
    client: &Client,
    sandbox: &Sandbox,
    id: &str,
    text: String,
    revision: &ConfigRevision,
    environment: ClientEnvironment,
) -> Result<ConfigRevision, ClientError> {
    client
        .request::<AgentsFileSet>(&AgentsFileSetParams::new(
            id.to_owned(),
            text,
            revision.clone(),
            Some(sandbox.workspace.clone()),
            environment,
        ))
        .await
        .map(|response| response.revision)
}

async fn delete(
    client: &Client,
    id: &str,
    revision: Option<&ConfigRevision>,
    environment: ClientEnvironment,
) -> Result<Option<AgentOrigin>, ClientError> {
    client
        .request::<AgentsFileDelete>(&AgentsFileDeleteParams::new(
            id.to_owned(),
            revision.cloned(),
            None,
            environment,
        ))
        .await
        .map(|response| response.revealed)
}

// Covers: a client reads an agent file with its revision, a built-in as
// the text rho embeds; replaces one of the user's files only at the
// revision it read, only with text that defines the same agent and passes
// the editor's checks, and reads back exactly what it wrote; is refused a
// built-in, an internal agent's file, and a project file it does not trust;
// deletes a file only at its revision, the shared file it shadowed then
// applying, which stays read-only without a workspace even for a client
// trusting projects; and a loaded session is told of the change.
// Owner: daemon agents protocol.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_edits_and_deletes_its_own_agent_files() {
    let sandbox = Sandbox::new();
    let home = &sandbox.isolated.home;
    let mine = home.join(".rho/agents/mine.md");
    write(&mine, &agent("Mine"));
    write(
        &home.join(".rho/agents/shared.md"),
        &agent("Mine, over the shared one"),
    );
    write(&home.join(".agents/agents/shared.md"), &agent("Shared"));
    write(
        &sandbox.workspace.join(".agents/agents/proj.md"),
        &agent("Project"),
    );
    let client = sandbox.start_daemon("fixed").await;
    let session = sandbox.new_session(&client).await;
    let (follower, mut events) = sandbox.connect_following().await;
    follower
        .request::<SessionAttach>(&SessionAttachParams {
            session: session.clone(),
            after: None,
            environment: sandbox.client_environment(),
            setup: SessionSetup::default(),
        })
        .await
        .unwrap();

    let read = get(&client, "mine", ClientEnvironment::default())
        .await
        .unwrap();
    assert_eq!(read.text, agent("Mine"));
    let edited = agent("Mine, edited");
    let written = put(
        &client,
        &sandbox,
        "mine",
        edited.clone(),
        &read.revision,
        ClientEnvironment::default(),
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), edited);
    assert_eq!(
        get(&client, "mine", ClientEnvironment::default())
            .await
            .unwrap()
            .revision,
        written
    );
    // The session's runtime takes the change behind its turn, so the
    // notice may come after this request's answer.
    loop {
        let notification = tokio::time::timeout(DEADLINE, events.recv())
            .await
            .expect("the session is told of the agent change")
            .expect("the connection stays open");
        if let DaemonNotification::SessionEvent(params) = notification {
            if matches!(&params.event, SessionEvent::Notice { text } if text == "agent catalog updated for future delegated calls")
            {
                break;
            }
        }
    }

    let builtin = get(&client, "reviewer", ClientEnvironment::default())
        .await
        .unwrap();
    assert_eq!((builtin.path, builtin.text.is_empty()), (None, false));
    let refused = [
        code(
            put(
                &client,
                &sandbox,
                "mine",
                agent("Stale"),
                &read.revision,
                ClientEnvironment::default(),
            )
            .await,
        ),
        code(
            put(
                &client,
                &sandbox,
                "mine",
                "---\nid: other\ndescription: d\n---\n".into(),
                &written,
                ClientEnvironment::default(),
            )
            .await,
        ),
        code(
            put(
                &client,
                &sandbox,
                "mine",
                "---\ndescription: \"\"\n---\n".into(),
                &written,
                ClientEnvironment::default(),
            )
            .await,
        ),
        code(
            put(
                &client,
                &sandbox,
                "reviewer",
                agent("Mine now"),
                &builtin.revision,
                ClientEnvironment::default(),
            )
            .await,
        ),
        code(get(&client, "advisor", ClientEnvironment::default()).await),
        code(
            put(
                &client,
                &sandbox,
                "proj",
                agent("Untrusted"),
                &written,
                sandbox.client_environment(),
            )
            .await,
        ),
    ];
    assert_eq!(
        refused,
        [
            ErrorCode::ConfigConflict,
            ErrorCode::AgentInvalid,
            ErrorCode::AgentInvalid,
            ErrorCode::AgentNotEditable,
            ErrorCode::AgentNotEditable,
            ErrorCode::AgentNotFound,
        ]
    );
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), edited);

    assert_eq!(
        code(
            delete(
                &client,
                "mine",
                Some(&read.revision),
                ClientEnvironment::default()
            )
            .await
        ),
        ErrorCode::ConfigConflict
    );
    assert_eq!(
        delete(
            &client,
            "mine",
            Some(&written),
            ClientEnvironment::default()
        )
        .await
        .unwrap(),
        None
    );
    assert!(!mine.exists());
    // Without a workspace the home stands in, whose `.agents/agents` stays
    // the user's shared directory even for a client trusting projects.
    assert_eq!(
        delete(&client, "shared", None, trusting(&sandbox))
            .await
            .unwrap(),
        Some(AgentOrigin::AgentsHome)
    );
    assert_eq!(
        code(delete(&client, "shared", None, trusting(&sandbox)).await),
        ErrorCode::AgentNotEditable
    );
    assert!(home.join(".agents/agents/shared.md").exists());
}
