use std::{path::Path, sync::Arc};

use crate::{
    diff::{unified_diff, UNREADABLE_FILE_DIFF_MESSAGE},
    file_mutation::FileMutationOutcome,
    host_files::{CommitError, HostTextFiles, TextRoute},
    seen_files::{FileVersion, SeenFiles},
    text_view::format_chain_snapshot,
    tool::*,
};
use serde::Deserialize;
use serde_json::json;

pub struct WriteFile;

#[derive(Deserialize)]
struct Args {
    path: String,
    content: String,
}

impl Tool for WriteFile {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "write".into(),
            description: "Creates or fully rewrites a UTF-8 text file with complete contents. Prefer the selected edit tool for targeted changes. Successful writes return a bounded numbered snapshot for follow-up work without an extra `read_file`. Re-read only for lines outside that snapshot. Unified diff is tool metadata for UI cards.".into(),
            input_schema: json!({"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}),
        }
    }

    fn call<'a>(
        &'a self,
        args: serde_json::Value,
        ctx: ToolContext,
        id: String,
    ) -> AppToolFuture<'a> {
        Box::pin(async move {
            let args: Args = serde_json::from_value(args)?;
            let path = resolve_path(&ctx.cwd, &args.path);
            let outcome = write_file_content(
                &path,
                &compact_display_path(&ctx.cwd, &args.path),
                &args.content,
                ctx.max_output_bytes,
                /*host_files*/ None,
                &SeenFiles::default(),
            )
            .await?;
            Ok(ToolResult::succeeded(id, outcome.content))
        })
    }
}

