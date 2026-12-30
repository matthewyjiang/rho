use std::{fs, path::Path};

use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use serde_json::{json, Value};
use url::Url;

use rho_sdk::{Workspace, WorkspacePathError, WorkspacePathErrorKind};
use rho_tools::tool::ToolError;

use crate::error_causes::with_causes;

use super::FetchedTarget;

pub(in crate::tools::web) async fn fetch_via_api(
    client: &reqwest::Client,
    github: &GitHubTarget,
    token: Option<&str>,
) -> Result<FetchedTarget, ToolError> {
    let api_url = api_url(github);
    let content = match github.kind {
        GitHubKind::Blob => github_api_file_content(client, &api_url, token).await?,
        GitHubKind::Root | GitHubKind::Tree | GitHubKind::Commit => {
            format_github_api(&github_api_json(client, &api_url, token).await?)
        }
    };
    Ok(FetchedTarget {
        title: Some(format!("{}/{}", github.owner, github.repo)),
        content,
        metadata: json!({"mode": "github_api"}),
    })
}

pub(in crate::tools::web) fn api_url(github: &GitHubTarget) -> String {
    match github.kind {
        GitHubKind::Root | GitHubKind::Tree | GitHubKind::Blob => format!(
            "https://api.github.com/repos/{}/{}/contents/{}{}",
            github.owner,
            github.repo,
            github.path,
            github
                .ref_name
                .as_ref()
                .map(|ref_name| format!("?ref={ref_name}"))
                .unwrap_or_default()
        ),
        GitHubKind::Commit => format!(
            "https://api.github.com/repos/{}/{}/commits/{}",
            github.owner,
            github.repo,
            github.ref_name.as_deref().unwrap_or("HEAD")
        ),
    }
}

pub(in crate::tools::web) fn clone_url(github: &GitHubTarget) -> String {
    format!("https://github.com/{}/{}.git", github.owner, github.repo)
}

/// Environment overrides that let `git` authenticate GitHub clones.
///
/// The token travels as a scoped `http.<url>.extraheader` config value instead
/// of a URL userinfo component, so it never appears in the command line (world
/// readable through the process table) or in the cloned repository's
/// `remote.origin.url`.
pub(in crate::tools::web) fn clone_credential_environment(
    token: Option<&str>,
) -> Vec<(String, String)> {
    let Some(token) = token else {
        return Vec::new();
    };
    let header = format!(
        "Authorization: Basic {}",
        BASE64_STANDARD.encode(format!("x-access-token:{token}"))
    );
    vec![
        ("GIT_CONFIG_COUNT".into(), "1".into()),
        (
            "GIT_CONFIG_KEY_0".into(),
            "http.https://github.com/.extraheader".into(),
        ),
        ("GIT_CONFIG_VALUE_0".into(), header),
    ]
}

pub(in crate::tools::web) fn format_github_api(value: &Value) -> String {
    if let Some(entries) = value.as_array() {
        return entries
            .iter()
            .filter_map(format_github_entry)
            .collect::<Vec<_>>()
            .join("\n");
    }
    if let Some(formatted) = format_github_commit(value) {
        return formatted;
    }
    serde_json::to_string(value).unwrap_or_else(|_| value.to_string())
}

fn format_github_entry(value: &Value) -> Option<String> {
    let name = value
        .get("name")
        .or_else(|| value.get("path"))
        .and_then(Value::as_str)?;
    let kind = match value.get("type").and_then(Value::as_str) {
        Some("dir") => "dir",
        Some("file") => "file",
        Some(other) => other,
        None => "file",
    };
    Some(format!("{kind} {name}"))
}

fn format_github_commit(value: &Value) -> Option<String> {
    let sha = value.get("sha").and_then(Value::as_str)?;
    value.get("commit")?;
    let message = value
        .pointer("/commit/message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .lines()
        .next()
        .unwrap_or("");
    let mut lines = vec![format!("commit {sha}")];
    if !message.is_empty() {
        lines.push(message.to_string());
    }
    if let Some(files) = value.get("files").and_then(Value::as_array) {
        for file in files {
            let path = file
                .get("filename")
                .and_then(Value::as_str)
                .unwrap_or("file");
            let status = file
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("changed");
            lines.push(format!("{status} {path}"));
        }
    }
    Some(lines.join("\n"))
}

async fn github_api_file_content(
    client: &reqwest::Client,
    url: &str,
    token: Option<&str>,
) -> Result<String, ToolError> {
    let value = github_api_json(client, url, token).await?;
    let encoding = value.get("encoding").and_then(Value::as_str);
    let content = value
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ToolError::Message("GitHub API response did not include file content".into())
        })?;
    if encoding == Some("base64") {
        let compact = content.lines().collect::<String>();
        let bytes = BASE64_STANDARD.decode(compact).map_err(|err| {
            ToolError::Message(format!("GitHub file content was not base64: {err}"))
        })?;
        return String::from_utf8(bytes).map_err(ToolError::Utf8);
    }
    Ok(content.to_string())
}

