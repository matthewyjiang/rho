use super::Sandbox;
use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{ExtensionsApply, ExtensionsPrepare},
    ClientError, ErrorCode, ExtensionAction, ExtensionStatus, ExtensionsApplyParams,
    ExtensionsPrepareParams, ExtensionsPrepareResponse,
};
use std::{
    fs,
    process::{Output, Stdio},
};

const SCRIPT: &str = "extension(api='experimental-1',name='Demo',version='0.1.0',runs=['cargo'])
fail('not during review')
";

fn cli(sandbox: &Sandbox, args: &[&str]) -> Output {
    sandbox
        .rho("fixed")
        .arg("extensions")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap()
}

// Covers: an agent fetching an arbitrary source, a stale approval installing
// unseen files, or removal deleting local edits outside the entry script.
// Owner: daemon review through the socket and the CLI sharing its receipts.
#[tokio::test]
async fn review_covers_the_whole_package_and_requires_answer() {
    let sandbox = Sandbox::new();
    let workspace = sandbox.workspace.canonicalize().unwrap();
    let source = workspace.join("demo");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("extension.star"), SCRIPT).unwrap();
    let client = sandbox.start_daemon("fixed").await;
    let agent = sandbox.connect_as_agent().await;
    let request = ExtensionsPrepareParams::new(
        Some(sandbox.workspace.clone()),
        ExtensionAction::Add {
            source: "./demo".into(),
            path: None,
            git_ref: None,
        },
    );
    let code = |err| match err {
        ClientError::Rpc { error, .. } => error.error_code().unwrap(),
        other => panic!("{other}"),
    };
    assert_eq!(
        code(
            agent
                .request::<ExtensionsPrepare>(&request)
                .await
                .unwrap_err()
        ),
        ErrorCode::CapabilityRequired
    );
    let ExtensionsPrepareResponse::Review { preview } =
        client.request::<ExtensionsPrepare>(&request).await.unwrap()
    else {
        panic!("expected review")
    };
    let home = sandbox.isolated.rho_home().canonicalize().unwrap();
    let installed = home.join("extensions/demo");
    assert_eq!(preview.destination, installed);
    let apply = ExtensionsApplyParams::new(request, preview.revision);
    assert_eq!(
        code(agent.request::<ExtensionsApply>(&apply).await.unwrap_err()),
        ErrorCode::CapabilityRequired
    );
    let extra = source.join("README");
    fs::write(&extra, "later").unwrap();
    assert_eq!(
        code(client.request::<ExtensionsApply>(&apply).await.unwrap_err()),
        ErrorCode::InvalidParams
    );
    assert!(!installed.exists());
    fs::remove_file(extra).unwrap();
    let list = client.request::<ExtensionsApply>(&apply).await.unwrap();
    assert_eq!(list.entries[0].status, ExtensionStatus::Disabled);
    assert_eq!(
        list.entries[0].install.as_ref().unwrap().source,
        source.to_str().unwrap()
    );
    use std::os::unix::fs::PermissionsExt;
    for path in [&installed, &installed.join("extension.star")] {
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
    }
    let edits = installed.join("notes");
    fs::write(&edits, "mine").unwrap();
    let remove = cli(&sandbox, &["remove", "demo", "--yes"]);
    assert!(!remove.status.success());
    assert!(
        String::from_utf8_lossy(&remove.stderr).contains(installed.to_str().unwrap()),
        "{remove:?}"
    );
    assert_eq!(fs::read_to_string(edits).unwrap(), "mine");
}

