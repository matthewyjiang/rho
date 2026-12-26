//! The user's and a project's hooks files read and edited one hook at a
//! time through the daemon's socket (`rho/hooks/config/*`), as a settings
//! screen's hook dialogs do.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{HooksConfigGet, HooksConfigSet, HooksFileGet, HooksList},
    Client, ClientError, ConfigRevision, ErrorCode, HookConfigChange, HookConfigEntry,
    HooksConfigGetParams, HooksConfigGetResponse, HooksConfigScope, HooksConfigSetParams,
    HooksFileGetParams, HooksListParams,
};
use serde_json::{json, Value};

use super::sessions::{plain_canonical, Sandbox};

/// A hook running `program` after each tool call, without its id.
fn hook(program: &str) -> Value {
    json!({"on": "after_tool_use", "command": [program], "timeout": "1s"})
}

async fn get(client: &Client, scope: &HooksConfigScope) -> HooksConfigGetResponse {
    client
        .request::<HooksConfigGet>(&HooksConfigGetParams::new(scope.clone()))
        .await
        .unwrap()
}

/// Applies `changes` against `revision`: the new revision, or the code of
/// the error that refused them.
async fn set(
    client: &Client,
    scope: &HooksConfigScope,
    revision: &ConfigRevision,
    changes: Vec<HookConfigChange>,
) -> Result<ConfigRevision, ErrorCode> {
    client
        .request::<HooksConfigSet>(&HooksConfigSetParams::new(
            scope.clone(),
            revision.clone(),
            changes,
        ))
        .await
        .map(|response| response.revision)
        .map_err(|error| match error {
            ClientError::Rpc { error, .. } => error.error_code().unwrap(),
            error => panic!("set failed outside the protocol: {error}"),
        })
}

fn put(id: &str, program: &str) -> HookConfigChange {
    HookConfigChange::Put {
        id: id.to_owned(),
        value: hook(program),
    }
}

// Covers: a client adds a hook to the user's file and to a project's, which
// it creates with the project's `.rho` directory, and reads each back by id
// at the revision `rho/hooks/file/get` gives the same file. A write is
// refused, and nothing is written, at a stale revision, with a project hook
// that names its program bare, to a project whose hooks file is the user's
// (the home outside a repository), and from an agent's connection, since a
// hook runs a command.
// Owner: daemon hooks config protocol.
#[tokio::test]
async fn a_client_edits_the_user_and_project_hooks_files_one_hook_at_a_time() {
    let sandbox = Sandbox::new();
    std::fs::write(sandbox.workspace.join("fmt"), "#!/bin/sh\n").unwrap();
    let client = sandbox.start_daemon("fixed").await;
    let user = HooksConfigScope::User;
    let project = HooksConfigScope::Project {
        workspace: sandbox.workspace.clone(),
    };

    let mut absent = Vec::new();
    let mut written = Vec::new();
    for (scope, program) in [(&user, "logger"), (&project, "./fmt")] {
        let before = get(&client, scope).await;
        let revision = set(&client, scope, &before.revision, vec![put("log", program)]).await;
        let after = get(&client, scope).await;
        assert_eq!(revision, Ok(after.revision.clone()), "{scope:?}");
        written.push((before.hooks, after.path, after.hooks));
        absent.push(before.revision);
    }
    let user_file = client
        .request::<HooksFileGet>(&HooksFileGetParams::new())
        .await
        .unwrap();
    let log = |program| vec![HookConfigEntry::new("log".to_owned(), hook(program))];
    assert_eq!(
        written,
        vec![
            (
                Vec::new(),
                plain_canonical(&sandbox.isolated.rho_home()).join("hooks.toml"),
                log("logger"),
            ),
            (
                Vec::new(),
                plain_canonical(&sandbox.workspace)
                    .join(".rho")
                    .join("hooks.toml"),
                log("./fmt"),
            ),
        ]
    );
    let (user_now, project_now) = (get(&client, &user).await, get(&client, &project).await);
    assert_eq!(user_file.revision, user_now.revision);

    let agent = sandbox.connect_as_agent().await;
    let stale = &absent[0];
    // The sandbox's home holds the Rho home and no repository, so its
    // project's `.rho/hooks.toml` is the user's file.
    let home = HooksConfigScope::Project {
        workspace: plain_canonical(&sandbox.isolated.home),
    };
    let refused = [
        set(&client, &user, stale, vec![put("other", "logger")]).await,
        set(
            &client,
            &project,
            &project_now.revision,
            vec![put("bare", "fmt")],
        )
        .await,
        set(
            &client,
            &home,
            &user_now.revision,
            vec![put("other", "logger")],
        )
        .await,
        set(
            &agent,
            &user,
            &user_now.revision,
            vec![put("other", "logger")],
        )
        .await,
    ];
    assert_eq!(
        refused,
        [
            Err(ErrorCode::ConfigConflict),
            Err(ErrorCode::InvalidParams),
            Err(ErrorCode::InvalidParams),
            Err(ErrorCode::CapabilityRequired),
        ]
    );
    assert_eq!(
        (get(&client, &user).await, get(&client, &project).await),
        (user_now, project_now)
    );
}

// Covers: of two wrong hooks, a save that leaves the one it writes wrong is
// refused, one that fixes it lands, and `rho/hooks/list` then names the other.
// Owner: daemon hooks config protocol.
#[tokio::test]
async fn a_client_fixes_one_wrong_hook_of_two_and_is_told_of_the_other() {
    let sandbox = Sandbox::new();
    let wrong = |id: &str| format!("[[hook]]\nid = \"{id}\"\non = \"nope\"\n");
    std::fs::write(
        sandbox.isolated.rho_home().join("hooks.toml"),
        format!("version = 1\n{}{}", wrong("a"), wrong("b")),
    )
    .unwrap();
    let client = sandbox.start_daemon("fixed").await;
    let user = HooksConfigScope::User;

    let read = get(&client, &user).await;
    let as_wrong = HookConfigChange::Put {
        id: "a".to_owned(),
        value: json!({"on": "nope"}),
    };
    let refused = set(&client, &user, &read.revision, vec![as_wrong]).await;
    assert_eq!(refused, Err(ErrorCode::InvalidParams));
    let saved = set(&client, &user, &read.revision, vec![put("a", "logger")]).await;
    assert_eq!(saved, Ok(get(&client, &user).await.revision));

    let listed = client
        .request::<HooksList>(&HooksListParams::default())
        .await
        .unwrap();
    let still_wrong: Vec<_> = listed.files[0]
        .missing
        .iter()
        .map(|missing| missing.hook.as_deref())
        .collect();
    assert_eq!(still_wrong, [Some("b")]);
}