async fn github_api_json(
    client: &reqwest::Client,
    url: &str,
    token: Option<&str>,
) -> Result<Value, ToolError> {
    let mut request = client.get(url).header("User-Agent", "rho-coding-agent");
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    request
        .send()
        .await
        .map_err(|err| {
            ToolError::Message(format!("GitHub API request failed: {}", with_causes(&err)))
        })?
        .error_for_status()
        .map_err(|err| ToolError::Message(format!("GitHub API request failed: {err}")))?
        .json()
        .await
        .map_err(|err| ToolError::Message(format!("GitHub API response was not JSON: {err}")))
}

/// The GitHub token of whoever `credentials` belong to: `GITHUB_TOKEN`,
/// else `GH_TOKEN`, in their environment.
pub(in crate::tools::web) fn token(
    credentials: &dyn rho_providers::credentials::CredentialStore,
) -> Option<String> {
    credentials
        .environment_variable("GITHUB_TOKEN")
        .or_else(|| credentials.environment_variable("GH_TOKEN"))
}

/// Reads what `github` names from its clone at `local_path`, and nothing
/// outside it: neither by the path nor through a link in the repository.
pub(in crate::tools::web) async fn read_clone(
    github: &GitHubTarget,
    local_path: &Path,
) -> Result<FetchedTarget, ToolError> {
    // Resolved, as a workspace's root has no `..`.
    let clone = Workspace::new(local_path.canonicalize()?)
        .map_err(|error| ToolError::Message(error.to_string()))?
        .without_network_paths();
    let target_path = clone
        .resolve_for_read(&github.path)
        .map_err(|error| ToolError::Message(unread(Path::new(&github.path), &error)))?;
    let unreadable = |error: std::io::Error| {
        ToolError::Message(format!("could not read path '{}': {error}", github.path))
    };
    match github.kind {
        GitHubKind::Root | GitHubKind::Tree => {
            let tree = directory_listing(target_path.path()).map_err(unreadable)?;
            let readme = readme(&clone, &github.path);
            let content = format!(
                "GitHub repository {}/{}\n\n{}{}",
                github.owner,
                github.repo,
                tree,
                readme
                    .as_ref()
                    .map(|readme| format!("\n\nREADME:\n{readme}"))
                    .unwrap_or_default()
            );
            Ok(FetchedTarget {
                title: Some(format!("{}/{}", github.owner, github.repo)),
                content,
                metadata: json!({"mode": "clone"}),
            })
        }
        GitHubKind::Blob => {
            let content = fs::read_to_string(target_path.path()).map_err(unreadable)?;
            Ok(FetchedTarget {
                title: Some(github.path.clone()),
                content,
                metadata: json!({"mode": "clone"}),
            })
        }
        GitHubKind::Commit => Err(ToolError::Message(
            "commit URLs must use the GitHub API fetch plan".into(),
        )),
    }
}

/// Why `path` of a clone isn't read.
fn unread(path: &Path, error: &WorkspacePathError) -> String {
    let path = path.display();
    match error.kind() {
        WorkspacePathErrorKind::Missing => format!("path '{path}' is not in the repository"),
        WorkspacePathErrorKind::Io => {
            let reason = error.io_kind().unwrap_or(std::io::ErrorKind::Other);
            format!("could not read path '{path}': {reason}")
        }
        _ => format!("path '{path}' is outside the repository"),
    }
}

fn directory_listing(path: &Path) -> std::io::Result<String> {
    let mut entries = fs::read_dir(path)?
        .map(|entry| {
            let entry = entry?;
            let file_type = entry.file_type()?;
            let suffix = if file_type.is_dir() { "/" } else { "" };
            Ok(format!("{}{}", entry.file_name().to_string_lossy(), suffix))
        })
        .collect::<Result<Vec<_>, std::io::Error>>()?;
    entries.sort();
    Ok(entries.join("\n"))
}

