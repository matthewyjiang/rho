use std::{path::Path, sync::Arc};

use pretty_assertions::assert_eq;
use rho_sdk::{ScopedWorkspacePolicy, ToolHost, ToolHostCall, Workspace};
use serde_json::{json, Value};

use super::{read_log, FileVersion, SeenFiles};
use crate::{
    coding_tools, document::MAX_DOCUMENT_INPUT_BYTES, host_files::test_support::MemoryHost,
    lock_for_rewrite, CodingToolOptions, EditFormat, HostTextFiles,
};

/// Runs in the workspace, by an agent or a person.
enum Step {
    /// The agent's call must succeed.
    Agent(&'static str, Value),
    /// The agent's `write` of "agent\n" to `notes.md` must be refused, and
    /// leave the file as it was.
    Refused,
    /// The agent's `write` of "agent\n" to `notes.md` must go through.
    Writes,
    /// The agent's `read_file` must fail.
    CannotRead,
    Person(&'static str),
    PersonSaves(&'static [u8]),
    PersonDeletes,
}
use Step::*;

struct Tools(ToolHost);

impl Tools {
    fn new(root: &Path, options: CodingToolOptions) -> Self {
        let mut host = ToolHost::builder()
            .workspace(Workspace::new(root).unwrap())
            .workspace_policy(
                ScopedWorkspacePolicy::new()
                    .allow_read_paths()
                    .allow_write_paths(),
            );
        for tool in coding_tools(options) {
            host = host.tool_shared(tool);
        }
        Self(host.build().unwrap())
    }

    async fn call(&self, name: &str, arguments: Value) -> Result<(), String> {
        self.0
            .invoke(ToolHostCall::new(name, arguments))
            .await
            .map(drop)
            .map_err(|error| error.to_string())
    }

    async fn write(&self, path: &str) -> Result<(), String> {
        self.call("write", json!({"path": path, "content": "agent\n"}))
            .await
    }
}

const START: &str = "one\ntwo\n";

// Covers: an agent's `write` that wipes out text it never saw, and one that
// is refused though it saw everything the file holds.
// Owner: coding tools, through the SDK adapters
#[tokio::test]
async fn write_replaces_only_text_the_agent_saw() {
    let read = || Agent("read_file", json!({"path": "notes.md"}));
    let edit = || {
        Agent(
            "str_replace",
            json!({"path": "notes.md", "old_string": "two", "new_string": "2"}),
        )
    };
    let cases = [
        (
            "changed after the read, then read again",
            vec![read(), Person("mine\n"), Refused, Refused, read(), Writes],
        ),
        (
            "changed after a read of one line",
            vec![
                Agent(
                    "read_file",
                    json!({"path": "notes.md", "offset": 1, "limit": 1}),
                ),
                Person("one\nmine\n"),
                Refused,
            ],
        ),
        (
            "changed after the agent's own write",
            vec![Writes, Writes, Person("mine\n"), Refused],
        ),
        (
            "edited by the agent",
            vec![read(), edit(), edit_back(), Writes],
        ),
        (
            "an edit of text the agent had not seen",
            vec![
                read(),
                Person("mine\ntwo\n"),
                edit(),
                Refused,
                read(),
                Writes,
            ],
        ),
        (
            "changed to something no read can show",
            vec![read(), PersonSaves(b"\xff\n"), Refused, CannotRead, Writes],
        ),
        ("never read", vec![Person("mine\n"), Writes]),
        (
            "changed back",
            vec![read(), Person("mine\n"), Person(START), Writes],
        ),
        ("deleted", vec![read(), PersonDeletes, Writes]),
        (
            "deleted by the agent, made again by a person",
            vec![Writes, PersonDeletes, Person("mine\n"), Refused],
        ),
    ];
    for (case, steps) in cases {
        let dir = tempfile::tempdir().unwrap();
        let notes = dir.path().join("notes.md");
        std::fs::write(&notes, START).unwrap();
        let agent = Tools::new(dir.path(), CodingToolOptions::new());
        for (index, step) in steps.into_iter().enumerate() {
            let before = std::fs::read(&notes).ok();
            match step {
                Agent(tool, arguments) => {
                    assert_eq!(agent.call(tool, arguments).await, Ok(()), "{case}: {index}");
                }
                Refused => {
                    let refused = agent.write("notes.md").await.is_err();
                    let after = std::fs::read(&notes).ok();
                    assert_eq!((refused, after), (true, before), "{case}: {index}");
                }
                Writes => {
                    let written = agent.write("notes.md").await;
                    let after = std::fs::read_to_string(&notes).unwrap();
                    assert_eq!(
                        (written, after.as_str()),
                        (Ok(()), "agent\n"),
                        "{case}: {index}"
                    );
                }
                CannotRead => {
                    let read = agent.call("read_file", json!({"path": "notes.md"})).await;
                    assert!(read.is_err(), "{case}: {index}");
                }
                PersonSaves(bytes) => std::fs::write(&notes, bytes).unwrap(),
                Person(text) => std::fs::write(&notes, text).unwrap(),
                PersonDeletes => std::fs::remove_file(&notes).unwrap(),
            }
        }
    }
}

fn edit_back() -> Step {
    Agent(
        "str_replace",
        json!({"path": "notes.md", "old_string": "2", "new_string": "two"}),
    )
}

// Covers: a `write` that lands while the daemon saves the file for a person,
// or while another agent edits it: both hold the file's lock.
// Owner: coding tools, with the file lock
#[tokio::test]
async fn write_never_lands_while_the_file_is_locked() {
    let dir = tempfile::tempdir().unwrap();
    let notes = dir.path().join("notes.md");
    std::fs::write(&notes, START).unwrap();
    let agent = Tools::new(dir.path(), CodingToolOptions::new());
    agent
        .call("read_file", json!({"path": "notes.md"}))
        .await
        .unwrap();

    let save = lock_for_rewrite(&notes, "notes.md", "").unwrap();
    let during = agent.write("notes.md").await.is_err();
    drop(save);
    let kept = std::fs::read_to_string(&notes).unwrap();

    assert_eq!((during, kept.as_str()), (true, START));
    assert_eq!(agent.write("notes.md").await, Ok(()));
}

// Covers: a change that a second name for the file hides from `write`: a
// link, an absolute path, or the name a patch moved the unseen text to.
// Owner: coding tools, through the SDK adapters
#[tokio::test]
async fn write_knows_a_file_by_every_name() {
    let dir = tempfile::tempdir().unwrap();
    let notes = dir.path().join("notes.md");
    std::fs::write(&notes, START).unwrap();
    let agent = Tools::new(
        dir.path(),
        CodingToolOptions::new().edit_tool(EditFormat::ApplyPatch),
    );
    let mut names = vec![notes.to_string_lossy().into_owned()];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&notes, dir.path().join("link.md")).unwrap();
        names.push("link.md".into());
    }

    agent
        .call("read_file", json!({"path": "notes.md"}))
        .await
        .unwrap();
    std::fs::write(&notes, "mine\ntwo\n").unwrap();
    let mut refused = Vec::new();
    for name in &names {
        refused.push(agent.write(name).await.is_err());
    }
    let patch = "*** Begin Patch\n*** Update File: notes.md\n*** Move to: moved.md\n@@\n-two\n+2\n*** End Patch";
    agent
        .call("apply_patch", json!({"input": patch}))
        .await
        .unwrap();
    refused.push(agent.write("moved.md").await.is_err());

    assert_eq!(
        (
            refused,
            std::fs::read_to_string(dir.path().join("moved.md")).unwrap()
        ),
        (vec![true; names.len() + 1], "mine\n2\n".to_string())
    );
}

// Covers: text a person typed in an editor and has not saved, which only
// the host's buffer shows; and a `write` refused for good because the file is
// too large on disk to read again.
// Owner: coding tools, through host_files
#[tokio::test]
async fn write_keeps_unsaved_text_the_host_holds() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let notes = root.join("notes.md");
    std::fs::write(&notes, START).unwrap();
    let host = Arc::new(MemoryHost::new(&root, &[(&notes, START)]));
    let agent = Tools::new(
        &root,
        CodingToolOptions::new().host_files(Arc::clone(&host) as Arc<dyn HostTextFiles>),
    );
    let read = json!({"path": "notes.md"});
    let held = || host.files.lock().unwrap().get(&notes).cloned().unwrap();