// Covers: adopting hand copies, restoring obsolete grants on add or deleting
// settings alongside a managed copy. Owner: local CLI installation lifecycle.
#[test]
fn managed_copies_start_off_and_leave_settings_behind() {
    let sandbox = Sandbox::new();
    let home = sandbox.isolated.rho_home().canonicalize().unwrap();
    let config = &sandbox.isolated.config_path;
    let original = format!(
        "# keep this comment\r\n{}",
        fs::read_to_string(config).unwrap()
    );
    fs::write(config, &original).unwrap();
    let installed = home.join("extensions/demo.star");
    let alias = home.join("extensions/alias.star");
    let settings = home.join("state/extensions/user/demo/settings.toml");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(&settings, "# future settings\n").unwrap();
    fs::create_dir_all(installed.parent().unwrap()).unwrap();
    fs::write(&installed, SCRIPT).unwrap();
    fs::write(sandbox.workspace.join("demo.star"), SCRIPT).unwrap();
    let add = ["add", "./demo.star", "--yes"];
    let remove = ["remove", "demo", "--yes"];
    let enable = ["enable", "demo", "--yes"];
    assert!(!cli(&sandbox, &add).status.success());
    assert!(!cli(&sandbox, &remove).status.success());
    assert!(cli(&sandbox, &enable).status.success());
    std::os::unix::fs::symlink(&installed, &alias).unwrap();
    assert!(cli(&sandbox, &["enable", "alias", "--yes"])
        .status
        .success());
    fs::remove_file(&installed).unwrap();
    assert!(!cli(&sandbox, &add).status.success());
    assert!(!installed.exists());
    assert!(cli(&sandbox, &["disable", "alias"]).status.success());
    let added = cli(&sandbox, &add);
    assert!(added.status.success(), "{added:?}");
    assert_eq!(fs::read_to_string(&installed).unwrap(), SCRIPT);
    let status = || String::from_utf8(cli(&sandbox, &["inspect", "DEMO"]).stdout).unwrap();
    assert!(status().contains("Demo (demo) (disabled)"));
    assert!(cli(&sandbox, &enable).status.success());
    assert!(status().contains("Demo (demo) (enabled)"));
    fs::write(&installed, format!("{SCRIPT}# local edit\n")).unwrap();
    assert!(status().contains("Local copy differs from the recorded source"));
    fs::write(&installed, SCRIPT).unwrap();
    let removed = cli(&sandbox, &remove);
    assert!(removed.status.success(), "{removed:?}");
    assert!(String::from_utf8_lossy(&removed.stdout).contains(settings.to_str().unwrap()));
    assert!(!installed.exists());
    fs::write(&installed, SCRIPT).unwrap();
    assert!(status().contains("Demo (demo) (disabled)"));
    assert_eq!(fs::read_to_string(settings).unwrap(), "# future settings\n");
    assert_eq!(fs::read_to_string(config).unwrap(), original);
}

// Covers: a hand-deleted copy leaves a record that blocks adding the name
// again or makes removal check the old layout. Owner: CLI installation.
#[test]
fn readding_after_manual_deletion_uses_the_new_copy() {
    let sandbox = Sandbox::new();
    let dir = sandbox.isolated.rho_home().join("extensions");
    fs::write(sandbox.workspace.join("demo.star"), SCRIPT).unwrap();
    assert!(cli(&sandbox, &["add", "./demo.star", "--yes"])
        .status
        .success());
    fs::remove_file(dir.join("demo.star")).unwrap();
    let package = sandbox.workspace.join("demo");
    fs::create_dir(&package).unwrap();
    fs::write(package.join("extension.star"), SCRIPT).unwrap();
    // Like macOS /tmp, the parent can be a link; the package cannot.
    let parent = sandbox.workspace.join("alias");
    std::os::unix::fs::symlink(&sandbox.workspace, &parent).unwrap();
    let source = parent.join("demo");
    let added = cli(&sandbox, &["add", source.to_str().unwrap(), "--yes"]);
    assert!(added.status.success(), "{added:?}");
    assert_eq!(
        fs::read_to_string(dir.join("demo/extension.star")).unwrap(),
        SCRIPT
    );
    let removed = cli(&sandbox, &["remove", "demo", "--yes"]);
    assert!(removed.status.success(), "{removed:?}");
    assert!(!dir.join("demo").exists());
}

// Covers: applying a stale comparison can overwrite an edit, install unseen
// source or undo a later disable. Owner: daemon update and CLI grant store.
#[tokio::test]
async fn update_binds_both_copies_and_the_reviewed_approval() {
    let sandbox = Sandbox::new();
    let home = sandbox.isolated.rho_home();
    let config = &sandbox.isolated.config_path;
    let original = fs::read(config).unwrap();
    let installed = home.join("extensions/demo.star");
    let source = sandbox.workspace.join("demo.star");
    fs::write(&source, SCRIPT).unwrap();
    assert!(cli(&sandbox, &["add", "./demo.star", "--yes"])
        .status
        .success());
    let enable = ["enable", "demo", "--yes"];
    assert!(cli(&sandbox, &enable).status.success());
    let changed = SCRIPT.replace("cargo", "make");
    fs::write(&source, &changed).unwrap();
    let client = sandbox.start_daemon("fixed").await;
    let request = ExtensionsPrepareParams::new(
        /*workspace*/ None,
        ExtensionAction::Update {
            id: "user/demo".into(),
        },
    );
    let ExtensionsPrepareResponse::Review { preview } =
        client.request::<ExtensionsPrepare>(&request).await.unwrap()
    else {
        panic!("expected update review")
    };
    let update = preview.update.unwrap();
    assert!(update.enabled);
    assert_eq!(update.previous.runs, ["cargo"]);
    assert_eq!(preview.definition.runs, ["make"]);
    let apply = ExtensionsApplyParams::new(request.clone(), preview.revision);
    let edited = format!("{SCRIPT}# local edits\n");
    fs::write(&installed, &edited).unwrap();
    let checked = client.request::<ExtensionsPrepare>(&request).await.unwrap();
    assert!(matches!(
        checked,
        ExtensionsPrepareResponse::Edited { path, .. }
            if path == fs::canonicalize(&installed).unwrap()
    ));
    assert!(client.request::<ExtensionsApply>(&apply).await.is_err());
    assert_eq!(fs::read_to_string(&installed).unwrap(), edited);
    fs::write(&installed, SCRIPT).unwrap();
    fs::write(&source, format!("{changed}# branch advanced\n")).unwrap();
    assert!(client.request::<ExtensionsApply>(&apply).await.is_err());
    fs::write(&source, &changed).unwrap();
    assert!(cli(&sandbox, &["disable", "demo"]).status.success());
    assert!(client.request::<ExtensionsApply>(&apply).await.is_err());
    assert_eq!(fs::read_to_string(&installed).unwrap(), SCRIPT);
    assert!(cli(&sandbox, &enable).status.success());
    let list = client.request::<ExtensionsApply>(&apply).await.unwrap();
    assert_eq!(list.entries[0].status, ExtensionStatus::Enabled);
    assert_eq!(fs::read_to_string(&installed).unwrap(), changed);
    assert!(matches!(
        client.request::<ExtensionsPrepare>(&request).await.unwrap(),
        ExtensionsPrepareResponse::Unchanged { .. }
    ));
    assert_eq!(fs::read(config).unwrap(), original);
}

