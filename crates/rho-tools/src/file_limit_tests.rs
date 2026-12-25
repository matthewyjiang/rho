use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use pretty_assertions::assert_eq;
use rho_sdk::{ScopedWorkspacePolicy, ToolHost, ToolHostCall, Workspace};
use serde_json::{json, Value};
use tempfile::TempDir;

use super::FileLimit;
use crate::{coding_tool, workspace_walk::lists, CodingToolKind, CodingToolOptions};

/// Shares one folder.
struct Shares(PathBuf);

impl FileLimit for Shares {
    fn allows(&self, path: &Path) -> bool {
        lists(&self.0, path)
    }

    fn note(&self, _path: &Path) -> Option<String> {
        Some("Last changed today.".into())
    }
}

/// A folder shared from a bigger one, with every way out of what Git lists.
fn host(dir: &TempDir) -> ToolHost {
    let root = dir.path().canonicalize().unwrap();
    let shared = root.join("shared");
    for folder in ["out", "nested/.git"] {
        std::fs::create_dir_all(shared.join(folder)).unwrap();
    }
    for (file, text) in [
        ("secret.txt", "needle"),
        ("shared/.gitignore", ".env\nout/\n"),
        ("shared/.ignore", "!.env\n!out/\n"),
        ("shared/.env", "needle"),
        ("shared/out/built.txt", "needle"),
        ("shared/nested/.git/config", "needle"),
        ("shared/notes.md", "a needle"),
    ] {
        std::fs::write(root.join(file), text).unwrap();
    }
    #[cfg(unix)]
    for (to, link) in [("secret.txt", "shared/file"), ("", "shared/folder")] {
        std::os::unix::fs::symlink(root.join(to), root.join(link)).unwrap();
    }
    let options = CodingToolOptions::new().file_limit(Arc::new(Shares(shared)));
    [
        CodingToolKind::ReadFile,
        CodingToolKind::Grep,
        CodingToolKind::Glob,
    ]
    .into_iter()
    .fold(ToolHost::builder(), |host, kind| {
        host.tool_shared(coding_tool(kind, options.clone()))
    })
    .workspace(Workspace::new(&root).unwrap())
    .workspace_policy(ScopedWorkspacePolicy::new().allow_read_paths())
    .build()
    .unwrap()
}

async fn call(host: &ToolHost, tool: &str, arguments: Value) -> Result<String, String> {
    host.invoke(ToolHostCall::new(tool, arguments))
        .await
        .map(|output| output.content().to_owned())
        .map_err(|error| error.to_string())
}

// Covers: a file outside what is shared is read, or its refusal tells it
// from a file that isn't there.
// Owner: the read tools, over the host's limit.
#[tokio::test]
async fn what_is_not_shared_reads_as_what_is_not_there() {
    let dir = TempDir::new().unwrap();
    let host = host(&dir);
    for tool in ["read_file", "grep", "glob"] {
        let missing = "shared/missing";
        let arguments = |path: &str| json!({"path": path, "pattern": "needle"});
        let expected = call(&host, tool, arguments(missing)).await.unwrap_err();
        for path in [
            "secret.txt",
            "shared/../secret.txt",
            ".",
            "shared/.env",
            "shared/out",
            "shared/out/built.txt",
            "shared/nested/.git",
            "shared/nested/.git/config",
            #[cfg(unix)]
            "shared/file",
            #[cfg(unix)]
            "shared/folder/secret.txt",
        ] {
            let error = call(&host, tool, arguments(path)).await.unwrap_err();
            assert_eq!(error, expected.replace(missing, path), "{tool} {path}");
        }
    }
    assert_eq!(
        call(&host, "read_file", json!({"path": "shared/notes.md"})).await,
        Ok("shared/notes.md\n1:a needle\nLast changed today.".into())
    );
}

// Covers: a search lists or counts a match in a file that is not shared.
// Owner: the read tools, over the host's limit.
#[tokio::test]
async fn a_search_finds_and_counts_only_what_is_shared() {
    let dir = TempDir::new().unwrap();
    let host = host(&dir);
    let glob = json!({"pattern": "*", "path": "shared", "include_hidden": true});
    assert_eq!(
        call(&host, "glob", glob).await,
        Ok(".gitignore\n.ignore\nnotes.md\n\n3 files".into())
    );
    let grep = json!({
        "pattern": "needle", "path": "shared", "include_hidden": true, "output_mode": "count",
    });
    let found = call(&host, "grep", grep).await.unwrap();
    assert!(found.starts_with("shared/notes.md"), "{found}");
    assert!(found.contains("1 match"), "{found}");
    assert!(
        !found.contains("env") && !found.contains("built"),
        "{found}"
    );
}