/// Writes a whole file, unless it changed since the agent last saw it, as
/// `seen` remembers; a file `seen` does not know is replaced as it is. A path
/// the host serves takes its old text from the host and its new text goes to
/// the host, unless the file on disk is not UTF-8 text, which no editor buffer
/// holds. The result shows the text the file holds afterwards, which a host
/// may have formatted.
pub(super) async fn write_file_content(
    path: &Path,
    display_path: &str,
    content: &str,
    max_output_bytes: usize,
    host_files: Option<&Arc<dyn HostTextFiles>>,
    seen: &SeenFiles,
) -> Result<FileMutationOutcome, ToolError> {
    let seen_version = seen.version(path);
    let route = TextRoute::for_path(host_files, path);
    let on_disk = match tokio::fs::read(path).await {
        Ok(bytes) => OldFile::from(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => OldFile::Missing,
        Err(error) => OldFile::Unreadable(error),
    };
    let (route, old) = match (on_disk, route.is_host()) {
        // No editor buffer holds a file that is not UTF-8 text.
        (old @ OldFile::Binary(_), _) => (TextRoute::Disk, old),
        // A host can hold a file it has not saved yet.
        (OldFile::Missing, true) => match route.read_if_held(path, display_path).await? {
            Some(text) => (route, OldFile::Text(text)),
            None => (route, OldFile::Missing),
        },
        (OldFile::Text(_) | OldFile::Unreadable(_), true) => {
            let text = route.read(path, display_path).await?;
            (route, OldFile::Text(text))
        }
        (old, false) => (route, old),
    };

    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let written = match (seen_version, &old) {
        (None, _) => route.write(path, display_path, content).await?,
        (Some(version), OldFile::Text(text)) => {
            let old = text.as_bytes();
            replace_seen(&route, path, display_path, old, version, content).await?
        }
        (Some(version), OldFile::Binary(old)) => {
            replace_seen(&route, path, display_path, old, version, content).await?
        }
        // Deleted since the agent saw it.
        (Some(_), OldFile::Missing) => route
            .create(path, display_path, content)
            .await
            .map_err(|error| commit_error(error, display_path))?,
        // It may have changed.
        (Some(_), OldFile::Unreadable(error)) => {
            return Err(ToolError::Message(format!(
                "could not read {display_path}: {error}"
            )));
        }
    };
    seen.saw(path, FileVersion::of(written.as_bytes()));
    let content = written.as_str();
    let existing_file_is_unreadable = matches!(old, OldFile::Binary(_) | OldFile::Unreadable(_));
    let old_content = match old {
        OldFile::Text(text) => Some(text),
        OldFile::Missing | OldFile::Binary(_) | OldFile::Unreadable(_) => None,
    };
    let diff = if existing_file_is_unreadable {
        UNREADABLE_FILE_DIFF_MESSAGE.into()
    } else {
        unified_diff(
            old_content.as_deref().unwrap_or(""),
            content,
            display_path,
            old_content.is_none(),
        )
    };

    let created = old_content.is_none() && !existing_file_is_unreadable;
    // An unreadable existing file is not a creation: do not invent its old text.
    let file_changes = if existing_file_is_unreadable {
        Vec::new()
    } else {
        vec![match old_content {
            Some(original) => rho_sdk::tool::ToolFileChange::modified(path, original, content),
            None => rho_sdk::tool::ToolFileChange::created(path, content),
        }]
    };
    let action = if created { "created" } else { "wrote" };
    // Model-facing chain contract: action line + bounded numbered snapshot.
    // Unified diff stays on metadata for UI cards.
    let snapshot = format_chain_snapshot(display_path, content, &[]);
    let content = if existing_file_is_unreadable {
        format!("{action} {display_path}\n\n{UNREADABLE_FILE_DIFF_MESSAGE}\n\n{snapshot}")
    } else {
        format!("{action} {display_path}\n\n{snapshot}")
    };
    Ok(FileMutationOutcome {
        content: truncate(content, max_output_bytes),
        display_paths: vec![display_path.to_string()],
        diff,
        file_changes,
    })
}

/// What a write finds at its path.
enum OldFile {
    Missing,
    Text(String),
    /// Not UTF-8 text.
    Binary(Vec<u8>),
    /// There, but it could not be read.
    Unreadable(std::io::Error),
}

impl From<Vec<u8>> for OldFile {
    fn from(bytes: Vec<u8>) -> Self {
        String::from_utf8(bytes).map_or_else(|error| Self::Binary(error.into_bytes()), Self::Text)
    }
}

/// Replaces `old`, what the file held a moment ago, if it is the `version` the
/// agent saw. The commit fails if the file holds anything else by the time it
/// is locked for the write.
async fn replace_seen(
    route: &TextRoute,
    path: &Path,
    display_path: &str,
    old: &[u8],
    version: FileVersion,
    content: &str,
) -> Result<String, ToolError> {
    if FileVersion::of(old) != version {
        return Err(changed_error(display_path));
    }
    route
        .commit(path, display_path, old, content)
        .await
        .map_err(|error| commit_error(error, display_path))
}

fn commit_error(error: CommitError, display_path: &str) -> ToolError {
    match error {
        CommitError::PathChanged | CommitError::Changed { .. } => changed_error(display_path),
        CommitError::Failed(error) => error,
    }
}

fn changed_error(display_path: &str) -> ToolError {
    ToolError::Message(format!(
        "{display_path} changed since you last read it; nothing was written. Read it again, then write."
    ))
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    fn test_context() -> (TempDir, ToolContext) {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext {
            cwd: dir.path().to_path_buf(),
            max_output_bytes: 12000,
        };
        (dir, ctx)
    }

    // Covers: a host that formats on save: the result's snapshot and file
    // change show the text the host holds, so the model's next edit matches it.
    // Owner: write, through host_files
    #[tokio::test]
    async fn shows_the_text_a_formatting_host_saved() {
        use crate::host_files::test_support::MemoryHost;

        let (root, _) = test_context();
        let path = root.path().join("a.txt");
        let mut host = MemoryHost::new(root.path(), &[]);
        host.format = str::to_uppercase;
        let host: Arc<dyn HostTextFiles> = Arc::new(host);

        let outcome = write_file_content(
            &path,
            "a.txt",
            "draft\n",
            12_000,
            Some(&host),
            &SeenFiles::default(),
        )
        .await
        .unwrap();

        assert_eq!(
            (outcome.content, outcome.file_changes),
            (
                format!(
                    "created a.txt\n\n{}",
                    format_chain_snapshot("a.txt", "DRAFT\n", &[])
                ),
                vec![rho_sdk::tool::ToolFileChange::created(&path, "DRAFT\n")],
            )
        );
    }

    // Covers: a file the host holds but has not saved to disk is replaced,
    // not created again: its host text is the diff's old side.
    // Owner: write, through host_files
    #[tokio::test]
    async fn rewrites_a_file_only_the_host_holds() {
        use crate::host_files::test_support::MemoryHost;

        let (root, _) = test_context();
        let path = root.path().join("a.txt");
        let host: Arc<dyn HostTextFiles> =
            Arc::new(MemoryHost::new(root.path(), &[(&path, "unsaved\n")]));

        let outcome = write_file_content(
            &path,
            "a.txt",
            "next\n",
            12_000,
            Some(&host),
            &SeenFiles::default(),
        )
        .await
        .unwrap();

        assert_eq!(
            outcome.file_changes,
            vec![rho_sdk::tool::ToolFileChange::modified(
                &path,
                "unsaved\n",
                "next\n"
            )]
        );
    }

    // Covers: unreadable existing files still rewrite and keep the special diff notice
    // Owner: write
    #[tokio::test]
    async fn overwrites_unreadable_file_without_diff() {
        let (root, ctx) = test_context();
        let path = root.path().join("binary.bin");
        std::fs::write(&path, [0xFF]).unwrap();

        let result = WriteFile
            .call(
                json!({"path":"binary.bin","content":"replacement"}),
                ctx,
                "test".into(),
            )
            .await
            .unwrap();

        assert_eq!(std::fs::read_to_string(path).unwrap(), "replacement");
        assert!(result.content.contains(UNREADABLE_FILE_DIFF_MESSAGE));
        assert!(
            result.content.contains("binary.bin\n1:replacement"),
            "{}",
            result.content
        );
    }
}
