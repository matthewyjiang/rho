use std::path::Path;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;

fn write(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

fn user_hooks(ids: &[&str]) -> String {
    let mut contents = String::from("version = 1\n");
    for id in ids {
        contents.push_str(&format!(
            "\n[[hook]]\nid = \"{id}\"\non = \"after_tool_use\"\ncommand = [\"logger\"]\ntimeout = \"1s\"\n"
        ));
    }
    contents
}

// Covers: with no user or project hooks file, discovery succeeds with an empty
// catalog and no untrusted-project notice.
// Owner: host hook discovery.
#[test]
fn missing_hooks_files_yield_an_empty_catalog() {
    let home = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();

    let catalog = HookCatalog::discover(
        Some(home.path()),
        Some(project.path()),
        ProjectTrust::Untrusted,
    );

    assert!(catalog.is_empty());
    assert!(catalog.files().is_empty());
    assert_eq!(catalog.skipped_untrusted(), None);
}

// Covers: project commands must be inspectable before they become executable.
// Owner: host hook discovery.
#[test]
fn an_untrusted_project_file_is_inactive_but_inspectable() {
    let home = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    write(&home.path().join("hooks.toml"), &user_hooks(&["log"]));
    write(
        &project.path().join(".rho/hooks.toml"),
        "version = 1\n\n[[hook]]\nid = \"p\"\non = \"after_tool_use\"\ncommand = [\"./x\"]\ntimeout = \"1s\"\n",
    );
    write(&project.path().join("x"), "#!/bin/sh\n");

    let catalog = HookCatalog::discover(
        Some(home.path()),
        Some(project.path()),
        ProjectTrust::Untrusted,
    );

    assert_eq!(catalog.len(), 1);
    assert_eq!(
        catalog
            .spawn_contract()
            .into_iter()
            .map(|(state, contract)| (contract.id, state))
            .collect::<Vec<_>>(),
        vec![
            ("user:log".into(), HookState::Runs),
            ("project:p".into(), HookState::Untrusted)
        ]
    );
    assert_eq!(
        catalog
            .skipped_untrusted()
            .map(|skipped| skipped.path.clone()),
        Some(project.path().join(".rho/hooks.toml"))
    );
}

#[test]
fn a_trusted_project_file_loads_after_user_hooks() {
    let home = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    write(&home.path().join("hooks.toml"), &user_hooks(&["first"]));
    write(&project.path().join(".rho/hooks/run"), "#!/bin/sh\n");
    write(
        &project.path().join(".rho/hooks.toml"),
        "version = 1\n\n[[hook]]\nid = \"second\"\non = \"after_tool_use\"\ncommand = [\"./.rho/hooks/run\"]\ntimeout = \"1s\"\n",
    );

    let catalog = HookCatalog::discover(
        Some(home.path()),
        Some(project.path()),
        ProjectTrust::Trusted,
    );

    assert_eq!(
        catalog
            .hooks()
            .iter()
            .map(HookDefinition::qualified_id)
            .collect::<Vec<_>>(),
        vec!["user:first", "project:second"]
    );
}

#[test]
fn a_project_may_reuse_a_user_hook_id_without_collision() {
    let home = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    write(&home.path().join("hooks.toml"), &user_hooks(&["shared"]));
    write(&project.path().join(".rho/hooks/run"), "#!/bin/sh\n");
    write(
        &project.path().join(".rho/hooks.toml"),
        "version = 1\n\n[[hook]]\nid = \"shared\"\non = \"after_tool_use\"\ncommand = [\"./.rho/hooks/run\"]\ntimeout = \"1s\"\n",
    );

    let catalog = HookCatalog::discover(
        Some(home.path()),
        Some(project.path()),
        ProjectTrust::Trusted,
    );

    assert_eq!(
        catalog
            .hooks()
            .iter()
            .map(HookDefinition::qualified_id)
            .collect::<Vec<_>>(),
        vec!["user:shared", "project:shared"]
    );
}

// Covers: a file that cannot be read costs only its own hooks: a trusted
// project's never the user's, nor the other way round, and it says that a
// blocking hook may be missing.
// Owner: host hook discovery.
#[test]
fn a_broken_file_costs_only_its_own_hooks() {
    const BROKEN: &str = "version = 9\n";
    let right = user_hooks(&["log"]);
    // The project's programs are named by path.
    let project_right = right.replace("\"logger\"", "\"./x\"");
    for (user, project, runs) in [
        (right.as_str(), BROKEN, "user:log"),
        (BROKEN, project_right.as_str(), "project:log"),
    ] {
        let home = TempDir::new().unwrap();
        let root = TempDir::new().unwrap();
        write(&home.path().join("hooks.toml"), user);
        write(&root.path().join(".rho/hooks.toml"), project);
        write(&root.path().join("x"), "#!/bin/sh\n");

        let catalog =
            HookCatalog::discover(Some(home.path()), Some(root.path()), ProjectTrust::Trusted);

        let ids: Vec<_> = catalog
            .hooks()
            .iter()
            .map(HookDefinition::qualified_id)
            .collect();
        assert_eq!(
            (ids, catalog.may_miss_a_block().is_some()),
            (vec![runs.to_owned()], true)
        );
    }
}

#[test]
fn matching_preserves_configured_order_and_applies_the_tool_matcher() {
    let home = TempDir::new().unwrap();
    write(
        &home.path().join("hooks.toml"),
        r#"
version = 1

[[hook]]
id = "first"
on = "before_tool_use"
tools = ["bash"]
command = ["a"]
timeout = "1s"

[[hook]]
id = "second"
on = "before_tool_use"
command = ["b"]
timeout = "1s"

[[hook]]
id = "third"
on = "before_tool_use"
tools = ["read_file"]
command = ["c"]
timeout = "1s"

[[hook]]
id = "post"
on = "after_tool_use"
command = ["d"]
timeout = "1s"
"#,
    );
    let catalog = HookCatalog::discover(Some(home.path()), None, ProjectTrust::Untrusted);

    let matched: Vec<_> = catalog
        .matching(rho_sdk::hooks::HookEventKind::BeforeToolUse, Some("bash"))
        .into_iter()
        .map(HookDefinition::qualified_id)
        .collect();

    assert_eq!(matched, vec!["user:first", "user:second"]);
}

// Covers: a hook its file turns off (`enabled = false`) never runs, so it
// needs no gate either, yet it is listed as off and validated like any
// other, so turning it back on cannot surface a new error.
// Owner: host hook discovery.
#[test]
fn a_hook_its_file_turns_off_does_not_run_but_is_still_validated() {
    const GUARD_OFF: &str = "[[hook]]\nid = \"guard\"\non = \"before_tool_use\"\ncommand = [\"guard\"]\ntimeout = \"1s\"\nenabled = false\n";
    const LOG: &str = "[[hook]]\nid = \"log\"\non = \"after_tool_use\"\ncommand = [\"logger\"]\ntimeout = \"1s\"\nenabled = true\n";
    let home = TempDir::new().unwrap();
    let discover = |hooks: &[&str]| {
        write(
            &home.path().join("hooks.toml"),
            &format!("version = 1\n\n{}", hooks.join("\n")),
        );
        HookCatalog::discover(Some(home.path()), None, ProjectTrust::Untrusted)
    };

    let catalog = discover(&[GUARD_OFF, LOG]);
    let invalid = discover(&[GUARD_OFF.replace("\"1s\"", "\"0s\"").as_str()]);
    let [invalid] = invalid.problems() else {
        panic!("one wrong entry: {:?}", invalid.problems());
    };

    assert_eq!(
        (
            catalog
                .matching(rho_sdk::hooks::HookEventKind::BeforeToolUse, Some("bash"))
                .into_iter()
                .map(HookDefinition::qualified_id)
                .collect::<Vec<_>>(),
            catalog.has_blocking_hooks(),
            catalog
                .spawn_contract()
                .into_iter()
                .map(|(state, contract)| (contract.id, state))
                .collect::<Vec<_>>(),
            discover(&[GUARD_OFF]).is_empty(),
            (invalid.hook_id.as_deref(), invalid.field.as_deref()),
        ),
        (
            Vec::<String>::new(),
            false,
            vec![
                ("user:log".to_owned(), HookState::Runs),
                ("user:guard".to_owned(), HookState::Off),
            ],
            true,
            (Some("guard"), Some("timeout")),
        )
    );
}

#[test]
fn the_spawn_contract_shows_everything_that_decides_what_runs() {
    let project = TempDir::new().unwrap();
    write(&project.path().join(".rho/hooks/fmt"), "#!/bin/sh\n");
    write(
        &project.path().join(".rho/hooks.toml"),
        "version = 1\n\n[[hook]]\nid = \"fmt\"\non = \"after_tool_use\"\ntools = [\"str_replace\"]\ncommand = [\"./.rho/hooks/fmt\", \"--all\"]\ntimeout = \"5s\"\nenv = [\"MY_TOKEN\"]\n",
    );
    let catalog = HookCatalog::discover(None, Some(project.path()), ProjectTrust::Trusted);

    let contract = catalog.spawn_contract();
    let entry = &contract[0].1;

    assert_eq!(entry.id, "project:fmt");
    assert_eq!(entry.event.wire_name(), "after_tool_use");
    assert_eq!(entry.tools.describe(), "str_replace");
    assert_eq!(
        entry.command,
        vec![
            rho_other_agents::paths::display(&project.path().join(".rho/hooks/fmt")),
            "--all".to_owned()
        ]
    );
    assert_eq!(entry.working_directory, project.path());
    assert_eq!(entry.timeout, std::time::Duration::from_secs(5));
    assert!(entry.environment.contains(&"PATH".to_owned()));
    assert!(entry
        .environment
        .contains(&crate::hooks::IN_HOOK_ENV.to_owned()));
    assert!(entry.environment.contains(&"MY_TOKEN".to_owned()));
}
