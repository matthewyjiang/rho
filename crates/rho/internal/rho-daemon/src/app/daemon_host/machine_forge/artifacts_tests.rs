use pretty_assertions::assert_eq;
use rho_protocol::methods::{PullRequestArtifact, PullRequestId};
use serde_json::json;

use super::*;
use crate::app::daemon_host::machine_test_support::*;
use rho_tui_pty::write_program;

// Covers: GitHub is asked for the artifacts of every commit, not only the
// head's, and each comes with its page and commit. Only a Markdown one has a
// body: an HTML document would be shown as Markdown.
// Owner: daemon host calls.
#[tokio::test]
async fn githubs_artifacts_come_with_their_pages_and_markdown_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().display();
    let markdown = "# Example report\n\nA test of the steps in the `file-pr` skill, with pictures from #938.\n\n| Before | After |\n| --- | --- |\n| ![Menu](https://github.com/user-attachments/assets/16131c4c-18a8-4bb5-a009-4b7bd9d89d9d) | ![Question](https://github.com/user-attachments/assets/792e5936-8abd-4884-aa31-b8aa53018004) |\n";
    let head = "f832c41a4fee8aa8f69cc535b528b7f25992f1f0";
    let actor = json!({ "login": "matthewyjiang", "id": 67_533_680 });
    let answer = json!([
        // As GitHub answered for matthewyjiang/rho-ui#944.
        {
            "id": 1_916_120,
            "number": 1,
            "type": "generic",
            "name": "screenshots",
            "body": markdown,
            "commit_oid": head,
            "creator": actor,
            "updated_by_actor": actor,
            "created_at": "2026-12-27T03:13:00Z",
            "updated_at": "2026-12-27T03:13:00Z",
        },
        // As its documentation shows an HTML one.
        {
            "id": 43,
            "number": 8,
            "type": "embedded_html",
            "name": "html-report",
            "body": "<!doctype html><html lang=\"en\"><body><h1>All tests passed</h1></body></html>",
            "commit_oid": null,
            "creator": actor,
            "updated_by_actor": actor,
            "created_at": "2026-10-01T12:00:00Z",
            "updated_at": "2026-10-02T12:00:00Z",
        },
    ]);
    std::fs::write(dir.path().join("answer"), answer.to_string()).unwrap();
    write_program(
        &dir.path().join("gh"),
        &format!("#!/bin/sh\ncd '{path}'\necho \"$*\" > asked\ncat answer\n"),
    );
    let machine = machine_in(&[("PATH", &format!("{path}:/usr/bin:/bin"))]);

    let id = PullRequestId::new("GitHub.com", "matthewyjiang", "rho-ui", 944);
    let answered = artifacts(&machine, caller(), ForgeArtifactsParams::new(id)).await;

    let page = "https://github.com/matthewyjiang/rho-ui/pull/944/artifacts";
    assert_eq!(
        answered,
        Ok(ForgeArtifactsResponse::new(vec![
            PullRequestArtifact::new("screenshots", format!("{page}/1"))
                .with_commit_oid(Some(head.to_owned()))
                .with_body(Some(markdown.to_owned())),
            PullRequestArtifact::new("html-report", format!("{page}/8")),
        ]))
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("asked")).unwrap(),
        "api --hostname=github.com repos/matthewyjiang/rho-ui/pulls/944/artifacts?commit_oid=all&per_page=100\n"
    );
}
