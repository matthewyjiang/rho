//! Plugin activation state store tests.

use super::{
    parse_state_file, GitRecord, InstallRecord, PluginScope, PluginStateEntry, PluginStateFile,
    PluginStateStore,
};
use tempfile::TempDir;

// Covers: enable/disable persists outside package directories and reloads.
// Owner: plugin state store.
#[test]
fn persists_enablement_outside_package_tree() {
    let home = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    std::fs::create_dir(project.path().join(".git")).unwrap();

    let mut store = PluginStateStore::load(project.path(), None, Some(home.path())).unwrap();
    store.set_enabled(PluginScope::User, "demo", false).unwrap();

    let reloaded = PluginStateStore::load(project.path(), None, Some(home.path())).unwrap();
    assert!(!reloaded.is_enabled(PluginScope::User, "demo"));
    assert!(reloaded.is_enabled(PluginScope::Project, "demo"));
    assert!(home.path().join("state/plugins.toml").is_file());
    assert!(!project.path().join(".rho/plugins.toml").exists());
}

// Covers: in a repository at $HOME, a project plugin turned off is on again once
// the daemon moved the file, which the project shares with the user.
// Owner: plugin state store.
#[test]
fn a_project_around_the_rho_home_shares_its_file() {
    let project = TempDir::new().unwrap();
    std::fs::create_dir(project.path().join(".git")).unwrap();
    let rho_home = project.path().join(".rho");
    std::fs::create_dir(&rho_home).unwrap();
    std::fs::write(
        rho_home.join("plugins.toml"),
        "version = 1\n[plugins.demo]\nenabled = false\n",
    )
    .unwrap();

    crate::home_lock::move_into_state(&rho_home);

    let store = PluginStateStore::load(project.path(), /*home*/ None, Some(&rho_home)).unwrap();
    assert!(!store.is_enabled(PluginScope::Project, "demo"));
    assert!(!rho_home.join("plugins.toml").exists());
}

// Covers: link targets and git sources round-trip through plugins.toml.
// Owner: plugin state store.
#[test]
fn records_install_metadata() {
    let home = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    std::fs::create_dir(project.path().join(".git")).unwrap();
    let git = GitRecord {
        url: "https://github.com/owner/repo".into(),
        git_ref: Some("main".into()),
        subdir: Some("plugins/demo".into()),
        commit: "0123456789abcdef0123456789abcdef01234567".into(),
    };
    let cases = [
        (
            "linked",
            InstallRecord::Link {
                target: "/tmp/source".into(),
            },
            PluginStateEntry {
                enabled: true,
                install: Some(InstallRecord::Link {
                    target: "/tmp/source".into(),
                }),
            },
        ),
        (
            "fetched",
            InstallRecord::Git(git.clone()),
            PluginStateEntry {
                enabled: true,
                install: Some(InstallRecord::Git(git)),
            },
        ),
    ];

    for (name, record, expected) in cases {
        let mut store = PluginStateStore::load(project.path(), None, Some(home.path())).unwrap();
        store
            .record_install(PluginScope::Project, name, record)
            .unwrap();

        let reloaded = PluginStateStore::load(project.path(), None, Some(home.path())).unwrap();
        assert_eq!(
            reloaded.entry(PluginScope::Project, name),
            Some(&expected),
            "{name}"
        );
    }
}

// Covers: unsupported state versions and invalid keys fail closed.
// Owner: plugin state parser.
#[test]
fn rejects_invalid_state_files() {
    let cases = [
        ("bad version", "version = 2\n"),
        (
            "bad plugin name",
            "version = 1\n\n[plugins.Bad_Name]\nenabled = false\n",
        ),
        ("unknown field", "version = 1\nunexpected = true\n"),
        (
            "git origin without source",
            "version = 1\n\n[plugins.demo]\norigin = \"git\"\n",
        ),
        (
            "git table without git origin",
            "version = 1\n\n[plugins.demo]\norigin = \"install\"\n\n[plugins.demo.git]\nurl = \"https://github.com/o/r\"\ncommit = \"abc\"\n",
        ),
    ];
    for (name, text) in cases {
        assert!(parse_state_file(text).is_err(), "{name}");
    }
    // An error says where, and never quotes a value or a refused name.
    for (text, expected) in [
        (
            "version = 1\n\n[plugins.\"https://me:sk-MADEUP@x\"]\nenabled = false\n",
            "invalid plugin key: plugin name may only use lowercase letters, digits, '-' and '.' (line 3, column 10)",
        ),
        (
            "version = 1\n[plugins.demo]\nenabled = \"sk-MADEUP\"\n",
            "expected a boolean (line 3, column 11)",
        ),
    ] {
        assert_eq!(parse_state_file(text).unwrap_err(), expected);
    }

    let ok = parse_state_file(
        r#"
version = 1

[plugins.demo]
enabled = false
origin = "install"
"#,
    )
    .unwrap();
    assert_eq!(
        ok,
        PluginStateFile {
            version: 1,
            plugins: [(
                "demo".into(),
                PluginStateEntry {
                    enabled: false,
                    install: Some(InstallRecord::Copy),
                }
            )]
            .into_iter()
            .collect(),
        }
    );
}
