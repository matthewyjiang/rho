use super::session::{call, obeying, tools_of};
use pretty_assertions::assert_eq;
use rho_bot::test_support::*;
use serde_json::json;
use std::path::Path;

use rho_git::git::test_git::git;
use rho_pull_requests::{PullRequests, ScriptedForge};

// Covers: anyone in a channel having the owner's sign-in read or watch a repository
// nobody shared there, by name, by a part of a project or after it was taken
// away; and a failed read telling what the forge's program said
// Owner: the channel's own tool, down to what the forge is asked
#[tokio::test]
async fn it_reaches_pull_requests_of_shared_projects_only() {
    let fake = Fake::start().await;
    let (bots, session, _) = obeying(&fake).await;
    let forge = ScriptedForge::new();
    for name in ["shop", "secret", "whole"] {
        forge.set_open(&format!("acme/{name}#12"), &[], &["lint"]);
    }
    let state = tempfile::tempdir().unwrap();
    let service = PullRequests::open(state.path(), Arc::clone(&forge));
    let inbox = service.inbox(
        &rho_sdk::SessionId::from_string("session").unwrap(),
        &bots.folder(CHANNEL),
    );
    let (host, _) = tools_of(&session, Some(&inbox), &bots.folder(CHANNEL));
    let read = |target: &str| {
        let target = json!({ "pull_request": target });
        call(&host, "read_pull_request", target)
    };
    let watch = |target: &str| {
        let target = json!({ "pull_request": target });
        call(&host, "watch_pull_request", target)
    };

    let folders = tempfile::tempdir().unwrap();
    let project = |name: &str| {
        let folder = rho_other_agents::paths::canonicalize(folders.path()).unwrap();
        let folder = folder.join(name);
        std::fs::create_dir_all(folder.join("docs")).unwrap();
        git(&folder, &["init", "--quiet"]);
        let url = format!("git@github.com:acme/{name}.git");
        git(&folder, &["remote", "add", "origin", &url]);
        folder
    };
    let share = |folder: &Path, allowed| bots.set_can_read(CHANNEL, folder, allowed).unwrap();
    let (shop, whole) = (project("shop"), project("whole"));
    project("secret");
    assert!(read("acme/shop#12").await.is_err());
    share(&shop, /*allowed*/ true);
    share(&whole.join("docs"), /*allowed*/ true);

    for target in [
        "acme/secret#12",
        "https://github.com/acme/secret/pull/12",
        "https://evil.example/acme/shop/pull/12",
        "acme/whole#12",
        "repos/acme/secret/pulls/12",
    ] {
        assert!(read(target).await.is_err(), "{target}");
        assert!(watch(target).await.is_err(), "{target}");
    }
    assert_eq!(forge.take_asked(), []);
    for target in [
        "#12",
        "Acme/Shop#12",
        "https://github.com/acme/shop/pull/12/files",
    ] {
        let told = read(target).await.unwrap();
        assert!(
            told.contains("https://github.com/acme/shop/pull/12") && told.contains("lint"),
            "{told}"
        );
    }

    share(&whole, /*allowed*/ true);
    assert!(read("#12").await.is_err());
    assert!(read("acme/whole#12").await.is_ok());
    forge.time_out_next();
    let failed = read("acme/shop#12").await.unwrap_err();
    assert!(!failed.contains("timed out"), "{failed}");
    forge.time_out_next();
    let failed = watch("acme/shop#12").await.unwrap_err();
    assert!(!failed.contains("timed out"), "{failed}");
    forge.take_asked();
    share(&shop, /*allowed*/ false);
    assert!(read("acme/shop#12").await.is_err());
    assert_eq!(forge.take_asked(), []);
}

use std::sync::Arc;