/// The README of the folder `dir` of `clone`; for one that leads outside, a
/// line that says so.
fn readme(clone: &Workspace, dir: &str) -> Option<String> {
    for name in ["README.md", "README.txt", "README"] {
        let path = Path::new(dir).join(name);
        match clone.resolve_for_read(&path) {
            Ok(found) if found.path().is_file() => return fs::read_to_string(found.path()).ok(),
            Err(error) if error.kind() == WorkspacePathErrorKind::OutsideGrantedRoots => {
                return Some(unread(&path, &error));
            }
            Ok(_) | Err(_) => {}
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tools::web) enum GitHubKind {
    Root,
    Tree,
    Blob,
    Commit,
}

#[derive(Debug)]
pub(in crate::tools::web) struct GitHubTarget {
    pub(in crate::tools::web) owner: String,
    pub(in crate::tools::web) repo: String,
    pub(in crate::tools::web) kind: GitHubKind,
    pub(in crate::tools::web) ref_name: Option<String>,
    pub(in crate::tools::web) path: String,
}

pub(in crate::tools::web) fn parse_url(input: &str) -> Option<GitHubTarget> {
    let url = Url::parse(input).ok()?;
    if url.host_str()? != "github.com" {
        return None;
    }
    let segments = url.path_segments()?.collect::<Vec<_>>();
    if segments.len() < 2 {
        return None;
    }
    let owner = segments[0].to_string();
    let repo = segments[1].trim_end_matches(".git").to_string();
    if !is_safe_repository_segment(&owner) || !is_safe_repository_segment(&repo) {
        return None;
    }
    match segments.get(2).copied() {
        None | Some("") => Some(GitHubTarget {
            owner,
            repo,
            kind: GitHubKind::Root,
            ref_name: None,
            path: String::new(),
        }),
        Some("tree") | Some("blob") => {
            let kind = if segments[2] == "tree" {
                GitHubKind::Tree
            } else {
                GitHubKind::Blob
            };
            let (ref_name, path) = split_github_ref_and_path(kind, &segments[3..]);
            if !ref_name.as_deref().is_none_or(is_safe_ref_name) {
                return None;
            }
            Some(GitHubTarget {
                owner,
                repo,
                kind,
                ref_name,
                path,
            })
        }
        Some("commit") => {
            let ref_name = segments.get(3).map(|value| (*value).to_string());
            if !ref_name.as_deref().is_none_or(is_safe_ref_name) {
                return None;
            }
            Some(GitHubTarget {
                owner,
                repo,
                kind: GitHubKind::Commit,
                ref_name,
                path: String::new(),
            })
        }
        _ => None,
    }
}

/// GitHub owner and repository names use a restricted character set. Rejecting
/// anything else keeps interpolated API URLs and `git` arguments unambiguous.
fn is_safe_repository_segment(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_')
        })
}

/// A ref reaches `git fetch` as a positional argument, so a leading dash would
/// be parsed as an option. Remaining checks follow `git check-ref-format
/// --allow-onelevel`, which permits valid branch characters such as `$` and `+`.
fn is_safe_ref_name(value: &str) -> bool {
    if value.is_empty() || value == "@" || value.starts_with('-') {
        return false;
    }
    if value.starts_with('/') || value.ends_with('/') || value.ends_with('.') {
        return false;
    }
    if value.contains("..") || value.contains("//") || value.contains("@{") || value.contains('\\')
    {
        return false;
    }
    if value.bytes().any(|byte| {
        byte < 0x20
            || byte == 0x7f
            || matches!(byte, b' ' | b'~' | b'^' | b':' | b'?' | b'*' | b'[')
    }) {
        return false;
    }
    value.split('/').all(|component| {
        !component.is_empty() && !component.starts_with('.') && !component.ends_with(".lock")
    })
}

fn split_github_ref_and_path(_kind: GitHubKind, segments: &[&str]) -> (Option<String>, String) {
    if segments.is_empty() {
        return (None, String::new());
    }
    if segments.len() == 1 {
        return (Some(segments[0].to_string()), String::new());
    }

    let split_at = find_github_path_start(segments).unwrap_or(1);
    (
        Some(segments[..split_at].join("/")),
        segments[split_at..].join("/"),
    )
}

fn find_github_path_start(segments: &[&str]) -> Option<usize> {
    (1..segments.len()).find(|index| is_common_github_path_start(segments[*index]))
}

fn is_common_github_path_start(segment: &str) -> bool {
    matches!(
        segment,
        "src"
            | "docs"
            | "doc"
            | "test"
            | "tests"
            | "crates"
            | "packages"
            | "package"
            | "examples"
            | "example"
            | "scripts"
            | "script"
            | "tools"
            | "tool"
            | "app"
            | "apps"
            | "lib"
            | "libs"
            | "cmd"
            | "components"
            | "component"
            | "internal"
            | "pkg"
            | ".github"
    )
}

#[cfg(test)]
#[path = "github_tests.rs"]
mod tests;