    agent.call("read_file", read.clone()).await.unwrap();
    host.files
        .lock()
        .unwrap()
        .insert(notes.clone(), "typing\n".into());
    let refused = agent.write("notes.md").await.is_err();
    let kept = held();
    agent.call("read_file", read.clone()).await.unwrap();
    // No read shows a file this large on disk, but the buffer is unchanged.
    std::fs::File::options()
        .write(true)
        .open(&notes)
        .unwrap()
        .set_len(MAX_DOCUMENT_INPUT_BYTES as u64 + 1)
        .unwrap();
    agent.call("read_file", read).await.unwrap_err();
    agent.write("notes.md").await.unwrap();

    assert_eq!(
        (refused, kept, held()),
        (true, "typing\n".to_string(), "agent\n".to_string())
    );
}

// Covers: a restart that forgets what the agent saw, so its next `write`
// wipes out a change; and a line a crash cut short that spoils later ones.
// Owner: SeenFiles
#[tokio::test]
async fn a_kept_memory_outlives_the_process() {
    use std::io::Write;

    let dir = tempfile::tempdir().unwrap();
    let kept = tempfile::tempdir().unwrap();
    let log = kept.path().join("seen.jsonl");
    let notes = dir.path().join("notes.md");
    std::fs::write(&notes, START).unwrap();
    let agent = || {
        let seen = SeenFiles::default();
        seen.keep_in(log.clone(), |log, error| {
            panic!("could not save {}: {error}", log.display())
        })
        .unwrap();
        Tools::new(dir.path(), CodingToolOptions::new().seen_files(seen))
    };

    std::fs::write(&log, "\n{\"path\":\"cut sho").unwrap();
    agent()
        .call("read_file", json!({"path": "notes.md"}))
        .await
        .unwrap();
    std::fs::OpenOptions::new()
        .append(true)
        .open(&log)
        .unwrap()
        .write_all(b"\n{\"path\":\"cut sho")
        .unwrap();
    std::fs::write(&notes, "mine\n").unwrap();

    let refused = agent().write("notes.md").await.is_err();
    assert_eq!(
        (refused, std::fs::read_to_string(&notes).unwrap()),
        (true, "mine\n".to_string())
    );
}

// Covers: a log that can't be written as it is attached, as on a full disk,
// must still get what the agent sees once it can be.
// Owner: SeenFiles
#[test]
fn a_log_that_fails_at_first_keeps_later_records() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("session");
    let log = folder.join("seen.jsonl");
    let file = dir.path().join("notes.md");
    let seen = SeenFiles::default();
    seen.saw(&file, FileVersion::of(b"one"));

    seen.keep_in(log.clone(), |_, _| {}).unwrap();
    std::fs::create_dir(&folder).unwrap();
    seen.saw(&file, FileVersion::of(b"two"));

    assert_eq!(
        read_log(&log).unwrap(),
        [(file, FileVersion::of(b"two"))].into()
    );
}