// Covers: a check-all command must not apply any updates, skip a changed
// companion file, or contact a hand-installed copy. Owner: CLI selection.
#[test]
fn check_all_only_reports_differences_and_never_installs() {
    let sandbox = Sandbox::new();
    let home = sandbox.isolated.rho_home();
    let source = sandbox.workspace.join("demo");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("extension.star"), SCRIPT).unwrap();
    fs::write(source.join("notes"), "before").unwrap();
    fs::write(sandbox.workspace.join("same.star"), SCRIPT).unwrap();
    for path in ["./demo", "./same.star"] {
        assert!(cli(&sandbox, &["add", path, "--yes"]).status.success());
    }
    fs::write(home.join("extensions/own.star"), SCRIPT).unwrap();
    fs::write(source.join("notes"), "after").unwrap();
    let checked = cli(&sandbox, &["update"]);
    assert!(checked.status.success(), "{checked:?}");
    let shown = String::from_utf8(checked.stdout).unwrap();
    assert!(
        shown.contains("rho extensions update demo") && shown.contains("Only other files changed"),
        "{shown}"
    );
    assert!(shown.contains("Up to date: Demo (same)") && !shown.contains("own.star"));
    let notes = home.join("extensions/demo/notes");
    assert_eq!(fs::read_to_string(&notes).unwrap(), "before");
    assert!(!cli(&sandbox, &["update", "own", "--yes"]).status.success());
    let alias = home.join("extensions/alias.star");
    std::os::unix::fs::symlink(home.join("extensions/demo/extension.star"), &alias).unwrap();
    assert!(cli(&sandbox, &["enable", "alias", "--yes"])
        .status
        .success());
    assert!(!cli(&sandbox, &["update", "demo", "--yes"]).status.success());
    assert_eq!(fs::read_to_string(&notes).unwrap(), "before");
    assert!(cli(&sandbox, &["disable", "alias"]).status.success());
    let updated = cli(&sandbox, &["update", "demo", "--yes"]);
    assert!(updated.status.success(), "{updated:?}");
    assert_eq!(fs::read_to_string(notes).unwrap(), "after");
    let status = cli(&sandbox, &["inspect", "demo"]);
    assert!(String::from_utf8_lossy(&status.stdout).contains("(disabled)"));
}

// Covers: a name in the wrong case turning on another script than was meant,
// where two differ only in case. Owner: CLI name lookup.
// macOS file systems hold only one of them.
#[cfg(not(target_os = "macos"))]
#[test]
fn a_name_two_extensions_share_but_for_case_turns_on_neither() {
    let sandbox = Sandbox::new();
    let dir = sandbox.isolated.rho_home().join("extensions");
    fs::create_dir_all(&dir).unwrap();
    for file in ["Demo.star", "demo.star"] {
        fs::write(dir.join(file), SCRIPT).unwrap();
    }
    let refused = cli(&sandbox, &["enable", "DEMO", "--yes"]);
    assert!(!refused.status.success());
    let error = String::from_utf8(refused.stderr).unwrap();
    for name in ["Demo", "demo"] {
        assert!(error.contains(name), "{error}");
    }
    assert!(cli(&sandbox, &["enable", "demo", "--yes"]).status.success());
}
