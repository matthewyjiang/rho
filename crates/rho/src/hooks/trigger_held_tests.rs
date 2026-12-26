#![cfg(unix)]

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::SessionId;
use serde_json::{json, Value};
use tempfile::TempDir;

use super::*;

/// A hooks file whose hook adds each event it gets to `heard`, a line each.
fn write_hooks(folder: &Path, heard: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    let script = format!("cat >> '{0}'; echo >> '{0}'", heard.display());
    let file = format!(
        "version = 1\n\n[[hook]]\nid = \"held\"\non = \"trigger_held\"\ncommand = [\"/bin/sh\", \"-c\", \"{script}\"]\ntimeout = \"60s\"\n"
    );
    std::fs::write(folder.join("hooks.toml"), file).unwrap();
}

// Covers: a hook that doesn't run, or gets other fields than the docs name
// Owner: hook runtime
#[tokio::test]
async fn a_users_hook_hears_what_holds_a_trigger() {
    let home = TempDir::new().unwrap();
    let heard = home.path().join("heard");
    write_hooks(home.path(), &heard);
    let session = SessionId::new("home");
    let in_session = TriggerTarget::Session { session };
    let path = PathBuf::from("/work");
    let long = "x".repeat(9_000);
    let cases = [
        (
            &in_session,
            TriggerHold::CheckFailed { message: long },
            json!({
                "identity": {"session_id": "home", "parent_session_id": null, "run_id": null},
                "workspace": {"root": null},
                "bounds": {"truncated": true, "fields": ["payload.held.message"]},
                "held": {"kind": "check_failed", "message": "x".repeat(8 * 1024)},
            }),
        ),
        (
            &TriggerTarget::Workspace { path },
            TriggerHold::Limit { until: 7 },
            json!({
                "identity": {"session_id": null, "parent_session_id": null, "run_id": null},
                "workspace": {"root": "/work"},
                "bounds": {"truncated": false, "fields": []},
                "held": {"kind": "limit", "until": 7},
            }),
        ),
    ];
    let mut expected = Vec::new();
    for (target, held, fields) in cases {
        let environment = SessionEnvironment::default();
        run_for_held_trigger(home.path(), environment, "ci", target, &held).await;
        expected.push(json!({
            "schema_version": 3,
            "event": "trigger_held",
            "identity": fields["identity"],
            "workspace": fields["workspace"],
            "bounds": fields["bounds"],
            "payload": {"trigger": "ci", "held": fields["held"]},
        }));
    }
    let heard = std::fs::read_to_string(heard).unwrap();
    let heard: Vec<Value> = heard
        .lines()
        .map(|line| {
            let mut event: Value = serde_json::from_str(line).unwrap();
            let fields = event.as_object_mut().unwrap();
            assert!(fields.remove("event_id").is_some());
            assert!(fields.remove("timestamp_unix_ms").is_some());
            event
        })
        .collect();
    assert_eq!(heard, expected);
}

// Covers: a project's hooks file that names the event run, or doing nothing
// without a word
// Owner: hook configuration
#[test]
fn a_trusted_projects_hook_never_hears_of_a_trigger_and_says_so() {
    let (home, project) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let heard = home.path().join("heard");
    write_hooks(home.path(), &heard);
    write_hooks(&project.path().join(".rho"), &heard);
    let catalog = HookCatalog::discover(
        Some(home.path()),
        Some(project.path()),
        ProjectTrust::Trusted,
    );
    let hooks = catalog.matching_configured(ConfiguredHookEvent::TriggerHeld, /*tool*/ None);
    let ids: Vec<_> = hooks.iter().map(|hook| hook.qualified_id()).collect();
    assert_eq!(ids, ["user:held"]);
    let problems: Vec<_> = catalog
        .problems()
        .iter()
        .map(|problem| (problem.hook_id.as_deref(), problem.field.as_deref()))
        .collect();
    assert_eq!(problems, [(Some("held"), Some("on"))]);
    // It blocks nothing, so no session is kept from starting.
    assert!(catalog.may_miss_a_block().is_none());
}
